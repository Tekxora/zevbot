package com.zevbot.app

import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileInputStream
import java.security.MessageDigest
import java.util.concurrent.Executors

/**
 * Native Android in-app updater:
 * - Reports installed packageName / versionCode / versionName / unknown-sources permission
 * - Verifies downloaded APK size, SHA-256, packageName, newer versionCode, and matching signing certificate
 * - Installs via PackageInstaller with USER_ACTION_NOT_REQUIRED on Android 12+ (falling back to system prompt)
 */
object ZevAppUpdater {
    const val CHANNEL = "com.zevbot.app/app_updater"
    const val ACTION_INSTALL_RESULT = "com.zevbot.app.ACTION_UPDATE_INSTALL_RESULT"
    const val EXTRA_APK_PATH = "zev_update_apk_path"

    private val mainHandler = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor()
    private var channel: MethodChannel? = null
    private var appContext: Context? = null
    private var activityRef: Activity? = null

    fun register(messenger: BinaryMessenger, activity: Activity) {
        activityRef = activity
        appContext = activity.applicationContext
        val ch = MethodChannel(messenger, CHANNEL)
        channel = ch
        ch.setMethodCallHandler { call, result ->
            val ctx = appContext ?: activity.applicationContext
            when (call.method) {
                "getAppInfo" -> {
                    try {
                        val pi = getInstalledPackageInfo(ctx)
                        val canInstall = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            ctx.packageManager.canRequestPackageInstalls()
                        } else {
                            true
                        }
                        result.success(
                            mapOf(
                                "packageName" to ctx.packageName,
                                "versionCode" to getLongVersionCode(pi),
                                "versionName" to (pi.versionName ?: ""),
                                "canRequestPackageInstalls" to canInstall,
                                "sdkInt" to Build.VERSION.SDK_INT
                            )
                        )
                    } catch (e: Exception) {
                        result.error("APP_INFO_ERR", e.message ?: "Failed to read app info", null)
                    }
                }
                "openUnknownAppSourcesSettings" -> {
                    try {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            val intent = Intent(
                                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:${ctx.packageName}")
                            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            (activityRef ?: ctx).startActivity(intent)
                        }
                        result.success(true)
                    } catch (e: Exception) {
                        result.error("SETTINGS_ERR", e.message ?: "Could not open install settings", null)
                    }
                }
                "verifyAndInstallApk" -> {
                    val path = call.argument<String>("path") ?: ""
                    val expectedSize = (call.argument<Number>("expectedSize")?.toLong()) ?: 0L
                    val expectedSha256 = (call.argument<String>("expectedSha256") ?: "").trim().lowercase()
                    val expectedPackage = (call.argument<String>("expectedPackageName") ?: "").trim()
                    if (path.isEmpty() || expectedSha256.length != 64) {
                        result.error("INVALID_ARGS", "Missing APK path or SHA-256", null)
                        return@setMethodCallHandler
                    }
                    worker.execute {
                        val outcome = verifyAndInstall(ctx, path, expectedSize, expectedSha256, expectedPackage)
                        mainHandler.post { result.success(outcome) }
                    }
                }
                else -> result.notImplemented()
            }
        }
    }

    fun onInstallBroadcast(context: Context, intent: Intent) {
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: ""
        val apkPath = intent.getStringExtra(EXTRA_APK_PATH)

        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            @Suppress("DEPRECATION")
            val confirmIntent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
            } else {
                intent.getParcelableExtra(Intent.EXTRA_INTENT)
            }
            if (confirmIntent != null) {
                confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    (activityRef ?: context).startActivity(confirmIntent)
                    notifyFlutter("prompted", "Confirm installation to finish updating.")
                    return
                } catch (e: Exception) {
                    cleanupApk(apkPath)
                    notifyFlutter("error", e.message ?: "Could not open installer prompt.")
                    return
                }
            }
        }

        cleanupApk(apkPath)
        when (status) {
            PackageInstaller.STATUS_SUCCESS -> notifyFlutter("success", "Update installed.")
            PackageInstaller.STATUS_FAILURE_ABORTED -> notifyFlutter("cancelled", "Installation cancelled.")
            else -> notifyFlutter("error", if (message.isNotEmpty()) message else "Installation failed (code $status).")
        }
    }

    private fun notifyFlutter(status: String, message: String) {
        mainHandler.post {
            channel?.invokeMethod(
                "onInstallResult",
                mapOf("status" to status, "message" to message)
            )
        }
    }

    private fun cleanupApk(path: String?) {
        if (path.isNullOrEmpty()) return
        try {
            File(path).delete()
        } catch (_: Exception) {}
    }

    private fun verifyAndInstall(
        ctx: Context,
        path: String,
        expectedSize: Long,
        expectedSha256: String,
        expectedPackage: String
    ): Map<String, Any> {
        val file = File(path)
        if (!file.isFile) {
            return mapOf("status" to "error", "message" to "Downloaded APK file is missing.")
        }
        if (expectedSize > 0 && file.length() != expectedSize) {
            file.delete()
            return mapOf("status" to "error", "message" to "Downloaded APK size does not match server metadata.")
        }

        val actualSha = try {
            sha256File(file)
        } catch (e: Exception) {
            file.delete()
            return mapOf("status" to "error", "message" to "Could not hash downloaded APK: ${e.message}")
        }
        if (actualSha != expectedSha256) {
            file.delete()
            return mapOf("status" to "error", "message" to "Downloaded APK checksum verification failed.")
        }

        val pm = ctx.packageManager
        val installedInfo = getInstalledPackageInfo(ctx)
        val archiveInfo = getArchivePackageInfo(pm, path)
        if (archiveInfo == null) {
            file.delete()
            return mapOf("status" to "error", "message" to "Downloaded file is not a valid Android package.")
        }
        val expectedPkg = if (expectedPackage.isNotEmpty()) expectedPackage else ctx.packageName
        if (archiveInfo.packageName != ctx.packageName || archiveInfo.packageName != expectedPkg) {
            file.delete()
            return mapOf("status" to "error", "message" to "APK package name does not match this app.")
        }
        val installedCode = getLongVersionCode(installedInfo)
        val archiveCode = getLongVersionCode(archiveInfo)
        if (archiveCode <= installedCode) {
            file.delete()
            return mapOf("status" to "up_to_date", "message" to "App is already on the latest version.")
        }

        val installedCerts = certDigests(installedInfo)
        val archiveCerts = certDigests(archiveInfo)
        if (installedCerts.isEmpty() || archiveCerts.isEmpty() || installedCerts != archiveCerts) {
            file.delete()
            return mapOf("status" to "error", "message" to "APK signing certificate does not match the installed app.")
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !pm.canRequestPackageInstalls()) {
            return mapOf("status" to "needs_permission", "message" to "Allow ZevBot to install app updates in Android Settings.")
        }

        return try {
            val installer = pm.packageInstaller
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            params.setAppPackageName(ctx.packageName)
            params.setSize(file.length())
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                params.setPackageSource(PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE)
            }

            val sessionId = installer.createSession(params)
            installer.openSession(sessionId).use { session ->
                FileInputStream(file).use { input ->
                    session.openWrite("base.apk", 0, file.length()).use { out ->
                        val buf = ByteArray(64 * 1024)
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            out.write(buf, 0, n)
                        }
                        session.fsync(out)
                    }
                }
                val callbackIntent = Intent(ctx, ZevUpdateInstallReceiver::class.java).apply {
                    action = ACTION_INSTALL_RESULT
                    putExtra(EXTRA_APK_PATH, path)
                }
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
                val pi = PendingIntent.getBroadcast(ctx, sessionId, callbackIntent, flags)
                session.commit(pi.intentSender)
            }
            mapOf("status" to "committed", "message" to "Installing update…")
        } catch (e: Exception) {
            mapOf("status" to "error", "message" to (e.message ?: "Could not start package installer."))
        }
    }

    @Suppress("DEPRECATION")
    private fun getInstalledPackageInfo(ctx: Context): PackageInfo {
        val pm = ctx.packageManager
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.getPackageInfo(
                ctx.packageName,
                PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong())
            )
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            pm.getPackageInfo(ctx.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
        } else {
            pm.getPackageInfo(ctx.packageName, PackageManager.GET_SIGNATURES)
        }
    }

    @Suppress("DEPRECATION")
    private fun getArchivePackageInfo(pm: PackageManager, path: String): PackageInfo? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.getPackageArchiveInfo(
                path,
                PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong())
            )
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            pm.getPackageArchiveInfo(path, PackageManager.GET_SIGNING_CERTIFICATES)
        } else {
            pm.getPackageArchiveInfo(path, PackageManager.GET_SIGNATURES)
        }
    }

    @Suppress("DEPRECATION")
    private fun getLongVersionCode(info: PackageInfo): Long {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            info.longVersionCode
        } else {
            info.versionCode.toLong()
        }
    }

    @Suppress("DEPRECATION")
    private fun certDigests(info: PackageInfo): Set<String> {
        val sigs: Array<Signature> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val si = info.signingInfo ?: return emptySet()
            if (si.hasMultipleSigners()) si.apkContentsSigners else si.signingCertificateHistory
        } else {
            info.signatures ?: return emptySet()
        } ?: return emptySet()

        val md = MessageDigest.getInstance("SHA-256")
        return sigs.map { sig ->
            md.reset()
            md.digest(sig.toByteArray()).joinToString("") { "%02x".format(it) }
        }.toSet()
    }

    private fun sha256File(file: File): String {
        val md = MessageDigest.getInstance("SHA-256")
        FileInputStream(file).use { input ->
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                md.update(buf, 0, n)
            }
        }
        return md.digest().joinToString("") { "%02x".format(it) }
    }
}
