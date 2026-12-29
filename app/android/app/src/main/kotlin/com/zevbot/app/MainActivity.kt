package com.zevbot.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.content.Context
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.ToneGenerator
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.os.PowerManager
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity : FlutterActivity() {
    companion object {
        private const val REQ_RECORD_AUDIO = 4201
    }

    private var pushChannel: MethodChannel? = null
    private var voiceChannel: MethodChannel? = null
    private var voiceRecorder: MediaRecorder? = null
    private var voiceFile: File? = null
    private var pendingVoiceStartResult: MethodChannel.Result? = null
    private var pendingVoiceMode: String = "record"

    // Real-time on-device/Google SpeechRecognizer state (ur-PK + English)
    private val mainHandler = Handler(Looper.getMainLooper())
    private var speechRecognizer: SpeechRecognizer? = null
    private var speechActive: Boolean = false
    private var speechStopping: Boolean = false
    private val speechSegments = mutableListOf<String>()
    private var speechCurrentPartial: String = ""
    private var speechBestPartial: String = ""
    private var pendingStopResult: MethodChannel.Result? = null
    private var pendingStopTimeout: Runnable? = null
    private var recognizerStreamsMuted: Boolean = false
    private var speechErrors: Int = 0

    // Raw 16 kHz mono PCM for Gemini Live voice typing; also kept as a WAV file so the
    // recorded voice typing can take over if the live connection fails.
    private var pcmRecord: AudioRecord? = null
    private var pcmThread: Thread? = null
    @Volatile private var pcmRunning: Boolean = false
    private var pcmFile: File? = null
    private var pcmOut: java.io.FileOutputStream? = null
    @Volatile private var pcmBytes: Long = 0
    private var unmuteRunnable: Runnable? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        captureBotIntent(intent)
        restoreRecognizerAudio()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val botId = captureBotIntent(intent)
        if (botId != null) {
            pushChannel?.invokeMethod("openBot", botId)
        }
    }

    override fun onStop() {
        // Never rely on Dart alone for this: a stale "open" chat would silence its notifications.
        ZevPushState.appForeground = false
        ZevPushState.activeBotId = null
        // The phone never stays silent behind a dictation that was left open.
        restoreRecognizerAudio()
        super.onStop()
    }

    override fun onDestroy() {
        releaseSpeechRecognizer()
        restoreRecognizerAudio()
        releaseVoiceRecorder(deleteFile = true)
        releasePcmStream(deleteFile = true)
        ZevLiveCallAudio.release()
        super.onDestroy()
    }

    private fun captureBotIntent(intent: Intent?): String? {
        val botId = intent?.getStringExtra(ZevNotificationHelper.EXTRA_BOT_ID)
        if (!botId.isNullOrEmpty()) {
            ZevPushState.pendingOpenBotId = botId
            return botId
        }
        return null
    }

    private fun playSubtleVoiceTone(isStart: Boolean) {
        try {
            val tone = if (isStart) ToneGenerator.TONE_PROP_BEEP else ToneGenerator.TONE_PROP_ACK
            val tg = ToneGenerator(AudioManager.STREAM_MUSIC, 38)
            tg.startTone(tone, 65)
            mainHandler.postDelayed({
                try { tg.release() } catch (_: Exception) {}
            }, 140)
        } catch (_: Exception) {
        }
    }

    // Android's recogniser stops by itself every few seconds of silence and plays its chime each
    // time it starts again. Those sounds stay off for the whole dictation, not only at the start,
    // so a long one never sounds as if it had stopped.
    private val chimeStreams = intArrayOf(
        AudioManager.STREAM_NOTIFICATION, AudioManager.STREAM_SYSTEM, AudioManager.STREAM_MUSIC
    )

    private fun voicePrefs() = getSharedPreferences("zev_voice", Context.MODE_PRIVATE)

    private fun muteRecognizerChime() {
        unmuteRunnable?.let { mainHandler.removeCallbacks(it) }
        unmuteRunnable = null
        if (recognizerStreamsMuted) return
        val am = getSystemService(Context.AUDIO_SERVICE) as? AudioManager ?: return
        recognizerStreamsMuted = true
        // Only what is heard now: a stream the user muted stays theirs.
        val streams = chimeStreams.filter {
            try { !am.isStreamMute(it) } catch (_: Exception) { false }
        }
        // Remembered on disk: if the phone kills the app now, the next start gives the sound back.
        voicePrefs().edit().putStringSet("muted", streams.map { it.toString() }.toSet()).commit()
        for (stream in streams) {
            // Do Not Disturb may refuse one stream; the others still count.
            try { am.adjustStreamVolume(stream, AudioManager.ADJUST_MUTE, 0) } catch (_: Exception) {}
        }
    }

    /** The recogniser's closing chime comes a moment after it stops, so the sound returns later. */
    private fun restoreRecognizerAudioSoon(then: () -> Unit = {}) {
        unmuteRunnable?.let { mainHandler.removeCallbacks(it) }
        val r = Runnable {
            restoreRecognizerAudio()
            then()
        }
        unmuteRunnable = r
        mainHandler.postDelayed(r, 450)
    }

    private fun restoreRecognizerAudio() {
        unmuteRunnable?.let { mainHandler.removeCallbacks(it) }
        unmuteRunnable = null
        recognizerStreamsMuted = false
        val streams = voicePrefs().getStringSet("muted", null).orEmpty().mapNotNull { it.toIntOrNull() }
        if (streams.isEmpty()) return
        val am = getSystemService(Context.AUDIO_SERVICE) as? AudioManager ?: return
        for (stream in streams) {
            try { am.adjustStreamVolume(stream, AudioManager.ADJUST_UNMUTE, 0) } catch (_: Exception) {}
        }
        voicePrefs().edit().remove("muted").apply()
    }

    private fun pickMoreComplete(a: String, b: String): String {
        val ta = a.trim()
        val tb = b.trim()
        if (ta.isEmpty()) return tb
        if (tb.isEmpty()) return ta
        val wa = ta.split(Regex("\\s+")).size
        val wb = tb.split(Regex("\\s+")).size
        return when {
            wb > wa -> tb
            wa > wb -> ta
            tb.length > ta.length -> tb
            else -> ta
        }
    }

    private fun appendSegmentDedup(segment: String) {
        val clean = segment.trim()
        if (clean.isEmpty()) return
        if (speechSegments.isEmpty()) {
            speechSegments.add(clean)
            return
        }
        val prev = speechSegments.last()
        if (prev.equals(clean, ignoreCase = true)) return
        if (clean.startsWith(prev, ignoreCase = true)) {
            speechSegments[speechSegments.lastIndex] = clean
            return
        }
        if (prev.endsWith(clean, ignoreCase = true)) return
        // Deduplicate small word overlap between end of prev and start of clean
        val prevWords = prev.split(Regex("\\s+"))
        val newWords = clean.split(Regex("\\s+"))
        val maxOverlap = minOf(6, prevWords.size, newWords.size)
        var overlap = 0
        for (k in maxOverlap downTo 1) {
            val tail = prevWords.subList(prevWords.size - k, prevWords.size).joinToString(" ")
            val head = newWords.subList(0, k).joinToString(" ")
            if (tail.equals(head, ignoreCase = true)) {
                overlap = k
                break
            }
        }
        if (overlap > 0) {
            val remainder = newWords.subList(overlap, newWords.size).joinToString(" ").trim()
            if (remainder.isNotEmpty()) speechSegments.add(remainder)
        } else {
            speechSegments.add(clean)
        }
    }

    private fun commitCurrentPass(finalCandidate: String) {
        val bestPartial = pickMoreComplete(speechCurrentPartial, speechBestPartial)
        val chosen = pickMoreComplete(finalCandidate, bestPartial)
        if (chosen.isNotEmpty()) {
            appendSegmentDedup(chosen)
        }
        speechCurrentPartial = ""
        speechBestPartial = ""
    }

    private fun combinedLiveTranscript(): String {
        val base = speechSegments.joinToString(" ").trim()
        val part = pickMoreComplete(speechCurrentPartial, speechBestPartial).trim()
        return when {
            base.isEmpty() -> part
            part.isEmpty() -> base
            base.endsWith(part, ignoreCase = true) -> base
            part.startsWith(base, ignoreCase = true) -> part
            else -> "$base $part"
        }
    }

    private fun emitLivePartial() {
        val text = combinedLiveTranscript()
        mainHandler.post {
            voiceChannel?.invokeMethod("onPartial", text)
        }
    }

    private fun createSpeechIntent(): Intent {
        return Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, "ur-PK")
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_PREFERENCE, "ur-PK")
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 60000L)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 60000L)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_MINIMUM_LENGTH_MILLIS, 60000L)
        }
    }

    private fun startSpeechListeningPass() {
        if (!speechActive || speechStopping) return
        try {
            muteRecognizerChime()
            speechRecognizer?.startListening(createSpeechIntent())
        } catch (_: Exception) {
            speechErrors++
            if (speechErrors > 6) voiceChannel?.invokeMethod("onSpeechEnded", null)
            else mainHandler.postDelayed({ startSpeechListeningPass() }, 700)
        }
    }

    private fun finishPendingStop(finalCandidate: String) {
        pendingStopTimeout?.let { mainHandler.removeCallbacks(it) }
        pendingStopTimeout = null
        commitCurrentPass(finalCandidate)
        val finalText = combinedLiveTranscript()
        val cb = pendingStopResult
        pendingStopResult = null
        speechStopping = false
        releaseSpeechRecognizer()
        restoreRecognizerAudioSoon { playSubtleVoiceTone(isStart = false) }
        cb?.success(finalText)
    }

    private fun startLiveSpeech(result: MethodChannel.Result) {
        mainHandler.post {
            if (!SpeechRecognizer.isRecognitionAvailable(this)) {
                result.error("UNAVAILABLE", "On-device speech recognition is unavailable", null)
                return@post
            }
            releaseVoiceRecorder(deleteFile = true)
            releaseSpeechRecognizer()
            speechSegments.clear()
            speechCurrentPartial = ""
            speechBestPartial = ""
            speechStopping = false
            speechActive = true
            try {
                val sr = SpeechRecognizer.createSpeechRecognizer(this)
                sr.setRecognitionListener(object : RecognitionListener {
                    override fun onReadyForSpeech(params: Bundle?) {
                        voiceChannel?.invokeMethod("onReady", true)
                    }
                    override fun onBeginningOfSpeech() {}
                    override fun onRmsChanged(rmsdB: Float) {
                        if (!speechActive) return
                        val norm = ((rmsdB + 2.0f) / 12.0f).coerceIn(0.08f, 1.0f).toDouble()
                        voiceChannel?.invokeMethod("onRms", norm)
                    }
                    override fun onBufferReceived(buffer: ByteArray?) {}
                    override fun onEndOfSpeech() {}
                    override fun onError(error: Int) {
                        if (speechStopping) {
                            finishPendingStop("")
                            return
                        }
                        if (!speechActive) return
                        // Never drop mid-speech words if Google emits silence/no-match before restarting
                        commitCurrentPass("")
                        emitLivePartial()
                        val silence = error == SpeechRecognizer.ERROR_NO_MATCH ||
                            error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT
                        // A short network or service hiccup must not end a long dictation either.
                        if (!silence) speechErrors++
                        if (speechErrors > 6 || error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS) {
                            voiceChannel?.invokeMethod("onSpeechEnded", null)
                            return
                        }
                        val wait = when {
                            silence -> 120L
                            error == SpeechRecognizer.ERROR_CLIENT -> 200L
                            else -> 700L
                        }
                        if (!silence) try { speechRecognizer?.cancel() } catch (_: Exception) {}
                        mainHandler.postDelayed({ startSpeechListeningPass() }, wait)
                    }
                    override fun onResults(results: Bundle?) {
                        speechErrors = 0
                        val best = results
                            ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                            ?.firstOrNull()
                            ?.trim()
                            .orEmpty()
                        if (speechStopping) {
                            finishPendingStop(best)
                            return
                        }
                        commitCurrentPass(best)
                        emitLivePartial()
                        if (speechActive) {
                            mainHandler.postDelayed({ startSpeechListeningPass() }, 80)
                        }
                    }
                    override fun onPartialResults(partialResults: Bundle?) {
                        if (!speechActive && !speechStopping) return
                        val partial = partialResults
                            ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                            ?.firstOrNull()
                            ?.trim()
                            .orEmpty()
                        if (partial.isNotEmpty()) {
                            speechErrors = 0
                            speechCurrentPartial = partial
                            speechBestPartial = pickMoreComplete(speechBestPartial, partial)
                            emitLivePartial()
                        }
                    }
                    override fun onEvent(eventType: Int, params: Bundle?) {}
                })
                speechRecognizer = sr
                speechErrors = 0
                playSubtleVoiceTone(isStart = true)
                // Our own short tone first, then silence for the recogniser's chimes.
                mainHandler.postDelayed({ startSpeechListeningPass() }, 150)
                result.success(true)
            } catch (e: Exception) {
                releaseSpeechRecognizer()
                result.error("UNAVAILABLE", e.message ?: "Failed to start live speech", null)
            }
        }
    }

    private fun stopLiveSpeechGracefully(result: MethodChannel.Result) {
        mainHandler.post {
            val sr = speechRecognizer
            if (sr == null) {
                val text = combinedLiveTranscript()
                releaseSpeechRecognizer()
                restoreRecognizerAudioSoon { playSubtleVoiceTone(isStart = false) }
                result.success(text)
                return@post
            }
            if (speechStopping) {
                finishPendingStop("")
                result.success("")
                return@post
            }
            speechActive = false
            speechStopping = true
            pendingStopResult = result
            val timeout = Runnable { finishPendingStop("") }
            pendingStopTimeout = timeout
            mainHandler.postDelayed(timeout, 1800)
            try {
                sr.stopListening()
            } catch (_: Exception) {
                finishPendingStop("")
            }
        }
    }

    private fun releaseSpeechRecognizer(): String {
        pendingStopTimeout?.let { mainHandler.removeCallbacks(it) }
        pendingStopTimeout = null
        val staleCb = pendingStopResult
        pendingStopResult = null
        commitCurrentPass("")
        val finalText = combinedLiveTranscript()
        speechActive = false
        speechStopping = false
        speechCurrentPartial = ""
        speechBestPartial = ""
        speechSegments.clear()
        val sr = speechRecognizer
        speechRecognizer = null
        try {
            if (sr != null) {
                try { sr.stopListening() } catch (_: Exception) {}
                try { sr.cancel() } catch (_: Exception) {}
                try { sr.destroy() } catch (_: Exception) {}
            }
        } finally {
            if (recognizerStreamsMuted) restoreRecognizerAudioSoon()
        }
        staleCb?.success(finalText)
        return finalText
    }

    private fun startVoiceRecording(result: MethodChannel.Result) {
        releaseSpeechRecognizer()
        releaseVoiceRecorder(deleteFile = true)
        try {
            val outFile = File(cacheDir, "zev_vt_${System.currentTimeMillis()}.m4a")
            val recorder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                MediaRecorder(this)
            } else {
                @Suppress("DEPRECATION")
                MediaRecorder()
            }
            var started = false
            for (src in intArrayOf(MediaRecorder.AudioSource.VOICE_RECOGNITION, MediaRecorder.AudioSource.MIC)) {
                try {
                    recorder.reset()
                    recorder.setAudioSource(src)
                    recorder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
                    recorder.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
                    recorder.setAudioChannels(1)
                    recorder.setAudioSamplingRate(16000)
                    recorder.setAudioEncodingBitRate(64000)
                    recorder.setOutputFile(outFile.absolutePath)
                    recorder.prepare()
                    recorder.start()
                    started = true
                    break
                } catch (_: Exception) {
                }
            }
            if (!started) throw IllegalStateException("Microphone failed to initialize")
            voiceRecorder = recorder
            voiceFile = outFile
            result.success(outFile.absolutePath)
        } catch (e: Exception) {
            releaseVoiceRecorder(deleteFile = true)
            result.error("RECORD_START_FAILED", e.message ?: "Failed to start recording", null)
        }
    }

    // The caller checks RECORD_AUDIO before this runs.
    @SuppressLint("MissingPermission")
    private fun startPcmStream(result: MethodChannel.Result) {
        releaseSpeechRecognizer()
        releaseVoiceRecorder(deleteFile = true)
        releasePcmStream(deleteFile = true)
        try {
            val rate = 16000
            val minBuf = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            if (minBuf <= 0) throw IllegalStateException("Microphone failed to initialize")
            var record: AudioRecord? = null
            for (src in intArrayOf(MediaRecorder.AudioSource.VOICE_RECOGNITION, MediaRecorder.AudioSource.MIC)) {
                try {
                    val r = AudioRecord(src, rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(minBuf, 6400) * 2)
                    if (r.state == AudioRecord.STATE_INITIALIZED) {
                        record = r
                        break
                    }
                    r.release()
                } catch (_: Exception) {
                }
            }
            val rec = record ?: throw IllegalStateException("Microphone failed to initialize")
            val file = File(cacheDir, "zev_vt_${System.currentTimeMillis()}.wav")
            val out = java.io.FileOutputStream(file)
            out.write(ByteArray(44))
            pcmRecord = rec
            pcmFile = file
            pcmOut = out
            pcmBytes = 0
            pcmRunning = true
            rec.startRecording()
            val thread = Thread {
                val buf = ByteArray(3200) // 100 ms
                while (pcmRunning) {
                    var n = 0
                    while (n < buf.size && pcmRunning) {
                        val r = rec.read(buf, n, buf.size - n)
                        if (r <= 0) break
                        n += r
                    }
                    if (n <= 0) {
                        try { Thread.sleep(10) } catch (_: InterruptedException) { break }
                        continue
                    }
                    val chunk = buf.copyOf(n)
                    try {
                        out.write(chunk)
                        pcmBytes += n
                    } catch (_: Exception) {
                    }
                    var peak = 0
                    var i = 0
                    while (i + 1 < n) {
                        val sample = ((chunk[i].toInt() and 0xff) or (chunk[i + 1].toInt() shl 8)).toShort().toInt()
                        val a = kotlin.math.abs(sample)
                        if (a > peak) peak = a
                        i += 2
                    }
                    val level = (peak / 32767.0).coerceIn(0.0, 1.0)
                    mainHandler.post {
                        voiceChannel?.invokeMethod("onPcm", chunk)
                        voiceChannel?.invokeMethod("onRms", level)
                    }
                }
            }
            pcmThread = thread
            thread.start()
            result.success(file.absolutePath)
        } catch (e: Exception) {
            releasePcmStream(deleteFile = true)
            result.error("RECORD_START_FAILED", e.message ?: "Failed to start recording", null)
        }
    }

    private fun writeWavHeader(file: File, dataBytes: Long) {
        val rate = 16000
        val header = java.nio.ByteBuffer.allocate(44).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        header.put("RIFF".toByteArray())
        header.putInt((36 + dataBytes).toInt())
        header.put("WAVE".toByteArray())
        header.put("fmt ".toByteArray())
        header.putInt(16)
        header.putShort(1.toShort())
        header.putShort(1.toShort())
        header.putInt(rate)
        header.putInt(rate * 2)
        header.putShort(2.toShort())
        header.putShort(16.toShort())
        header.put("data".toByteArray())
        header.putInt(dataBytes.toInt())
        java.io.RandomAccessFile(file, "rw").use { raf ->
            raf.seek(0)
            raf.write(header.array())
        }
    }

    private fun releasePcmStream(deleteFile: Boolean): String? {
        pcmRunning = false
        try {
            pcmThread?.join(600)
        } catch (_: Exception) {
        }
        pcmThread = null
        try {
            pcmRecord?.stop()
        } catch (_: Exception) {
        }
        try {
            pcmRecord?.release()
        } catch (_: Exception) {
        }
        pcmRecord = null
        try {
            pcmOut?.close()
        } catch (_: Exception) {
        }
        pcmOut = null
        val file = pcmFile
        pcmFile = null
        if (file == null) return null
        if (deleteFile || pcmBytes <= 0) {
            try {
                file.delete()
            } catch (_: Exception) {
            }
            return null
        }
        return try {
            writeWavHeader(file, pcmBytes)
            file.absolutePath
        } catch (_: Exception) {
            null
        }
    }

    private fun releaseVoiceRecorder(deleteFile: Boolean): String? {
        val path = voiceFile?.absolutePath
        try {
            voiceRecorder?.stop()
        } catch (_: Exception) {
        }
        try {
            voiceRecorder?.reset()
            voiceRecorder?.release()
        } catch (_: Exception) {
        }
        voiceRecorder = null
        if (deleteFile) {
            try {
                voiceFile?.delete()
            } catch (_: Exception) {
            }
            voiceFile = null
            return null
        }
        val valid = voiceFile != null && voiceFile!!.exists() && voiceFile!!.length() > 0
        voiceFile = null
        return if (valid) path else null
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == ZevLiveCallAudio.REQ_CALL_AUDIO) {
            ZevLiveCallAudio.onPermissionResult(grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED)
        }
        if (requestCode == ZevFilesChannel.REQ_STORAGE) {
            ZevFilesChannel.onPermission(grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED)
        }
        if (requestCode == REQ_RECORD_AUDIO) {
            val pending = pendingVoiceStartResult
            val mode = pendingVoiceMode
            pendingVoiceStartResult = null
            if (pending != null) {
                val granted = grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED
                if (granted) {
                    when (mode) {
                        "live" -> startLiveSpeech(pending)
                        "pcm" -> startPcmStream(pending)
                        else -> startVoiceRecording(pending)
                    }
                } else {
                    pending.error("PERMISSION_DENIED", "Microphone permission denied", null)
                }
            }
        }
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        ZevPdfChannel.register(flutterEngine.dartExecutor.binaryMessenger)
        ZevFilesChannel.register(flutterEngine.dartExecutor.binaryMessenger, this)
        ZevLiveCallAudio.register(flutterEngine.dartExecutor.binaryMessenger, this)
        ZevAppUpdater.register(flutterEngine.dartExecutor.binaryMessenger, this)
        val channel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "zev/push_service")
        pushChannel = channel
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "configure" -> {
                    val baseUrl = call.argument<String>("baseUrl")
                    val sessionCookie = call.argument<String>("sessionCookie")
                    val enabled = call.argument<Boolean>("enabled") ?: false
                    val rawNames = call.argument<Map<*, *>>("botNames")
                    val botNames = rawNames?.entries
                        ?.mapNotNull { (k, v) ->
                            val ks = k?.toString()
                            val vs = v?.toString()
                            if (!ks.isNullOrEmpty() && !vs.isNullOrEmpty()) ks to vs else null
                        }
                        ?.toMap()
                    // While the session is still there to say so.
                    if (!enabled) ZevCloudWake.forget(this)
                    ZevPushPrefs.saveConfig(this, baseUrl, sessionCookie, enabled, botNames)
                    if (ZevPushPrefs.isConfigured(this)) {
                        ZevPushService.start(this)
                        ZevCloudWake.ensure(this)
                    } else {
                        ZevPushService.stop(this)
                    }
                    result.success(true)
                }
                "setForegroundState" -> {
                    val foreground = call.argument<Boolean>("foreground") ?: false
                    val activeBotId = call.argument<String>("activeBotId")
                    ZevPushState.appForeground = foreground
                    ZevPushState.activeBotId = activeBotId
                    if (foreground && !activeBotId.isNullOrEmpty()) {
                        ZevNotificationHelper.clearBotNotifications(this, activeBotId)
                    }
                    result.success(true)
                }
                "markNotified" -> {
                    val key = call.argument<String>("key").orEmpty()
                    if (key.isNotEmpty()) ZevPushPrefs.markNotified(this, key)
                    result.success(true)
                }
                "sendTest" -> {
                    ZevNotificationHelper.add(
                        this,
                        ZevBot("zev_test", "ZevBot", "#5B5FC7"),
                        ZevNotificationHelper.Entry("test", "Notifications work. You can read whole messages here and reply without opening ZevBot.", System.currentTimeMillis()),
                        allowReply = false
                    )
                    result.success(true)
                }
                // Without this, Android's battery saver may cut the connection while the phone sleeps.
                "batteryFree" -> result.success((getSystemService(POWER_SERVICE) as PowerManager).isIgnoringBatteryOptimizations(packageName))
                "askBatteryFree" -> {
                    try {
                        startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))
                        result.success(true)
                    } catch (_: Exception) {
                        result.success(false)
                    }
                }
                // The phone maker's own list of apps that may start by themselves, where it has one.
                "hasAutostart" -> result.success(autostartScreen() != null)
                "openAutostart" -> {
                    val open = autostartScreen() ?: Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName"))
                    result.success(
                        try {
                            startActivity(open.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                            true
                        } catch (_: Exception) {
                            try {
                                startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                                true
                            } catch (_: Exception) {
                                false
                            }
                        }
                    )
                }
                "consumeInitialBotId" -> {
                    val id = ZevPushState.pendingOpenBotId
                    ZevPushState.pendingOpenBotId = null
                    result.success(id)
                }
                else -> result.notImplemented()
            }
        }

        val vChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "com.zevbot.app/voice_typing")
        voiceChannel = vChannel
        vChannel.setMethodCallHandler { call, result ->
            when (call.method) {
                "startLiveSpeech" -> {
                    val granted = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO
                    ) == PackageManager.PERMISSION_GRANTED
                    if (granted) {
                        startLiveSpeech(result)
                    } else {
                        pendingVoiceStartResult?.error("CANCELLED", "Superseded by new recording request", null)
                        pendingVoiceMode = "live"
                        pendingVoiceStartResult = result
                        ActivityCompat.requestPermissions(
                            this,
                            arrayOf(Manifest.permission.RECORD_AUDIO),
                            REQ_RECORD_AUDIO
                        )
                    }
                }
                "stopLiveSpeech" -> {
                    stopLiveSpeechGracefully(result)
                }
                "cancelLiveSpeech" -> {
                    mainHandler.post {
                        releaseSpeechRecognizer()
                        result.success(true)
                    }
                }
                "startRecording" -> {
                    val granted = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO
                    ) == PackageManager.PERMISSION_GRANTED
                    if (granted) {
                        startVoiceRecording(result)
                    } else {
                        pendingVoiceStartResult?.error("CANCELLED", "Superseded by new recording request", null)
                        pendingVoiceMode = "record"
                        pendingVoiceStartResult = result
                        ActivityCompat.requestPermissions(
                            this,
                            arrayOf(Manifest.permission.RECORD_AUDIO),
                            REQ_RECORD_AUDIO
                        )
                    }
                }
                "startPcmStream" -> {
                    val granted = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO
                    ) == PackageManager.PERMISSION_GRANTED
                    if (granted) {
                        startPcmStream(result)
                    } else {
                        pendingVoiceStartResult?.error("CANCELLED", "Superseded by new recording request", null)
                        pendingVoiceMode = "pcm"
                        pendingVoiceStartResult = result
                        ActivityCompat.requestPermissions(
                            this,
                            arrayOf(Manifest.permission.RECORD_AUDIO),
                            REQ_RECORD_AUDIO
                        )
                    }
                }
                "stopPcmStream" -> {
                    result.success(releasePcmStream(deleteFile = false))
                }
                "cancelPcmStream" -> {
                    releasePcmStream(deleteFile = true)
                    result.success(true)
                }
                "getAmplitude" -> {
                    val amp = try {
                        (voiceRecorder?.maxAmplitude ?: 0).toDouble() / 32767.0
                    } catch (_: Exception) {
                        0.0
                    }
                    result.success(amp.coerceIn(0.0, 1.0))
                }
                "stopRecording" -> {
                    val path = releaseVoiceRecorder(deleteFile = false)
                    result.success(path)
                }
                "cancelRecording" -> {
                    releaseVoiceRecorder(deleteFile = true)
                    result.success(true)
                }
                else -> result.notImplemented()
            }
        }

        val webViewChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "com.zevbot.app/webview")
        webViewChannel.setMethodCallHandler { call, result ->
            when (call.method) {
                "setSessionCookie" -> {
                    val url = call.argument<String>("url").orEmpty()
                    val cookieHeader = call.argument<String>("cookie").orEmpty()
                    if (url.isNotEmpty() && cookieHeader.isNotEmpty()) {
                        try {
                            val cm = android.webkit.CookieManager.getInstance()
                            cm.setAcceptCookie(true)
                            for (part in cookieHeader.split(";")) {
                                val trimmed = part.trim()
                                if (trimmed.contains("=")) {
                                    cm.setCookie(url, "$trimmed; Path=/; Secure; HttpOnly; SameSite=Lax")
                                }
                            }
                            cm.flush()
                            result.success(true)
                        } catch (e: Exception) {
                            result.error("COOKIE_ERROR", e.message ?: "Failed to set WebView cookie", null)
                        }
                    } else {
                        result.success(false)
                    }
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun autostartScreen(): Intent? = listOf(
        "com.transsion.phonemaster" to "com.cyin.himgr.autostart.AutoStartActivity",
        "com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity",
        "com.coloros.safecenter" to "com.coloros.safecenter.startupapp.StartupAppListActivity",
        "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
        "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
    ).map { (pkg, screen) -> Intent().setComponent(android.content.ComponentName(pkg, screen)) }
        .firstOrNull { it.resolveActivity(packageManager) != null }
}
