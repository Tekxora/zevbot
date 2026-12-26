package com.zevbot.app

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.IBinder
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URL
import java.nio.charset.StandardCharsets
import java.util.concurrent.atomic.AtomicBoolean

class ZevPushService : Service() {
    private val running = AtomicBoolean(false)
    @Volatile
    private var worker: Thread? = null
    @Volatile
    private var activeConn: HttpURLConnection? = null
    @Volatile
    private var currentConfigKey: String? = null
    private val pause = Any()
    private var network: ConnectivityManager.NetworkCallback? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val notification = ZevNotificationHelper.buildServiceNotification(this)
        val serviceType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
        } else {
            0
        }
        ServiceCompat.startForeground(
            this,
            ZevNotificationHelper.SERVICE_NOTIFICATION_ID,
            notification,
            serviceType
        )

        if (!ZevPushPrefs.isConfigured(this)) {
            stopLoop()
            stopSelf()
            return START_NOT_STICKY
        }

        val configKey = "${ZevPushPrefs.baseUrl(this)}|${ZevPushPrefs.sessionCookie(this)}"
        if (!running.get() || configKey != currentConfigKey) {
            currentConfigKey = configKey
            startLoop()
        }
        watchNetwork()
        ZevWakeReceiver.schedule(this)
        ZevCloudWake.ensure(this)
        return START_STICKY
    }

    override fun onDestroy() {
        stopLoop()
        network?.let {
            try {
                (getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager).unregisterNetworkCallback(it)
            } catch (_: Exception) {
            }
        }
        network = null
        super.onDestroy()
    }

    private fun startLoop() {
        stopLoop()
        running.set(true)
        // Catching up touches the network and pictures, so it all stays on this one thread.
        val t = Thread({ runSseLoop() }, "ZevPushSse")
        t.isDaemon = true
        worker = t
        t.start()
    }

    private fun stopLoop() {
        running.set(false)
        activeConn?.let { conn ->
            Thread {
                try {
                    conn.disconnect()
                } catch (_: Exception) {
                }
            }.start()
        }
        activeConn = null
        worker?.interrupt()
        worker = null
    }

    private fun runSseLoop() {
        var backoffMs = 3_000L
        while (running.get() && worker === Thread.currentThread() && !Thread.currentThread().isInterrupted) {
            if (!ZevPushPrefs.isConfigured(this)) {
                stopSelf()
                return
            }
            val baseUrl = ZevPushPrefs.baseUrl(this)?.trimEnd('/') ?: return
            val session = ZevPushPrefs.sessionCookie(this) ?: return
            var conn: HttpURLConnection? = null
            try {
                val url = URL("$baseUrl/api/events")
                conn = (url.openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 15_000
                    readTimeout = 70_000
                    useCaches = false
                    instanceFollowRedirects = false
                    setRequestProperty("Accept", "text/event-stream")
                    setRequestProperty("Cache-Control", "no-cache")
                    setRequestProperty("Cookie", "__Host-zev_session=$session")
                }
                activeConn = conn
                val code = conn.responseCode
                if (code == 401) {
                    // Signed out: say so once, or messages would just stop coming.
                    ZevNotificationHelper.signedOut(this)
                    ZevPushPrefs.saveConfig(this, null, "", ZevPushPrefs.isEnabled(this))
                    stopSelf()
                    return
                }
                if (code == 200) {
                    backoffMs = 3_000L
                    // The stream is open now, so nothing can slip between this check and it.
                    ZevInbox.sync(this, missed = true)
                    BufferedReader(InputStreamReader(conn.inputStream, StandardCharsets.UTF_8)).use { reader ->
                        var eventName = "message"
                        val data = StringBuilder()
                        while (running.get() && worker === Thread.currentThread() && !Thread.currentThread().isInterrupted) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) {
                                if (data.isNotEmpty() && eventName == "message") {
                                    handleEventJson(data.toString())
                                }
                                eventName = "message"
                                data.setLength(0)
                            } else if (line.startsWith("event:")) {
                                eventName = line.substring(6).trim()
                            } else if (line.startsWith("data:")) {
                                if (data.isNotEmpty()) data.append('\n')
                                val raw = line.substring(5)
                                data.append(if (raw.startsWith(" ")) raw.substring(1) else raw)
                            }
                        }
                    }
                }
            } catch (_: Exception) {
                // Network drop or timeout: retry with exponential backoff below.
            } finally {
                try {
                    conn?.disconnect()
                } catch (_: Exception) {
                }
                if (activeConn === conn) activeConn = null
            }

            if (!running.get() || worker !== Thread.currentThread()) break
            try {
                synchronized(pause) { (pause as Object).wait(backoffMs) }
            } catch (_: InterruptedException) {
                break
            }
            backoffMs = (backoffMs * 2).coerceAtMost(30_000L)
        }
    }

    private fun handleEventJson(raw: String) {
        val obj = try {
            JSONObject(raw)
        } catch (_: Exception) {
            return
        }
        when (obj.optString("type")) {
            // Read on another device: the notification goes away here, too.
            "bot" -> {
                val bot = obj.optJSONObject("bot") ?: return
                if (!bot.optBoolean("unread", true)) ZevNotificationHelper.readElsewhere(this, bot.optString("id"))
            }
            "message" -> {
                val msg = obj.optJSONObject("message") ?: return
                when (msg.optString("role")) {
                    "", "user", "plan", "routine", "quick_ack", "agent", "peer", "peer_reply", "reply" -> return
                    "task" -> {
                        // A hand-off is told when it ends; its message is an old one by then.
                        val status = msg.optJSONObject("question")?.optString("status").orEmpty()
                        if (msg.optJSONObject("question")?.optBoolean("quiet") == true) return
                        if (status != "done" && status != "failed" && status != "stopped") return
                        val bot = obj.optJSONObject("bot")
                        val item = JSONObject()
                            .put("key", "${msg.opt("id")}:done")
                            .put("botId", msg.optString("botId"))
                            .put("botName", bot?.optString("name") ?: "ZevBot")
                            .put("color", bot?.optString("color") ?: "")
                            .put("text", msg.optString("text").trim().ifEmpty { "Task $status" })
                            .put("at", System.currentTimeMillis())
                        ZevInbox.show(this, item)
                    }
                    else -> ZevInbox.sync(this, missed = false)
                }
            }
            // The server says this connection missed something.
            "resync" -> ZevInbox.sync(this, missed = true)
        }
    }

    /** A new network (Wi-Fi to mobile data) reconnects at once, not after a timeout. */
    private fun watchNetwork() {
        if (network != null) return
        val callback = object : ConnectivityManager.NetworkCallback() {
            private var first = true
            override fun onAvailable(n: Network) {
                if (first) {
                    first = false
                    return
                }
                reconnect()
            }
        }
        try {
            (getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager).registerDefaultNetworkCallback(callback)
            network = callback
        } catch (_: Exception) {
        }
    }

    private fun reconnect() {
        val conn = activeConn
        // Closing a socket is network work, which Android forbids on the main thread.
        Thread {
            try {
                conn?.disconnect()
            } catch (_: Exception) {
            }
            synchronized(pause) { (pause as Object).notifyAll() }
        }.start()
    }

    companion object {
        fun start(context: Context) {
            if (!ZevPushPrefs.isConfigured(context)) return
            val intent = Intent(context, ZevPushService::class.java)
            try {
                ContextCompat.startForegroundService(context, intent)
            } catch (_: Exception) {
            }
        }

        fun stop(context: Context) {
            ZevWakeReceiver.cancel(context)
            val intent = Intent(context, ZevPushService::class.java)
            try {
                context.stopService(intent)
            } catch (_: Exception) {
            }
        }
    }
}
