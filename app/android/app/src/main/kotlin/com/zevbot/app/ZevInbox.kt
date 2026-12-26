package com.zevbot.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/**
 * The one way a message becomes a notification: ask the server for everything after the last
 * message this phone showed. The live stream, a reconnect and the wake-up alarm all call [sync],
 * so a message is never lost while the phone was offline and never shown twice.
 */
object ZevInbox {
    private val lock = Any()
    private const val MAX_IMAGE_BYTES = 20L * 1024 * 1024
    private const val IMAGE_SIDE = 1024

    /** Returns false when the session has ended; [missed] keeps out what was already read elsewhere. */
    fun sync(context: Context, missed: Boolean): Boolean {
        if (!ZevPushPrefs.isConfigured(context)) return true
        synchronized(lock) {
            val after = ZevPushPrefs.lastSeen(context)
            val query = if (after < 0) "" else "?after=$after&missed=$missed"
            val conn = open(context, "/api/notifications$query") ?: return true
            val answer = try {
                val code = conn.responseCode
                if (code == 401) return false
                if (code != 200) return true
                JSONObject(conn.inputStream.bufferedReader().use { it.readText() })
            } finally {
                conn.disconnect()
            }
            val items = answer.optJSONArray("items")
            val last = answer.optLong("last", after)
            for (i in 0 until (items?.length() ?: 0)) {
                val item = items?.optJSONObject(i) ?: continue
                show(context, item)
                ZevPushPrefs.setLastSeen(context, maxOf(after, item.optLong("id")))
            }
            ZevPushPrefs.setLastSeen(context, last)
            return true
        }
    }

    fun show(context: Context, item: JSONObject) {
        val botId = item.optString("botId")
        val key = item.optString("key")
        if (botId.isEmpty() || !ZevPushPrefs.markNotified(context, key)) return
        // The owner is looking at this chat right now.
        if (ZevPushState.appForeground && ZevPushState.activeBotId == botId) return
        val bot = ZevBot(botId, item.optString("botName", "ZevBot"), item.optString("color"))
        ZevPushPrefs.cacheBot(context, bot)

        val files = item.optJSONArray("files")
        val lines = mutableListOf(item.optString("text"))
        val images = mutableListOf<Pair<String, String>>()
        for (i in 0 until (files?.length() ?: 0)) {
            val file = files?.optJSONObject(i) ?: continue
            val name = file.optString("name")
            when (file.optString("kind")) {
                "image" -> images.add(name to file.optString("url"))
                "video" -> lines.add("🎬 $name")
                "audio" -> lines.add("🎵 $name")
                else -> lines.add("📄 $name")
            }
        }
        if (images.isNotEmpty()) lines.add(if (images.size == 1) "📷 Photo" else "📷 ${images.size} photos")
        val at = item.optLong("at", System.currentTimeMillis())
        // The words come first, at once; the picture joins the same notification when it is here.
        val text = lines.filter { it.isNotBlank() }.joinToString("\n")
        ZevNotificationHelper.add(context, bot, ZevNotificationHelper.Entry(key, text, at))
        if (images.isEmpty()) return
        val uri = images.take(3).firstNotNullOfOrNull { (_, url) -> picture(context, key, url) } ?: return
        ZevNotificationHelper.attachImage(context, bot, key, uri)
    }

    fun open(context: Context, path: String, method: String = "GET"): HttpURLConnection? {
        val base = ZevPushPrefs.baseUrl(context)?.trimEnd('/') ?: return null
        val session = ZevPushPrefs.sessionCookie(context) ?: return null
        val url = URL(base + path)
        return (url.openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 15_000
            readTimeout = 30_000
            useCaches = false
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Cookie", "__Host-zev_session=$session")
            if (method != "GET") {
                val port = if (url.port > 0) ":${url.port}" else ""
                setRequestProperty("Origin", "${url.protocol}://${url.host}$port")
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }
    }

    /** Downloads a picture and keeps a small copy the notification shade can read. */
    private fun picture(context: Context, key: String, url: String): Uri? {
        val dir = File(context.cacheDir, "files/notify").apply { mkdirs() }
        // Pictures of old notifications are not needed any more.
        dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 3 * 86_400_000L }?.forEach { it.delete() }
        val raw = File(dir, "raw.tmp")
        val out = File(dir, key.filter { it.isLetterOrDigit() } + ".jpg")
        return try {
            val conn = open(context, url) ?: return null
            try {
                if (conn.responseCode != 200 || conn.contentLengthLong > MAX_IMAGE_BYTES) return null
                conn.inputStream.use { input -> raw.outputStream().use { input.copyTo(it) } }
            } finally {
                conn.disconnect()
            }
            val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(raw.path, size)
            val longest = maxOf(size.outWidth, size.outHeight)
            if (longest <= 0) return null
            var sample = 1
            while (longest / (sample * 2) >= IMAGE_SIDE) sample *= 2
            val image = BitmapFactory.decodeFile(raw.path, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
            // A tall picture would push the words out of the notification: show its middle, wide.
            val height = minOf(image.height, image.width * 9 / 16)
            val wide = Bitmap.createBitmap(image, 0, (image.height - height) / 2, image.width, height)
            out.outputStream().use { wide.compress(Bitmap.CompressFormat.JPEG, 86, it) }
            image.recycle()
            FileProvider.getUriForFile(context, context.packageName + ".files", out)
        } catch (_: Exception) {
            null
        } finally {
            raw.delete()
        }
    }
}
