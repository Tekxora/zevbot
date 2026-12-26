package com.zevbot.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.ColorUtils
import androidx.core.graphics.drawable.IconCompat

object ZevNotificationHelper {
    const val CHANNEL_SERVICE = "zev_service"
    const val CHANNEL_MESSAGES = "zev_messages"
    const val SERVICE_NOTIFICATION_ID = 42
    const val KEY_TEXT_REPLY = "key_text_reply"
    const val EXTRA_BOT_ID = "zev_bot_id"

    const val EXTRA_READ = "zev_read"

    /** One line of a bot's conversation in the shade. */
    class Entry(val key: String, val text: String, val at: Long, val mine: Boolean = false, var image: Uri? = null)

    private val historyLock = Any()
    private val botHistory = HashMap<String, MutableList<Entry>>()
    private val repliedAt = HashMap<String, Long>()

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        val serviceChannel = NotificationChannel(
            CHANNEL_SERVICE,
            "Background connection",
            NotificationManager.IMPORTANCE_MIN
        ).apply {
            description = "Keeps ZevBot connected for instant self-hosted notifications"
            setShowBadge(false)
            enableVibration(false)
            setSound(null, null)
        }
        nm.createNotificationChannel(serviceChannel)

        val msgChannel = NotificationChannel(
            CHANNEL_MESSAGES,
            "Replies and requests",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "New replies and permission requests from your bots"
            setShowBadge(true)
        }
        nm.createNotificationChannel(msgChannel)
    }

    fun buildServiceNotification(context: Context): Notification {
        ensureChannels(context)
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pi = PendingIntent.getActivity(
            context,
            SERVICE_NOTIFICATION_ID,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(context, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.ic_stat_zev)
            .setContentTitle("ZevBot connected")
            .setContentText("Listening for bot messages")
            .setOngoing(true)
            .setSilent(true)
            .setShowWhen(false)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(pi)
            .build()
    }

    fun notificationIdForBot(botId: String): Int {
        return 1000 + ((botId.hashCode() and 0x7FFFFFFF) % 100000)
    }

    fun clearBotNotifications(context: Context, botId: String) {
        synchronized(historyLock) {
            botHistory.remove(botId)
            repliedAt.remove(botId)
        }
        try {
            NotificationManagerCompat.from(context).cancel(notificationIdForBot(botId))
        } catch (_: Exception) {
        }
    }

    /** The owner read this chat on another device. A reply just sent from here stays visible. */
    fun readElsewhere(context: Context, botId: String) {
        val known = synchronized(historyLock) {
            botHistory.containsKey(botId) && System.currentTimeMillis() - (repliedAt[botId] ?: 0L) > 15_000L
        }
        if (known) clearBotNotifications(context, botId)
    }

    fun add(context: Context, bot: ZevBot, entry: Entry, silent: Boolean = false, allowReply: Boolean = true) {
        if (!canPostNotifications(context)) return
        ensureChannels(context)
        val entries = synchronized(historyLock) {
            val list = botHistory.getOrPut(bot.id) { mutableListOf() }
            list.add(entry)
            while (list.size > 8) list.removeAt(0)
            if (entry.mine) repliedAt[bot.id] = System.currentTimeMillis()
            list.toList()
        }
        post(context, bot, entries, silent, allowReply)
    }

    /** Puts the downloaded picture into the message already in the shade, without a second sound. */
    fun attachImage(context: Context, bot: ZevBot, key: String, uri: Uri) {
        if (!canPostNotifications(context)) return
        val entries = synchronized(historyLock) {
            val list = botHistory[bot.id] ?: return
            (list.lastOrNull { it.key == key } ?: return).image = uri
            list.toList()
        }
        post(context, bot, entries, silent = true, allowReply = true)
    }

    fun reply(context: Context, bot: ZevBot, text: String) =
        add(context, bot, Entry("me", text, System.currentTimeMillis(), mine = true), silent = true)

    fun replyError(context: Context, bot: ZevBot, text: String) =
        add(context, bot, Entry("error", text, System.currentTimeMillis()), silent = true)

    fun signedOut(context: Context) {
        if (!canPostNotifications(context)) return
        ensureChannels(context)
        val note = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_zev)
            .setContentTitle("Sign in to ZevBot again")
            .setContentText("Your sign-in ended, so new messages can't reach this phone.")
            .setContentIntent(openApp(context, null, SERVICE_NOTIFICATION_ID + 1))
            .setAutoCancel(true)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(SERVICE_NOTIFICATION_ID + 1, note)
        } catch (_: SecurityException) {
        }
    }

    private fun openApp(context: Context, botId: String?, code: Int): PendingIntent {
        val open = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            if (botId != null) putExtra(EXTRA_BOT_ID, botId)
        }
        return PendingIntent.getActivity(context, code, open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    }

    private fun post(context: Context, bot: ZevBot, entries: List<Entry>, silent: Boolean, allowReply: Boolean) {
        val id = notificationIdForBot(bot.id)
        val icon = IconCompat.createWithAdaptiveBitmap(face(bot.color))
        val me = Person.Builder().setName("You").build()
        val them = Person.Builder().setName(bot.name).setKey(bot.id).setIcon(icon).setImportant(true).build()
        val style = NotificationCompat.MessagingStyle(me)
        for (e in entries) {
            val who = if (e.mine) me else them
            // A message shows either its words or its picture, so the picture is a line of its own.
            // The words come last: Android keeps the end visible when there is little room.
            e.image?.let { style.addMessage(NotificationCompat.MessagingStyle.Message("Photo", e.at - 1, who).setData("image/jpeg", it)) }
            style.addMessage(NotificationCompat.MessagingStyle.Message(e.text, e.at, who))
        }
        // A conversation shortcut gives the notification the bot's own face, as chat apps have.
        try {
            val open = Intent(context, MainActivity::class.java).setAction(Intent.ACTION_VIEW).putExtra(EXTRA_BOT_ID, bot.id)
            ShortcutManagerCompat.pushDynamicShortcut(
                context,
                ShortcutInfoCompat.Builder(context, "bot_${bot.id}")
                    .setShortLabel(bot.name)
                    .setIcon(icon)
                    .setPerson(them)
                    .setLongLived(true)
                    .setIntent(open)
                    .build()
            )
        } catch (_: Exception) {
        }
        val builder = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_zev)
            .setContentTitle(bot.name)
            .setContentText(entries.lastOrNull()?.text ?: "New message")
            .setStyle(style)
            .setShortcutId("bot_${bot.id}")
            .setContentIntent(openApp(context, bot.id, id))
            .setAutoCancel(true)
            .setShowWhen(true)
            .setWhen(entries.lastOrNull()?.at ?: System.currentTimeMillis())
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setSilent(silent)
        if (!silent) builder.setDefaults(NotificationCompat.DEFAULT_ALL)

        if (allowReply) {
            fun action(name: String, read: Boolean, code: Int): PendingIntent {
                val intent = Intent(context, NotificationReplyReceiver::class.java).apply {
                    action = "${context.packageName}.$name"
                    putExtra(EXTRA_BOT_ID, bot.id)
                    putExtra(EXTRA_READ, read)
                }
                // Only the typed reply is written into the intent, so only that one may change.
                val change = if (read) PendingIntent.FLAG_IMMUTABLE else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
                return PendingIntent.getBroadcast(context, code, intent, PendingIntent.FLAG_UPDATE_CURRENT or change)
            }
            builder.addAction(
                NotificationCompat.Action.Builder(R.drawable.ic_stat_zev, "Reply", action("ACTION_DIRECT_REPLY", false, id))
                    .addRemoteInput(RemoteInput.Builder(KEY_TEXT_REPLY).setLabel("Reply to ${bot.name}").build())
                    .setAllowGeneratedReplies(true)
                    .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
                    .setShowsUserInterface(false)
                    .build()
            )
            builder.addAction(
                NotificationCompat.Action.Builder(R.drawable.ic_stat_zev, "Mark as read", action("ACTION_MARK_READ", true, id))
                    .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_MARK_AS_READ)
                    .setShowsUserInterface(false)
                    .build()
            )
        }
        try {
            NotificationManagerCompat.from(context).notify(id, builder.build())
        } catch (_: SecurityException) {
        }
    }

    /** The bot's round face in its own colour: a soft ball with two eyes. */
    private fun face(color: String): Bitmap {
        val base = try {
            Color.parseColor(color)
        } catch (_: Exception) {
            Color.rgb(74, 88, 190)
        }
        val size = 216
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val light = ColorUtils.blendARGB(base, Color.WHITE, .45f)
        val dark = ColorUtils.blendARGB(base, Color.BLACK, .28f)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        paint.shader = RadialGradient(size * .4f, size * .34f, size * .62f, intArrayOf(light, base, dark), floatArrayOf(0f, .55f, 1f), Shader.TileMode.CLAMP)
        canvas.drawPaint(paint)
        paint.shader = null
        paint.color = if (ColorUtils.calculateLuminance(base) > .6) Color.rgb(30, 32, 44) else Color.WHITE
        for (x in listOf(.41f, .59f)) canvas.drawOval(size * (x - .045f), size * .42f, size * (x + .045f), size * .57f, paint)
        return bitmap
    }

    private fun canPostNotifications(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
        }
        return true
    }
}
