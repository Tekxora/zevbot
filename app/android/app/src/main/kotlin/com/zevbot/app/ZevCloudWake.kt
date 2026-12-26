package com.zevbot.app

import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.util.Base64
import org.json.JSONObject
import java.security.KeyPairGenerator
import java.security.SecureRandom
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.UUID

/**
 * Wakes ZevBot when the phone has frozen or ended it (ADR 0051). Some makers stop every background
 * connection and alarm of an app; only a high priority push through Google Play services gets
 * past that. It is standard Web Push, the same as the website uses: no Firebase project, and
 * Google carries only an encrypted "something is new". The message itself comes straight from
 * the owner's server. A phone without Play services keeps the plain connection.
 */
object ZevCloudWake {
    private const val PREFS = "zev_cloud_wake"
    private const val GMS = "com.google.android.gms"
    private const val DAY_MS = 24 * 3_600_000L
    private const val FLAGS = Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP

    private fun prefs(context: Context) = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** Tells the server how to wake this phone. Cheap to call often: it does work once a day. */
    fun ensure(context: Context, force: Boolean = false) {
        val app = context.applicationContext
        if (!ZevPushPrefs.isConfigured(app)) return
        val owner = "${ZevPushPrefs.baseUrl(app)}|${ZevPushPrefs.sessionCookie(app).hashCode()}"
        val p = prefs(app)
        val age = System.currentTimeMillis() - p.getLong("at", 0)
        if (!force && p.getString("owner", "") == owner && age in 0 until DAY_MS) return
        Thread({
            try {
                val vapid = ask(app, "/api/push")?.optString("publicKey").orEmpty()
                if (vapid.isNotEmpty()) Handler(Looper.getMainLooper()).post { register(app, vapid, owner) }
            } catch (_: Exception) {
            }
        }, "ZevCloudWake").start()
    }

    /** Signed out or notifications off: this phone must not be woken any more. */
    fun forget(context: Context) {
        val app = context.applicationContext
        val endpoint = prefs(app).getString("endpoint", "").orEmpty()
        prefs(app).edit().remove("endpoint").remove("owner").remove("at").apply()
        if (endpoint.isEmpty()) return
        val conn = try {
            ZevInbox.open(app, "/api/push", "DELETE")
        } catch (_: Exception) {
            null
        } ?: return
        Thread {
            try {
                conn.doOutput = true
                conn.outputStream.use { it.write(JSONObject().put("endpoint", endpoint).toString().toByteArray()) }
                conn.responseCode
            } catch (_: Exception) {
            } finally {
                conn.disconnect()
            }
        }.start()
    }

    private fun ask(context: Context, path: String, body: JSONObject? = null): JSONObject? {
        val conn = ZevInbox.open(context, path, if (body == null) "GET" else "POST") ?: return null
        return try {
            if (body != null) {
                conn.doOutput = true
                conn.outputStream.use { it.write(body.toString().toByteArray()) }
            }
            if (conn.responseCode != 200) null else JSONObject(conn.inputStream.bufferedReader().use { it.readText() })
        } finally {
            conn.disconnect()
        }
    }

    /** Asks Play services for an address that only this server's key can send to. */
    private fun register(context: Context, vapid: String, owner: String, attempt: Int = 1) {
        val channel = prefs(context).getString("channel", null) ?: UUID.randomUUID().toString().also {
            prefs(context).edit().putString("channel", it).apply()
        }
        val data = Bundle().apply {
            putString("scope", "GCM")
            putString("sender", vapid)
            putString("subscription", vapid)
            putString("X-subscription", vapid)
            putString("subtype", "wp:$channel")
            putString("X-subtype", "wp:$channel")
            putString("kid", "0:$channel")
        }
        var connection: ServiceConnection? = null
        val main = Handler(Looper.getMainLooper())
        val done = Runnable {
            connection?.let {
                connection = null
                try {
                    context.unbindService(it)
                } catch (_: Exception) {
                }
            }
        }
        // Right after the phone starts, Play services may not be ready yet.
        val failed = Runnable {
            if (connection != null) {
                done.run()
                if (attempt < 4) main.postDelayed({ register(context, vapid, owner, attempt + 1) }, 30_000L * attempt)
            }
        }
        val answer = Messenger(object : Handler(Looper.getMainLooper()) {
            override fun handleMessage(msg: Message) {
                val token = msg.data?.getBundle("data")?.getString("registration_id")
                main.removeCallbacks(failed)
                if (token == null) {
                    failed.run()
                    return
                }
                done.run()
                accept(context, token, owner)
            }
        })
        connection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName, binder: IBinder) {
                try {
                    val msg = Message.obtain()
                    msg.what = 1
                    msg.arg1 = 1
                    msg.replyTo = answer
                    msg.data = Bundle().apply {
                        putBoolean("oneWay", false)
                        putString("pkg", context.packageName)
                        putBundle("data", data)
                    }
                    Messenger(binder).send(msg)
                } catch (_: Exception) {
                    failed.run()
                }
            }

