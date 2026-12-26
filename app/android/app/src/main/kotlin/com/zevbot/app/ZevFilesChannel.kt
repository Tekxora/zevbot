package com.zevbot.app

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.util.concurrent.Executors

/** Lets another app read the one downloaded file it is asked to open. */
class ZevFileProvider : FileProvider()

/**
 * Saves a downloaded file straight into the phone's shared folders, with no file picker:
 * photos and videos into the gallery, music into Music, everything else into Downloads,
 * each in a "ZevBot" folder. Also opens a file in another app. Dart downloads to the cache
 * first and passes the path. Copying runs off the main thread.
 */
object ZevFilesChannel {
    const val REQ_STORAGE = 4202
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private var waiting: ((Boolean) -> Unit)? = null

    fun register(messenger: BinaryMessenger, activity: Activity) {
        MethodChannel(messenger, "com.zevbot.app/files").setMethodCallHandler { call, result ->
            val name = call.argument<String>("name").orEmpty().ifEmpty { "file" }
            val path = call.argument<String>("path")
            when (call.method) {
                "save" -> {
                    val file = File(path.orEmpty())
                    if (!file.isFile) {
                        result.error("missing", "The file is missing.", null)
                        return@setMethodCallHandler
                    }
                    withStorage(activity) { allowed ->
                        if (!allowed) {
                            result.error("denied", "Allow storage access to save files.", null)
                            return@withStorage
                        }
                        worker.execute {
                            try {
                                val saved = save(activity, file, name)
                                main.post { result.success(saved) }
                            } catch (e: Exception) {
                                main.post { result.error("save", "The file couldn't be saved.", e.message) }
                            }
                        }
                    }
                }
                "open" -> {
                    try {
                        val uri = call.argument<String>("uri")?.let(Uri::parse)
                            ?: FileProvider.getUriForFile(activity, activity.packageName + ".files", File(path.orEmpty()))
                        val view = Intent(Intent.ACTION_VIEW)
                            .setDataAndType(uri, mimeOf(name))
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        activity.startActivity(view)
                        result.success(true)
                    } catch (_: ActivityNotFoundException) {
                        result.success(false)
                    } catch (e: Exception) {
                        result.error("open", "The file couldn't be opened.", e.message)
                    }
                }
                else -> result.notImplemented()
            }
        }
    }

    fun onPermission(granted: Boolean) {
        val next = waiting
        waiting = null
        next?.invoke(granted)
    }

    /** Android 10 and later save without a permission; older phones ask once. */
    private fun withStorage(activity: Activity, next: (Boolean) -> Unit) {
        val permission = Manifest.permission.WRITE_EXTERNAL_STORAGE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q ||
            ContextCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED
        ) {
            next(true)
            return
        }
        waiting?.invoke(false)
        waiting = next
        ActivityCompat.requestPermissions(activity, arrayOf(permission), REQ_STORAGE)
    }

    private fun mimeOf(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    private fun save(activity: Activity, file: File, name: String): Map<String, String> {
        val mime = mimeOf(name)
        // The gallery can't show an SVG, so it goes with the documents.
        val kind = if (mime == "image/svg+xml") "file" else mime.substringBefore('/')
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return saveOld(activity, file, name, mime, kind)
        val external = MediaStore.VOLUME_EXTERNAL_PRIMARY
        val (table, folder, where) = when (kind) {
            "image" -> Triple(MediaStore.Images.Media.getContentUri(external), Environment.DIRECTORY_PICTURES, "Gallery")
            "video" -> Triple(MediaStore.Video.Media.getContentUri(external), Environment.DIRECTORY_MOVIES, "Gallery")
            "audio" -> Triple(MediaStore.Audio.Media.getContentUri(external), Environment.DIRECTORY_MUSIC, "Music")
            else -> Triple(MediaStore.Downloads.getContentUri(external), Environment.DIRECTORY_DOWNLOADS, "Downloads")
        }
        val resolver = activity.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            put(MediaStore.MediaColumns.RELATIVE_PATH, "$folder/ZevBot")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(table, values) ?: throw IllegalStateException("no entry")
        try {
            resolver.openOutputStream(uri)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
            resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
            resolver.delete(uri, null, null) // never leave half a file in the gallery
            throw e
        }
        return mapOf("uri" to uri.toString(), "where" to where)
    }

    @Suppress("DEPRECATION")
    private fun saveOld(activity: Activity, file: File, name: String, mime: String, kind: String): Map<String, String> {
        val (folder, where) = when (kind) {
            "image" -> Environment.DIRECTORY_PICTURES to "Gallery"
            "video" -> Environment.DIRECTORY_MOVIES to "Gallery"
            "audio" -> Environment.DIRECTORY_MUSIC to "Music"
            else -> Environment.DIRECTORY_DOWNLOADS to "Downloads"
        }
        val dir = File(Environment.getExternalStoragePublicDirectory(folder), "ZevBot").apply { mkdirs() }
        val stem = name.substringBeforeLast('.')
        val ext = name.substringAfterLast('.', "").let { if (it.isEmpty()) "" else ".$it" }
        var target = File(dir, name)
        var n = 1
        while (target.exists()) target = File(dir, "$stem ($n)$ext").also { n++ }
        try {
            file.copyTo(target)
        } catch (e: Exception) {
            target.delete()
            throw e
        }
        MediaScannerConnection.scanFile(activity, arrayOf(target.path), arrayOf(mime), null)
        // The cache copy is what another app is given to open, through the file provider.
        val uri = FileProvider.getUriForFile(activity, activity.packageName + ".files", file)
        return mapOf("uri" to uri.toString(), "where" to where)
    }
}
