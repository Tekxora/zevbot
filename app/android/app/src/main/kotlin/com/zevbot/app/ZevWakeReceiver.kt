package com.zevbot.app

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.SystemClock

/**
 * A quiet check about every 15 minutes, also while the phone sleeps: it shows what was missed and
 * starts the live connection again when the phone's battery saver ended it.
 */
class ZevWakeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (!ZevPushPrefs.isConfigured(context)) return
        schedule(context)
        ZevPushService.start(context)
        val pending = goAsync()
        Thread({
            try {
                ZevInbox.sync(context, missed = true)
            } catch (_: Exception) {
            } finally {
                pending.finish()
            }
        }, "ZevWake").start()
    }

    companion object {
        private const val EVERY_MS = 15 * 60_000L

        private fun intent(context: Context) = PendingIntent.getBroadcast(
            context,
            7,
            Intent(context, ZevWakeReceiver::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        fun schedule(context: Context) {
            val alarms = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + EVERY_MS, intent(context))
        }

        fun cancel(context: Context) {
            (context.getSystemService(Context.ALARM_SERVICE) as AlarmManager).cancel(intent(context))
        }
    }
}
