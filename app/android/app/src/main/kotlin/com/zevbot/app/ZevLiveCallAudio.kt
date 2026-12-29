package com.zevbot.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AutomaticGainControl
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Full-duplex native Android audio engine for ZevBot Gemini Live Calling:
 * - 16 kHz mono PCM16 microphone capture with hardware AEC/NS/AGC when available
 * - 24 kHz mono PCM16 glitch-free queued streaming playback (dedicated audio thread +
 *   blocking AudioTrack writes + 60 ms pre-roll jitter buffer + odd-byte alignment)
 * - Instant barge-in flush via generation counter
 * - Proper RIFF/WAVE chunk-parsing preview playback for Per-Bot Voice Settings
 */
object ZevLiveCallAudio {
    const val CHANNEL = "com.zevbot.app/live_call_audio"
    const val REQ_CALL_AUDIO = 4209

    private const val PLAY_SAMPLE_RATE = 24000
    private const val REC_SAMPLE_RATE = 16000
    // ~60 ms of 24 kHz 16-bit mono PCM (24000 * 2 * 0.06 = 2880 bytes)
    private const val PREROLL_BYTES = 2880
    private const val MAX_QUEUED_CHUNKS = 512

    private val mainHandler = Handler(Looper.getMainLooper())
    private var channel: MethodChannel? = null
    private var activityRef: Activity? = null
    private var pendingStartResult: MethodChannel.Result? = null

    private var record: AudioRecord? = null
    private var aec: AcousticEchoCanceler? = null
    private var ns: NoiseSuppressor? = null
    private var agc: AutomaticGainControl? = null
    private var track: AudioTrack? = null
    private var captureThread: Thread? = null
    private var playbackThread: Thread? = null

    private val playbackQueue = LinkedBlockingQueue<ByteArray>(MAX_QUEUED_CHUNKS)
    private val playbackGen = AtomicInteger(0)
    private val carryLock = Any()
    private var carryByte: Byte? = null

    @Volatile private var running = false
    @Volatile private var muted = false

    private var previewTrack: AudioTrack? = null
    private var previewThread: Thread? = null
    @Volatile private var previewRunning = false
    private val previewGen = AtomicInteger(0)

    fun register(messenger: BinaryMessenger, activity: Activity) {
        activityRef = activity
        val ch = MethodChannel(messenger, CHANNEL)
        channel = ch
        ch.setMethodCallHandler { call, result ->
            when (call.method) {
                "startCall" -> {
                    val granted = ContextCompat.checkSelfPermission(
                        activity,
                        Manifest.permission.RECORD_AUDIO
                    ) == PackageManager.PERMISSION_GRANTED
                    if (!granted) {
                        pendingStartResult = result
                        ActivityCompat.requestPermissions(
                            activity,
                            arrayOf(Manifest.permission.RECORD_AUDIO),
                            REQ_CALL_AUDIO
                        )
                    } else {
                        startCallInternal(activity, result)
                    }
                }
                "stopCall" -> {
                    stopCallInternal(activity)
                    result.success(true)
                }
                "playPcm24k" -> {
                    val bytes = call.argument<ByteArray>("bytes")
                    if (bytes != null && bytes.isNotEmpty()) {
                        enqueuePcm24k(bytes)
                    }
                    result.success(true)
                }
                "flushPlayback" -> {
                    flushPlaybackInternal()
                    result.success(true)
                }
                "setMuted" -> {
                    muted = call.argument<Boolean>("muted") ?: false
                    result.success(true)
                }
                "setSpeaker" -> {
                    val on = call.argument<Boolean>("speaker") ?: true
                    setSpeakerInternal(activity, on)
                    result.success(true)
                }
                "playWavPreview" -> {
                    val bytes = call.argument<ByteArray>("bytes")
                    if (bytes != null && bytes.size > 44) {
                        playWavPreviewInternal(bytes)
                        result.success(true)
                    } else {
                        result.error("INVALID_WAV", "Empty or invalid WAV preview", null)
                    }
                }
                "stopWavPreview" -> {
                    stopWavPreviewInternal()
                    result.success(true)
                }
                else -> result.notImplemented()
            }
        }
    }

    fun onPermissionResult(granted: Boolean) {
        val pending = pendingStartResult ?: return
        pendingStartResult = null
        val act = activityRef
        if (granted && act != null) {
            startCallInternal(act, pending)
        } else {
            pending.error("PERMISSION_DENIED", "Microphone permission denied", null)
        }
    }

