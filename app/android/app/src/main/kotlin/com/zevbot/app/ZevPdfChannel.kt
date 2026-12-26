package com.zevbot.app

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.pdf.PdfRenderer
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors

/**
 * Renders PDF pages with Android's built-in PdfRenderer, so a PDF attachment opens inside the
 * app with no extra library. Dart saves the file to the cache folder and asks for the page
 * count, then for each page as a PNG at the width it needs. Work runs off the main thread.
 */
object ZevPdfChannel {
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())

    fun register(messenger: BinaryMessenger) {
        MethodChannel(messenger, "com.zevbot.app/pdf").setMethodCallHandler { call, result ->
            val path = call.argument<String>("path")
            if (path.isNullOrEmpty() || !File(path).isFile) {
                result.error("missing", "The PDF file is missing.", null)
                return@setMethodCallHandler
            }
            when (call.method) {
                "pageCount" -> worker.execute {
                    try {
                        val count = open(path).use { it.pageCount }
                        main.post { result.success(count) }
                    } catch (e: Exception) {
                        main.post { result.error("open", "This PDF couldn't be opened.", e.message) }
                    }
                }
                "renderPage" -> {
                    val index = call.argument<Int>("index") ?: 0
                    val width = (call.argument<Int>("width") ?: 1080).coerceIn(200, 2400)
                    worker.execute {
                        try {
                            val png = open(path).use { renderer ->
                                renderer.openPage(index.coerceIn(0, renderer.pageCount - 1)).use { page ->
                                    val height = (width.toLong() * page.height / page.width.coerceAtLeast(1)).toInt().coerceIn(1, 6000)
                                    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                                    bitmap.eraseColor(Color.WHITE)
                                    page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                                    val out = ByteArrayOutputStream()
                                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
                                    bitmap.recycle()
                                    out.toByteArray()
                                }
                            }
                            main.post { result.success(png) }
                        } catch (e: Exception) {
                            main.post { result.error("render", "This page couldn't be shown.", e.message) }
                        }
                    }
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun open(path: String): PdfRenderer =
        PdfRenderer(ParcelFileDescriptor.open(File(path), ParcelFileDescriptor.MODE_READ_ONLY))
}
