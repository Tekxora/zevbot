package com.zevbot.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class ZevUpdateInstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == ZevAppUpdater.ACTION_INSTALL_RESULT) {
            ZevAppUpdater.onInstallBroadcast(context, intent)
        }
    }
}
