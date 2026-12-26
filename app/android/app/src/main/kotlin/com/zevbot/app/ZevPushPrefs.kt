package com.zevbot.app

import android.content.Context
import org.json.JSONObject

object ZevPushState {
    @Volatile
    var appForeground: Boolean = false

    @Volatile
    var activeBotId: String? = null

    @Volatile
    var pendingOpenBotId: String? = null
}

/** A bot as its notifications show it. */
data class ZevBot(val id: String, val name: String, val color: String = "")

object ZevPushPrefs {
    private const val PREFS = "zev_push_prefs"
    private const val KEY_BASE_URL = "base_url"
    private const val KEY_SESSION = "session_cookie"
    private const val KEY_ENABLED = "enabled"
    private const val KEY_BOT_NAMES = "bot_names"
    private const val KEY_LAST = "last_seen"
    private const val KEY_SHOWN = "shown"
    private const val KEY_COLOR = "color_"
    private val shownLock = Any()

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun saveConfig(
        context: Context,
        baseUrl: String?,
        sessionCookie: String?,
        enabled: Boolean,
        botNames: Map<String, String>? = null
    ) {
        val edit = prefs(context).edit()
            .putBoolean(KEY_ENABLED, enabled)
        if (baseUrl != null) {
            // Message ids belong to one server.
            if (baseUrl(context) != baseUrl) edit.remove(KEY_LAST).remove(KEY_SHOWN)
            edit.putString(KEY_BASE_URL, baseUrl)
        }
        if (sessionCookie != null) {
            if (sessionCookie.isEmpty()) {
                edit.remove(KEY_SESSION)
            } else {
                edit.putString(KEY_SESSION, sessionCookie)
            }
        }
        if (botNames != null && botNames.isNotEmpty()) {
            val current = loadBotNamesMap(context)
            current.putAll(botNames)
            val json = JSONObject()
            for ((k, v) in current) {
                if (k.isNotEmpty() && v.isNotEmpty()) json.put(k, v)
            }
            edit.putString(KEY_BOT_NAMES, json.toString())
        }
        edit.apply()
    }

    fun cacheBotName(context: Context, botId: String, name: String) {
        if (botId.isEmpty() || name.isEmpty()) return
        val current = loadBotNamesMap(context)
        if (current[botId] == name) return
        current[botId] = name
        val json = JSONObject()
        for ((k, v) in current) {
            json.put(k, v)
        }
        prefs(context).edit().putString(KEY_BOT_NAMES, json.toString()).apply()
    }

    /** The last message id shown on this phone, or -1. Kept on disk: Android ends the app often. */
    fun lastSeen(context: Context): Long = prefs(context).getLong(KEY_LAST, -1)

    fun setLastSeen(context: Context, id: Long) {
        if (id > lastSeen(context)) prefs(context).edit().putLong(KEY_LAST, id).commit()
    }

    /** True the first time a message is about to be shown. */
    fun markNotified(context: Context, key: String): Boolean {
        if (key.isEmpty()) return true
        synchronized(shownLock) {
            val shown = prefs(context).getString(KEY_SHOWN, "").orEmpty().split(',').filter { it.isNotEmpty() }
            if (key in shown) return false
            prefs(context).edit().putString(KEY_SHOWN, (shown + key).takeLast(200).joinToString(",")).commit()
            return true
        }
    }

    fun cacheBot(context: Context, bot: ZevBot) {
        cacheBotName(context, bot.id, bot.name)
        if (bot.color.isNotEmpty() && botColor(context, bot.id) != bot.color) {
            prefs(context).edit().putString(KEY_COLOR + bot.id, bot.color).apply()
        }
    }

    fun botColor(context: Context, botId: String): String = prefs(context).getString(KEY_COLOR + botId, "").orEmpty()

    fun bot(context: Context, botId: String) = ZevBot(botId, botName(context, botId), botColor(context, botId))

    fun botName(context: Context, botId: String): String {
        return loadBotNamesMap(context)[botId] ?: "ZevBot"
    }

    private fun loadBotNamesMap(context: Context): MutableMap<String, String> {
        val raw = prefs(context).getString(KEY_BOT_NAMES, null) ?: return mutableMapOf()
        val out = mutableMapOf<String, String>()
        try {
            val obj = JSONObject(raw)
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                val v = obj.optString(k, "")
                if (k.isNotEmpty() && v.isNotEmpty()) out[k] = v
            }
        } catch (_: Exception) {
        }
        return out
    }

    fun baseUrl(context: Context): String? = prefs(context).getString(KEY_BASE_URL, null)

    fun sessionCookie(context: Context): String? = prefs(context).getString(KEY_SESSION, null)

    fun isEnabled(context: Context): Boolean = prefs(context).getBoolean(KEY_ENABLED, false)

    fun isConfigured(context: Context): Boolean {
        return isEnabled(context) &&
            !baseUrl(context).isNullOrBlank() &&
            !sessionCookie(context).isNullOrBlank()
    }
}