    fun release() {
        activityRef?.let { stopCallInternal(it) }
        stopWavPreviewInternal()
    }

    @SuppressLint("MissingPermission")
    private fun startCallInternal(activity: Activity, result: MethodChannel.Result) {
        stopCallInternal(activity)
        stopWavPreviewInternal()
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            am.mode = AudioManager.MODE_IN_COMMUNICATION
            if (!hasExternalAudioRoute(am)) {
                setSpeakerInternal(activity, true)
            }

            val minRec = AudioRecord.getMinBufferSize(
                REC_SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT
            ).coerceAtLeast(3200)

            val ar = AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                REC_SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                minRec * 2
            )
            if (ar.state != AudioRecord.STATE_INITIALIZED) {
                ar.release()
                result.error("AUDIO_INIT", "Could not initialize microphone capture", null)
                return
            }

            if (AcousticEchoCanceler.isAvailable()) {
                aec = AcousticEchoCanceler.create(ar.audioSessionId)?.apply { enabled = true }
            }
            if (NoiseSuppressor.isAvailable()) {
                ns = NoiseSuppressor.create(ar.audioSessionId)?.apply { enabled = true }
            }
            if (AutomaticGainControl.isAvailable()) {
                agc = AutomaticGainControl.create(ar.audioSessionId)?.apply { enabled = true }
            }

            val minPlay = AudioTrack.getMinBufferSize(
                PLAY_SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT
            ).coerceAtLeast(4800)
            // At least 250 ms hardware ring buffer to absorb scheduling jitter cleanly.
            val playBufSize = maxOf(minPlay * 4, PLAY_SAMPLE_RATE * 2 / 4)

