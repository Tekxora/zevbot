import AVFoundation
import Cocoa
import FlutterMacOS

/// Native macOS MethodChannel for Desktop window/floating-avatar control and
/// full-duplex AVAudioEngine 16kHz/24kHz PCM Live Calling + WAV preview playback.
class DesktopChannel {
    private let desktopCh: FlutterMethodChannel
    private let audioCh: FlutterMethodChannel
    private let voiceTyping: VoiceTyping
    private weak var window: MainFlutterWindow?

    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var previewPlayer: AVAudioPlayer?
    private var muted: Bool = false

    init(messenger: FlutterBinaryMessenger, window: MainFlutterWindow) {
        self.window = window
        self.desktopCh = FlutterMethodChannel(name: "com.zevbot.app/desktop", binaryMessenger: messenger)
        self.audioCh = FlutterMethodChannel(name: "com.zevbot.app/live_call_audio", binaryMessenger: messenger)

        self.voiceTyping = VoiceTyping(messenger: messenger)

        desktopCh.setMethodCallHandler { [weak self] call, result in
            guard let self = self, let win = self.window else {
                result(false)
                return
            }
            let args = call.arguments as? [String: Any] ?? [:]
            switch call.method {
            case "setKeepFloatingAvatarOnClose":
                win.setKeepFloatingAvatarOnClose(args["enabled"] as? Bool ?? true)
                result(true)
            case "enterFloatingAvatarMode":
                win.enterFloatingAvatarMode(x: args["x"] as? Double, y: args["y"] as? Double)
                result(true)
            case "startWindowDrag":
                if let event = NSApp.currentEvent, event.type == .leftMouseDragged || event.type == .leftMouseDown {
                    win.performDrag(with: event)
                }
                result(true)
            case "zoomWindow":
                win.performZoom(nil)
                result(true)
            case "restoreMainWindow":
                win.restoreMainWindow()
                result(true)
            case "moveFloatingWindow":
                win.moveFloatingWindow(dx: args["dx"] as? Double ?? 0, dy: args["dy"] as? Double ?? 0)
                result(true)
            case "setFloatingPopupExpanded":
                win.setFloatingPopupExpanded(args["expanded"] as? Bool ?? false)
                result(true)
            case "openOsPermissionSettings":
                let kind = args["kind"] as? String ?? "accessibility"
                let urlStr = kind == "screen_recording"
                    ? "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                    : "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                // Asking puts ZevBot in that list, so the owner only has to switch it on.
                if kind == "screen_recording" {
                    CGRequestScreenCaptureAccess()
                } else {
                    _ = AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
                }
                if let url = URL(string: urlStr) {
                    NSWorkspace.shared.open(url)
                }
                result(true)
            default:
                result(FlutterMethodNotImplemented)
            }
        }

        audioCh.setMethodCallHandler { [weak self] call, result in
            guard let self = self else {
                result(false)
                return
            }
            let args = call.arguments as? [String: Any] ?? [:]
            switch call.method {
            case "startCall":
                self.startCallAudio()
                result(true)
            case "stopCall":
                self.stopCallAudio()
                result(true)
            case "playPcm24k":
                if let data = (args["bytes"] as? FlutterStandardTypedData)?.data {
                    self.playPcm24k(data)
                }
                result(true)
            case "flushPlayback":
                self.playerNode?.stop()
                self.playerNode?.play()
                result(true)
            case "setMuted":
                self.muted = args["muted"] as? Bool ?? false
                result(true)
            case "setSpeaker":
                result(true)
            case "playWavPreview":
                if let data = (args["bytes"] as? FlutterStandardTypedData)?.data {
                    self.previewPlayer?.stop()
                    self.previewPlayer = try? AVAudioPlayer(data: data)
                    self.previewPlayer?.play()
                }
                result(true)
            case "stopWavPreview":
                self.previewPlayer?.stop()
                self.previewPlayer = nil
                result(true)
            default:
                result(FlutterMethodNotImplemented)
            }
        }
    }

    func notifyFloatingModeChanged(_ floating: Bool) {
        desktopCh.invokeMethod("onFloatingModeChanged", arguments: floating)
    }

    private func startCallAudio() {
        stopCallAudio()
        let engine = AVAudioEngine()
        let player = AVAudioPlayerNode()
        engine.attach(player)
        if let outFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24000, channels: 1, interleaved: true) {
            engine.connect(player, to: engine.mainMixerNode, format: outFormat)
        }
        try? MicTap.install(on: engine) { [weak self] pcm, _ in
            guard let self = self, !self.muted else { return }
            DispatchQueue.main.async {
                self.audioCh.invokeMethod("onMicChunk", arguments: FlutterStandardTypedData(bytes: pcm))
            }
        }
        do {
            try engine.start()
            player.play()
        } catch {
            NSLog("ZevBot call audio did not start: \(error)")
        }
        audioEngine = engine
        playerNode = player
    }

    private func playPcm24k(_ data: Data) {
        guard let player = playerNode,
              let fmt = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24000, channels: 1, interleaved: true) else { return }
        let frames = UInt32(data.count / 2)
        guard frames > 0, let buf = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: frames), let dst = buf.int16ChannelData else { return }
        buf.frameLength = frames
        _ = data.copyBytes(to: UnsafeMutableBufferPointer(start: dst[0], count: Int(frames)))
        player.scheduleBuffer(buf, completionHandler: nil)
        if !player.isPlaying { player.play() }
    }

    private func stopCallAudio() {
        audioEngine?.inputNode.removeTap(onBus: 0)
        playerNode?.stop()
        audioEngine?.stop()
        playerNode = nil
        audioEngine = nil
    }
}
