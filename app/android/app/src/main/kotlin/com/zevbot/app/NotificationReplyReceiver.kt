package com.zevbot.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.app.RemoteInput
import org.json.JSONObject

/** Sends a reply typed in the notification shade, or marks the chat as read. */
class NotificationReplyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val botId = intent.getStringExtra(ZevNotificationHelper.EXTRA_BOT_ID).orEmpty()
        if (botId.isEmpty()) return
        val read = intent.getBooleanExtra(ZevNotificationHelper.EXTRA_READ, false)
        val text = RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(ZevNotificationHelper.KEY_TEXT_REPLY)?.toString()?.trim().orEmpty()
        if (!read && text.isEmpty()) return
        val bot = ZevPushPrefs.bot(context, botId)
        if (read) ZevNotificationHelper.clearBotNotifications(context, botId)

        val pending = goAsync()
        Thread({
            try {
                val chat = "/api/bots/${Uri.encode(botId)}"
                if (read) {
                    post(context, "$chat/read", "{}")
                } else {
                    val code = post(context, "$chat/messages", JSONObject().put("text", text).toString())
                    when (code) {
                        in 200..299 -> ZevNotificationHelper.reply(context, bot, text)
                        0, 401 -> ZevNotificationHelper.replyError(context, bot, "Not sent: sign in to ZevBot again.\n“$text”")
                        else -> ZevNotificationHelper.replyError(context, bot, "Not sent, please try again.\n“$text”")
                    }
                }
            } catch (_: Exception) {
                if (!read) ZevNotificationHelper.replyError(context, bot, "Not sent: no connection.\n“$text”")
            } finally {
                pending.finish()
            }
        }, "ZevDirectReply").start()
    }

    private fun post(context: Context, path: String, body: String): Int {
        val conn = ZevInbox.open(context, path, "POST") ?: return 0
        return try {
            // Android gives a receiver about ten seconds.
            conn.connectTimeout = 8_000
            conn.readTimeout = 9_000
            conn.doOutput = true
            conn.outputStream.use { it.write(body.toByteArray()) }
            conn.responseCode
        } finally {
            conn.disconnect()
        }
    }
}