            val at = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(PLAY_SAMPLE_RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setBufferSizeInBytes(playBufSize)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()

            playbackQueue.clear()
            synchronized(carryLock) { carryByte = null }
            playbackGen.incrementAndGet()

            record = ar
            track = at
            muted = false
            running = true
            ar.startRecording()

            playbackThread = Thread({
                try {
                    Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
                } catch (_: Exception) {}
                runPlaybackLoop(at)
            }, "zev-live-play").apply { start() }

            captureThread = Thread({
                try {
                    Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
                } catch (_: Exception) {}
                val chunk = ByteArray(1600) // 50ms at 16kHz mono PCM16
                while (running) {
                    val n = ar.read(chunk, 0, chunk.size)
                    if (n > 0 && !muted) {
                        val copy = chunk.copyOf(n)
                        mainHandler.post {
                            channel?.invokeMethod("onMicChunk", copy)
                        }
                    }
                }
            }, "zev-live-mic").apply { start() }

            result.success(true)
        } catch (e: Exception) {
            stopCallInternal(activity)
            result.error("AUDIO_ERR", e.message ?: "Live call audio error", null)
        }
    }

    private fun enqueuePcm24k(raw: ByteArray) {
        if (!running || raw.isEmpty()) return
        val aligned: ByteArray
        synchronized(carryLock) {
            val prev = carryByte
            val total = raw.size + (if (prev != null) 1 else 0)
            if (total < 2) {
                carryByte = raw[0]
                return
            }
            val evenLen = total and 1.inv()
            aligned = ByteArray(evenLen)
            var dst = 0
            var src = 0
            if (prev != null) {
                aligned[dst++] = prev
            }
            val copyCount = evenLen - dst
            System.arraycopy(raw, src, aligned, dst, copyCount)
            src += copyCount
            carryByte = if (src < raw.size) raw[src] else null
        }
        if (aligned.isEmpty()) return
        if (!playbackQueue.offer(aligned)) {
            playbackQueue.poll()
            playbackQueue.offer(aligned)
        }
    }

    private fun runPlaybackLoop(at: AudioTrack) {
        var started = false
        var prerollBytes = 0
        val prerollChunks = ArrayList<ByteArray>(8)
        var lastGen = playbackGen.get()

        while (running) {
            val curGen = playbackGen.get()
            if (curGen != lastGen) {
                prerollChunks.clear()
                prerollBytes = 0
                started = false
                lastGen = curGen
            }

            val chunk = try {
                playbackQueue.poll(40, TimeUnit.MILLISECONDS)
            } catch (_: InterruptedException) {
                break
            }

            if (chunk == null) {
                // Flush any partial pre-roll if the stream went quiet so short utterances still play.
                if (!started && prerollChunks.isNotEmpty()) {
                    if (playbackGen.get() == lastGen) {
                        started = startAndWriteAll(at, prerollChunks, lastGen)
                    }
                    prerollChunks.clear()
                    prerollBytes = 0
                }
                continue
            }

            if (playbackGen.get() != lastGen) continue

            if (!started) {
                prerollChunks.add(chunk)
                prerollBytes += chunk.size
                if (prerollBytes >= PREROLL_BYTES) {
                    started = startAndWriteAll(at, prerollChunks, lastGen)
                    prerollChunks.clear()
                    prerollBytes = 0
                }
            } else {
                writeChunkBlocking(at, chunk, lastGen)
            }
        }
    }

    private fun startAndWriteAll(at: AudioTrack, chunks: List<ByteArray>, gen: Int): Boolean {
        try {
            if (at.playState != AudioTrack.PLAYSTATE_PLAYING) {
                at.play()
            }
        } catch (_: Exception) {
            return false
        }
        for (c in chunks) {
            if (!running || playbackGen.get() != gen) return false
            writeChunkBlocking(at, c, gen)
        }
        return true
    }

    private fun writeChunkBlocking(at: AudioTrack, bytes: ByteArray, gen: Int) {
        var offset = 0
        while (offset < bytes.size && running && playbackGen.get() == gen) {
            val written = try {
                at.write(bytes, offset, bytes.size - offset, AudioTrack.WRITE_BLOCKING)
            } catch (_: Exception) {
                return
            }
            if (written <= 0) break
            offset += written
        }
    }

    private fun flushPlaybackInternal() {
        playbackGen.incrementAndGet()
        playbackQueue.clear()
        synchronized(carryLock) { carryByte = null }
        val at = track ?: return
        try {
            if (at.playState == AudioTrack.PLAYSTATE_PLAYING) {
                at.pause()
            }
            at.flush()
        } catch (_: Exception) {
        }
    }

    private fun hasExternalAudioRoute(am: AudioManager): Boolean {
        val outputs = am.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        return outputs.any { dev ->
            when (dev.type) {
                AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
                AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
                AudioDeviceInfo.TYPE_WIRED_HEADSET,
                AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_USB_HEADSET,
                AudioDeviceInfo.TYPE_USB_DEVICE -> true
                else -> {
                    (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
                        dev.type == AudioDeviceInfo.TYPE_HEARING_AID) ||
                    (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                        (dev.type == AudioDeviceInfo.TYPE_BLE_HEADSET ||
                            dev.type == AudioDeviceInfo.TYPE_BLE_SPEAKER))
                }
            }
        }
    }

    private fun setSpeakerInternal(activity: Activity, on: Boolean) {
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                if (on) {
                    val speaker = am.availableCommunicationDevices.firstOrNull {
                        it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
                    }
                    if (speaker != null) {
                        am.setCommunicationDevice(speaker)
                        return
                    }
                } else {
                    am.clearCommunicationDevice()
                    return
                }
            }
            @Suppress("DEPRECATION")
            am.isSpeakerphoneOn = on
        } catch (_: Exception) {
        }
    }

    private fun stopCallInternal(activity: Activity) {
        running = false
        playbackGen.incrementAndGet()
        playbackQueue.clear()
        synchronized(carryLock) { carryByte = null }
        try {
            track?.pause()
            track?.flush()
            track?.stop()
        } catch (_: Exception) {}
        try { playbackThread?.interrupt() } catch (_: Exception) {}
        try { playbackThread?.join(300) } catch (_: Exception) {}
        playbackThread = null
        try { captureThread?.join(250) } catch (_: Exception) {}
        captureThread = null
        try { aec?.release() } catch (_: Exception) {}
        aec = null
        try { ns?.release() } catch (_: Exception) {}
        ns = null
        try { agc?.release() } catch (_: Exception) {}
        agc = null
        try {
            record?.stop()
            record?.release()
        } catch (_: Exception) {}
        record = null
        try { track?.release() } catch (_: Exception) {}
        track = null
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                am.clearCommunicationDevice()
            }
            am.mode = AudioManager.MODE_NORMAL
        } catch (_: Exception) {}
    }

    private data class ParsedWav(
        val sampleRate: Int,
        val channels: Int,
        val dataOffset: Int,
        val dataSize: Int
    )

    private fun parseWav(wav: ByteArray): ParsedWav? {
        if (wav.size < 44) return null
        if (wav[0] != 'R'.code.toByte() || wav[1] != 'I'.code.toByte() ||
            wav[2] != 'F'.code.toByte() || wav[3] != 'F'.code.toByte() ||
            wav[8] != 'W'.code.toByte() || wav[9] != 'A'.code.toByte() ||
            wav[10] != 'V'.code.toByte() || wav[11] != 'E'.code.toByte()
        ) {
            return null
        }
        var sampleRate = 24000
        var channels = 1
        var dataOffset = -1
        var dataSize = 0
        var pos = 12
        while (pos + 8 <= wav.size) {
            val id = String(wav, pos, 4, Charsets.US_ASCII)
            val size = ByteBuffer.wrap(wav, pos + 4, 4).order(ByteOrder.LITTLE_ENDIAN).int
            if (size < 0) break
            val payloadStart = pos + 8
            if (id == "fmt " && payloadStart + 16 <= wav.size) {
                val bb = ByteBuffer.wrap(wav, payloadStart, 16).order(ByteOrder.LITTLE_ENDIAN)
                val audioFormat = bb.short.toInt() and 0xFFFF
                channels = (bb.short.toInt() and 0xFFFF).coerceIn(1, 2)
                sampleRate = bb.int.coerceIn(8000, 48000)
                if (audioFormat != 1) return null
            } else if (id == "data") {
                dataOffset = payloadStart
                dataSize = size.coerceAtMost(wav.size - payloadStart)
                break
            }
            pos = payloadStart + size + (size and 1)
        }
        if (dataOffset < 0 || dataSize < 2) return null
        val alignedSize = dataSize and 1.inv()
        return ParsedWav(sampleRate, channels, dataOffset, alignedSize)
    }

    private fun playWavPreviewInternal(wav: ByteArray) {
        stopWavPreviewInternal()
        val parsed = parseWav(wav) ?: run {
            mainHandler.post { channel?.invokeMethod("onPreviewEnded", null) }
            return
        }
        val channelMask = if (parsed.channels == 2) {
            AudioFormat.CHANNEL_OUT_STEREO
        } else {
            AudioFormat.CHANNEL_OUT_MONO
        }

        val gen = previewGen.incrementAndGet()
        previewRunning = true
        previewThread = Thread({
            var at: AudioTrack? = null
            try {
                val minBuf = AudioTrack.getMinBufferSize(
                    parsed.sampleRate,
                    channelMask,
                    AudioFormat.ENCODING_PCM_16BIT
                ).coerceAtLeast(4800)
                at = AudioTrack.Builder()
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build()
                    )
                    .setAudioFormat(
                        AudioFormat.Builder()
                            .setSampleRate(parsed.sampleRate)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setChannelMask(channelMask)
                            .build()
                    )
                    .setBufferSizeInBytes(minBuf * 2)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build()
                previewTrack = at
                at.play()

                var offset = parsed.dataOffset
                val end = parsed.dataOffset + parsed.dataSize
                val step = 4096
                while (previewRunning && previewGen.get() == gen && offset < end) {
                    val toWrite = minOf(step, end - offset)
                    val written = at.write(wav, offset, toWrite, AudioTrack.WRITE_BLOCKING)
                    if (written <= 0) break
                    offset += written
                }
                if (previewRunning && previewGen.get() == gen) {
                    // Wait briefly for the hardware buffer to drain cleanly.
                    val drainMs = ((minBuf.toLong() * 1000L) / (parsed.sampleRate * parsed.channels * 2L)).coerceIn(80, 400)
                    Thread.sleep(drainMs)
                }
            } catch (_: Exception) {
            } finally {
                try {
                    at?.stop()
                    at?.release()
                } catch (_: Exception) {}
                if (previewTrack === at) previewTrack = null
                if (previewGen.get() == gen) {
                    previewRunning = false
                    mainHandler.post { channel?.invokeMethod("onPreviewEnded", null) }
                }
            }
        }, "zev-wav-preview").apply { start() }
    }

    private fun stopWavPreviewInternal() {
        previewGen.incrementAndGet()
        previewRunning = false
        try {
            previewTrack?.pause()
            previewTrack?.flush()
            previewTrack?.stop()
        } catch (_: Exception) {}
        try { previewThread?.interrupt() } catch (_: Exception) {}
        try { previewThread?.join(200) } catch (_: Exception) {}
        previewThread = null
        try { previewTrack?.release() } catch (_: Exception) {}
        previewTrack = null
    }
}
