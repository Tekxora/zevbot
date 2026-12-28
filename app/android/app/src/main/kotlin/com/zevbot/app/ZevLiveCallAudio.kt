package com.zevbot.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Handler
import android.os.Looper
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Full-duplex native Android audio engine for ZevBot Gemini Live Calling:
 * - 16 kHz mono PCM16 microphone capture with hardware AEC/NS when available
 * - 24 kHz mono PCM16 low-latency streaming playback with instant barge-in flush
 * - Instant WAV voice preview playback for Per-Bot Voice Settings
 */
object ZevLiveCallAudio {
    const val CHANNEL = "com.zevbot.app/live_call_audio"
    const val REQ_CALL_AUDIO = 4209

    private val mainHandler = Handler(Looper.getMainLooper())
    private var channel: MethodChannel? = null
    private var activityRef: Activity? = null
    private var pendingStartResult: MethodChannel.Result? = null

    private var record: AudioRecord? = null
    private var aec: AcousticEchoCanceler? = null
    private var ns: NoiseSuppressor? = null
    private var track: AudioTrack? = null
    private var captureThread: Thread? = null
    @Volatile private var running = false
    @Volatile private var muted = false

    private var previewTrack: AudioTrack? = null
    private var previewThread: Thread? = null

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
                        writePcm24k(bytes)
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
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            am.mode = AudioManager.MODE_IN_COMMUNICATION
            @Suppress("DEPRECATION")
            am.isSpeakerphoneOn = true

            val recRate = 16000
            val minRec = AudioRecord.getMinBufferSize(
                recRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT
            ).coerceAtLeast(3200)

            val ar = AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                recRate,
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

            val playRate = 24000
            val minPlay = AudioTrack.getMinBufferSize(
                playRate,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT
            ).coerceAtLeast(4800)

            val at = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(playRate)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setBufferSizeInBytes(minPlay * 3)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()

            record = ar
            track = at
            muted = false
            running = true
            at.play()
            ar.startRecording()

            captureThread = Thread({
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

    private fun writePcm24k(bytes: ByteArray) {
        val at = track ?: return
        try {
            if (at.playState != AudioTrack.PLAYSTATE_PLAYING) {
                at.play()
            }
            at.write(bytes, 0, bytes.size, AudioTrack.WRITE_NON_BLOCKING)
        } catch (_: Exception) {
        }
    }

    private fun flushPlaybackInternal() {
        val at = track ?: return
        try {
            at.pause()
            at.flush()
            at.play()
        } catch (_: Exception) {
        }
    }

    private fun setSpeakerInternal(activity: Activity, on: Boolean) {
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            @Suppress("DEPRECATION")
            am.isSpeakerphoneOn = on
        } catch (_: Exception) {
        }
    }

    private fun stopCallInternal(activity: Activity) {
        running = false
        try { captureThread?.join(250) } catch (_: Exception) {}
        captureThread = null
        try { aec?.release() } catch (_: Exception) {}
        aec = null
        try { ns?.release() } catch (_: Exception) {}
        ns = null
        try {
            record?.stop()
            record?.release()
        } catch (_: Exception) {}
        record = null
        try {
            track?.pause()
            track?.flush()
            track?.stop()
            track?.release()
        } catch (_: Exception) {}
        track = null
        try {
            val am = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
            am.mode = AudioManager.MODE_NORMAL
        } catch (_: Exception) {}
    }

    private fun playWavPreviewInternal(wav: ByteArray) {
        stopWavPreviewInternal()
        // Parse sample rate from standard PCM WAV header (bytes 24..28 little-endian)
        val sampleRate = if (wav.size >= 44) {
            ByteBuffer.wrap(wav, 24, 4).order(ByteOrder.LITTLE_ENDIAN).int.coerceIn(8000, 48000)
        } else 24000
        val pcmOffset = 44.coerceAtMost(wav.size)
        val pcm = wav.copyOfRange(pcmOffset, wav.size)
        if (pcm.isEmpty()) return

        previewThread = Thread({
            try {
                val at = AudioTrack.Builder()
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build()
                    )
                    .setAudioFormat(
                        AudioFormat.Builder()
                            .setSampleRate(sampleRate)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                            .build()
                    )
                    .setBufferSizeInBytes(pcm.size.coerceAtLeast(4800))
                    .setTransferMode(AudioTrack.MODE_STATIC)
                    .build()
                previewTrack = at
                at.write(pcm, 0, pcm.size)
                at.play()
                val durationMs = ((pcm.size.toLong() * 1000L) / (sampleRate * 2L)).coerceIn(200, 15000)
                Thread.sleep(durationMs + 150)
                mainHandler.post { channel?.invokeMethod("onPreviewEnded", null) }
            } catch (_: Exception) {
            }
        }, "zev-wav-preview").apply { start() }
    }

    private fun stopWavPreviewInternal() {
        try { previewThread?.interrupt() } catch (_: Exception) {}
        previewThread = null
        try {
            previewTrack?.stop()
            previewTrack?.release()
        } catch (_: Exception) {}
        previewTrack = null
    }
}