            override fun onNullBinding(name: ComponentName) = failed.run()

            override fun onServiceDisconnected(name: ComponentName) {}
        }
        try {
            val bound = context.bindService(Intent("com.google.android.c2dm.intent.REGISTER").setPackage(GMS), connection!!, Context.BIND_AUTO_CREATE)
            if (bound) main.postDelayed(failed, 20_000) else done.run()
        } catch (_: Exception) {
            connection = null
        }
    }

    /** [registration] reads "kid:channel:token". */
    fun accept(context: Context, registration: String?, owner: String? = null) {
        val app = context.applicationContext
        val token = registration?.split(':', limit = 3)?.getOrNull(2).orEmpty()
        if (token.isEmpty() || token == app.packageName || !ZevPushPrefs.isConfigured(app)) return
        val endpoint = "https://fcm.googleapis.com/fcm/send/$token"
        val whose = owner ?: "${ZevPushPrefs.baseUrl(app)}|${ZevPushPrefs.sessionCookie(app).hashCode()}"
        Thread({
            try {
                val keys = keys(app)
                val old = prefs(app).getString("endpoint", "").orEmpty()
                val sent = ask(app, "/api/push", JSONObject().put("endpoint", endpoint).put("keys", keys))
                if (sent != null) {
                    prefs(app).edit().putString("endpoint", endpoint).putString("owner", whose).putLong("at", System.currentTimeMillis()).apply()
                    if (old.isNotEmpty() && old != endpoint) {
                        val conn = ZevInbox.open(app, "/api/push", "DELETE")
                        conn?.doOutput = true
                        conn?.outputStream?.use { it.write(JSONObject().put("endpoint", old).toString().toByteArray()) }
                        conn?.responseCode
                        conn?.disconnect()
                    }
                }
            } catch (_: Exception) {
            }
        }, "ZevCloudWake").start()
    }

    /**
     * The server encrypts to this key, as Web Push demands. The phone never needs to read the
     * payload (it asks the server what is new), so the private half is not kept.
     */
    private fun keys(context: Context): JSONObject {
        val p = prefs(context)
        var public = p.getString("p256dh", "").orEmpty()
        var auth = p.getString("auth", "").orEmpty()
        if (public.isEmpty() || auth.isEmpty()) {
            val pair = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
            val point = (pair.public as ECPublicKey).w
            fun side(n: java.math.BigInteger) = n.toByteArray().let { b -> ByteArray(32).also { out -> b.takeLast(32).toByteArray().let { it.copyInto(out, 32 - it.size) } } }
            public = Base64.encodeToString(byteArrayOf(4) + side(point.affineX) + side(point.affineY), FLAGS)
            auth = Base64.encodeToString(ByteArray(16).also { SecureRandom().nextBytes(it) }, FLAGS)
            p.edit().putString("p256dh", public).putString("auth", auth).apply()
        }
        return JSONObject().put("p256dh", public).put("auth", auth)
    }
}

/** Play services calls this, also when ZevBot is closed or frozen. Only it may: the manifest says so. */
class ZevCloudReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Play services counts an unanswered wake as an app it cannot reach.
        if (isOrderedBroadcast) resultCode = android.app.Activity.RESULT_OK
        when (intent.action) {
            "com.google.android.c2dm.intent.REGISTRATION" -> ZevCloudWake.accept(context, intent.getStringExtra("registration_id"))
            "com.google.android.c2dm.intent.RECEIVE" -> {
                if (!ZevPushPrefs.isConfigured(context)) return
                val app = context.applicationContext
                val pending = goAsync()
                Thread({
                    try {
                        ZevInbox.sync(app, missed = true)
                    } catch (_: Exception) {
                    } finally {
                        // A push may start the live connection again from the background.
                        ZevPushService.start(app)
                        pending.finish()
                    }
                }, "ZevCloudWake").start()
            }
        }
    }
}
