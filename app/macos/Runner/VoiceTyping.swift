import AVFoundation
import FlutterMacOS

/// The microphone for voice typing in the message box (`com.zevbot.app/voice_typing`), with the
/// same calls as on Android: a live 16 kHz stream for the server, which is also kept as a .wav,
/// and a plain recording when the live connection is not there.
final class VoiceTyping {
    private let channel: FlutterMethodChannel
    private var engine: AVAudioEngine?
    private var recorder: AVAudioRecorder?
    /// Only [queue] touches the file.
    private let queue = DispatchQueue(label: "zev.voice-typing")
    private var file: FileHandle?
    private var path: URL?
    private var bytes = 0

    init(messenger: FlutterBinaryMessenger) {
        channel = FlutterMethodChannel(name: "com.zevbot.app/voice_typing", binaryMessenger: messenger)
        channel.setMethodCallHandler { [weak self] call, result in
            guard let self = self else { return result(nil) }
            switch call.method {
            case "startPcmStream": self.withMicrophone(result) { try self.startStream() }
            case "stopPcmStream": result(self.stopStream(keep: true))
            case "cancelPcmStream":
                _ = self.stopStream(keep: false)
                result(true)
            case "startRecording": self.withMicrophone(result) { try self.startRecording() }
            case "getAmplitude":
                self.recorder?.updateMeters()
                result(self.recorder.map { min(1, pow(10, Double($0.peakPower(forChannel: 0)) / 20)) } ?? 0.0)
            case "stopRecording": result(self.stopRecording(keep: true))
            case "cancelRecording":
                _ = self.stopRecording(keep: false)
                result(true)
            default: result(FlutterMethodNotImplemented)
            }
        }
    }

    private func withMicrophone(_ result: @escaping FlutterResult, _ start: @escaping () throws -> String) {
        AVCaptureDevice.requestAccess(for: .audio) { allowed in
            DispatchQueue.main.async {
                guard allowed else {
                    return result(FlutterError(code: "PERMISSION_DENIED", message: "Allow the microphone for ZevBot in System Settings, Privacy & Security.", details: nil))
                }
                do {
                    result(try start())
                } catch {
                    result(FlutterError(code: "RECORD_START_FAILED", message: error.localizedDescription, details: nil))
                }
            }
        }
    }

    private func newFile(_ ext: String) -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("zev_vt_\(UUID().uuidString).\(ext)")
    }

    // MARK: Live stream

    private func startStream() throws -> String {
        _ = stopStream(keep: false)
        _ = stopRecording(keep: false)
        let engine = AVAudioEngine()
        let url = newFile("wav")
        FileManager.default.createFile(atPath: url.path, contents: Data(count: 44))
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        queue.sync {
            file = handle
            path = url
            bytes = 0
        }
        do {
            try MicTap.install(on: engine) { [weak self] pcm, level in
                guard let self = self else { return }
                self.queue.async {
                    guard self.file === handle else { return }
                    try? handle.write(contentsOf: pcm)
                    self.bytes += pcm.count
                }
                DispatchQueue.main.async {
                    guard self.engine === engine else { return }
                    self.channel.invokeMethod("onPcm", arguments: FlutterStandardTypedData(bytes: pcm))
                    self.channel.invokeMethod("onRms", arguments: level)
                }
            }
            engine.prepare()
            try engine.start()
        } catch {
            engine.inputNode.removeTap(onBus: 0)
            _ = stopStream(keep: false)
            throw error
        }
        self.engine = engine
        return url.path
    }

    private func stopStream(keep: Bool) -> String? {
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        return queue.sync {
            guard let handle = file, let url = path else { return nil }
            file = nil
            path = nil
            if keep && bytes > 0 {
                try? handle.seek(toOffset: 0)
                try? handle.write(contentsOf: VoiceTyping.wavHeader(bytes))
                try? handle.close()
                return url.path
            }
            try? handle.close()
            try? FileManager.default.removeItem(at: url)
            return nil
        }
    }

    static func wavHeader(_ size: Int) -> Data {
        var d = Data()
        func u32(_ v: Int) { withUnsafeBytes(of: UInt32(v).littleEndian) { d.append(contentsOf: $0) } }
        func u16(_ v: Int) { withUnsafeBytes(of: UInt16(v).littleEndian) { d.append(contentsOf: $0) } }
        d.append(contentsOf: Array("RIFF".utf8)); u32(36 + size)
        d.append(contentsOf: Array("WAVEfmt ".utf8)); u32(16); u16(1); u16(1)
        u32(16000); u32(32000); u16(2); u16(16)
        d.append(contentsOf: Array("data".utf8)); u32(size)
        return d
    }

    // MARK: Recording

    private func startRecording() throws -> String {
        _ = stopStream(keep: false)
        _ = stopRecording(keep: false)
        let url = newFile("m4a")
        let r = try AVAudioRecorder(url: url, settings: [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 44100, AVNumberOfChannelsKey: 1, AVEncoderBitRateKey: 64000,
        ])
        r.isMeteringEnabled = true
        guard r.record() else {
            throw NSError(domain: "ZevBot", code: 1, userInfo: [NSLocalizedDescriptionKey: "The microphone did not start."])
        }
        recorder = r
        return url.path
    }

    private func stopRecording(keep: Bool) -> String? {
        guard let r = recorder else { return nil }
        recorder = nil
        r.stop()
        if keep { return r.url.path }
        r.deleteRecording()
        return nil
    }
}

/// The microphone as 16 kHz mono 16-bit sound, whatever the hardware gives.
enum MicTap {
    static func install(on engine: AVAudioEngine, _ send: @escaping (Data, Double) -> Void) throws {
        let input = engine.inputNode
        let hardware = input.outputFormat(forBus: 0)
        guard hardware.sampleRate > 0, hardware.channelCount > 0,
              let out = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
              let converter = AVAudioConverter(from: hardware, to: out) else {
            throw NSError(domain: "ZevBot", code: 2, userInfo: [NSLocalizedDescriptionKey: "No microphone was found."])
        }
        input.installTap(onBus: 0, bufferSize: AVAudioFrameCount(hardware.sampleRate / 10), format: hardware) { buffer, _ in
            let room = AVAudioFrameCount(Double(buffer.frameLength) * 16000 / hardware.sampleRate) + 64
            guard let chunk = AVAudioPCMBuffer(pcmFormat: out, frameCapacity: room) else { return }
            // Each buffer goes in once; giving it again whenever the converter asks repeats sound.
            var given = false
            var failed: NSError?
            converter.convert(to: chunk, error: &failed) { _, status in
                status.pointee = given ? .noDataNow : .haveData
                defer { given = true }
                return given ? nil : buffer
            }
            guard failed == nil, chunk.frameLength > 0, let samples = chunk.int16ChannelData?[0] else { return }
            let n = Int(chunk.frameLength)
            var peak = 0
            for i in 0..<n { peak = max(peak, abs(Int(samples[i]))) }
            send(Data(bytes: samples, count: n * 2), min(1, Double(peak) / 32767))
        }
    }
}
