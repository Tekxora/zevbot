import 'package:material_ui/material_ui.dart';
import 'package:video_player/video_player.dart';

import '../glass.dart';
import '../theme.dart';

/// A video a bot sent, playing right in the chat (the web's `<video controls>`).
/// Tap to play or pause, drag the bar to seek, and the corner button opens it full screen.
class ChatVideo extends StatefulWidget {
  const ChatVideo({super.key, required this.url, required this.headers, required this.name, required this.onDownload, this.poster, this.user = false, this.bare = false});

  /// The still picture shown until the video is played; nothing else is loaded before that.
  final ImageProvider? poster;

  /// Only the video, as large as the space allows (the slider).
  final bool bare;
  final Uri url;
  final Map<String, String> headers;
  final String name;
  final VoidCallback onDownload;
  final bool user;

  @override
  State<ChatVideo> createState() => _ChatVideoState();
}

class _ChatVideoState extends State<ChatVideo> {
  late final VideoPlayerController _c = VideoPlayerController.networkUrl(widget.url, httpHeaders: widget.headers);
  bool _failed = false, _asked = false;
  double? _posterRatio;
  ImageStream? _posterStream;
  late final _posterSize = ImageStreamListener((image, _) {
    if (mounted && image.image.height > 0) setState(() => _posterRatio = image.image.width / image.image.height);
  }, onError: (_, _) {});

  @override
  void initState() {
    super.initState();
    if (widget.poster == null) _load();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_posterStream != null || widget.poster == null) return;
    _posterStream = widget.poster!.resolve(createLocalImageConfiguration(context))..addListener(_posterSize);
  }

  Future<void> _load({bool play = false}) async {
    if (_asked) return;
    setState(() => _asked = true);
    _c.addListener(_changed);
    try {
      await _c.initialize();
      if (!mounted) return;
      setState(() {});
      if (play) await _c.play();
    } catch (_) {
      if (mounted) setState(() => _failed = true);
    }
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _posterStream?.removeListener(_posterSize);
    if (_asked) _c.removeListener(_changed);
    _c.dispose();
    super.dispose();
  }

  void _toggle() {
    if (!_asked) {
      _load(play: true);
      return;
    }
    if (!_c.value.isInitialized) return;
    if (_c.value.isPlaying) {
      _c.pause();
    } else {
      if (_c.value.position >= _c.value.duration) _c.seekTo(Duration.zero);
      _c.play();
    }
  }

  void _fullScreen() {
    if (!_c.value.isInitialized) return;
    Navigator.of(context).push(
      PageRouteBuilder(
        opaque: true,
        transitionDuration: const Duration(milliseconds: 150),
        pageBuilder: (context, a, _) => FadeTransition(
          opacity: CurvedAnimation(parent: a, curve: Z.ease),
          child: _FullScreenVideo(controller: _c, onDownload: widget.onDownload),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final v = _c.value;
    final ratio = v.isInitialized && v.aspectRatio > 0 ? v.aspectRatio : _posterRatio ?? 16 / 9;
    final color = widget.user ? Colors.white : Z.text;
    return LayoutBuilder(
      builder: (context, box) {
        // As wide as the bubble allows (up to 460, like the web), never taller than 70% of the screen.
        final maxW = box.maxWidth.isFinite ? (widget.bare ? box.maxWidth : box.maxWidth.clamp(0.0, 460.0)) : 320.0;
        final maxH = MediaQuery.sizeOf(context).height * .7;
        var w = maxW, h = maxW / ratio;
        if (h > maxH) {
          h = maxH;
          w = h * ratio;
        }
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            ClipRRect(
              borderRadius: BorderRadius.circular(14),
              child: Container(
                width: w,
                height: h,
                color: Colors.black,
                child: _failed
                    ? Center(
                        child: Text("This video couldn't load.", style: Z.t(14, color: Z.textDim)),
                      )
                    : Stack(
                        fit: StackFit.expand,
                        children: [
                          if (!v.isInitialized && widget.poster != null) Image(image: widget.poster!, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox()),
                          if (v.isInitialized)
                            Center(
                              child: AspectRatio(aspectRatio: ratio, child: VideoPlayer(_c)),
                            ),
                          GestureDetector(behavior: HitTestBehavior.opaque, onTap: _toggle, onDoubleTap: _fullScreen),
                          if (_asked && !v.isInitialized)
                            const Center(
                              child: SizedBox(width: 26, height: 26, child: CircularProgressIndicator(strokeWidth: 2.4, color: Colors.white70)),
                            ),
                          if (v.isInitialized || !_asked)
                            IgnorePointer(
                              child: AnimatedOpacity(
                                opacity: v.isPlaying ? 0 : 1,
                                duration: const Duration(milliseconds: 150),
                                child: Center(
                                  child: Container(
                                    width: 56,
                                    height: 56,
                                    decoration: const BoxDecoration(color: Color(0x99000000), shape: BoxShape.circle),
                                    alignment: Alignment.center,
                                    child: const ZIcon(ZIcons.play, size: 26, color: Colors.white, fill: true),
                                  ),
                                ),
                              ),
                            ),
                          if (v.isInitialized)
                            Positioned(
                              left: 0,
                              right: 0,
                              bottom: 0,
                              child: _Controls(controller: _c, onPlay: _toggle, onExpand: _fullScreen),
                            ),
                        ],
                      ),
              ),
            ),
            if (!widget.bare) const SizedBox(height: 6),
            if (!widget.bare) Pressable(
              scale: .97,
              onTap: widget.onDownload,
              semantics: 'Download ${widget.name}',
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                decoration: BoxDecoration(color: const Color(0x22000000), borderRadius: BorderRadius.circular(8)),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ZIcon(ZIcons.download, size: 14, color: color, stroke: 2),
                    const SizedBox(width: 5),
                    Flexible(
                      child: Text(
                        widget.name,
                        overflow: TextOverflow.ellipsis,
                        style: Z.t(13, color: color),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}

String _clock(Duration d) {
  final s = d.inSeconds;
  final m = s ~/ 60, r = s % 60;
  return '$m:${r.toString().padLeft(2, '0')}';
}

/// Play/pause, time, a seek bar and the full-screen button over a dark fade.
class _Controls extends StatelessWidget {
  const _Controls({required this.controller, required this.onPlay, this.onExpand});
  final VideoPlayerController controller;
  final VoidCallback onPlay;
  final VoidCallback? onExpand;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final v = controller.value;
    return Container(
      padding: const EdgeInsets.fromLTRB(4, 18, 4, 4),
      decoration: const BoxDecoration(
        gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x00000000), Color(0xAA000000)]),
      ),
      child: Row(
        children: [
          Pressable(
            onTap: onPlay,
            semantics: v.isPlaying ? 'Pause' : 'Play',
            child: Padding(
              padding: const EdgeInsets.all(8),
              child: ZIcon(v.isPlaying ? ZIcons.pause : ZIcons.play, size: 20, color: Colors.white, stroke: 2.2, fill: !v.isPlaying),
            ),
          ),
          Text('${_clock(v.position)} / ${_clock(v.duration)}', style: Z.t(12, color: Colors.white)),
          const SizedBox(width: 10),
          Expanded(
            child: SizedBox(
              height: 24,
              child: Center(
                child: VideoProgressIndicator(
                  controller,
                  allowScrubbing: true,
                  padding: const EdgeInsets.symmetric(vertical: 9),
                  colors: const VideoProgressColors(playedColor: Colors.white, bufferedColor: Color(0x66FFFFFF), backgroundColor: Color(0x33FFFFFF)),
                ),
              ),
            ),
          ),
          if (onExpand != null)
            Pressable(
              onTap: onExpand,
              semantics: 'Full screen',
              child: const Padding(
                padding: EdgeInsets.all(8),
                child: ZIcon(ZIcons.expand, size: 18, color: Colors.white, stroke: 2),
              ),
            )
          else
            const SizedBox(width: 8),
        ],
      ),
    );
  }
}

/// The same player, full screen on black. It shares the chat's controller, so it keeps playing where it was.
class _FullScreenVideo extends StatefulWidget {
  const _FullScreenVideo({required this.controller, required this.onDownload, this.title});
  final VideoPlayerController controller;
  final VoidCallback onDownload;

  /// A sound file has no picture; its name stands there instead.
  final String? title;

  @override
  State<_FullScreenVideo> createState() => _FullScreenVideoState();
}

class _FullScreenVideoState extends State<_FullScreenVideo> {
  VideoPlayerController get _c => widget.controller;

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void initState() {
    super.initState();
    _c.addListener(_changed);
  }

  @override
  void dispose() {
    _c.removeListener(_changed);
    super.dispose();
  }

  void _toggle() => _c.value.isPlaying ? _c.pause() : _c.play();

  @override
  Widget build(BuildContext context) => Material(
    color: Colors.black,
    child: SafeArea(
      child: Stack(
        fit: StackFit.expand,
        children: [
          Center(
            child: widget.title != null
                ? Padding(padding: const EdgeInsets.all(32), child: Text(widget.title!, textAlign: TextAlign.center, style: Z.t(20, weight: FontWeight.w600, color: Colors.white)))
                : InteractiveViewer(
                    maxScale: 4,
                    child: AspectRatio(aspectRatio: _c.value.aspectRatio > 0 ? _c.value.aspectRatio : 16 / 9, child: VideoPlayer(_c)),
                  ),
          ),
          GestureDetector(behavior: HitTestBehavior.translucent, onTap: _toggle),
          Positioned(
            top: 8,
            right: 8,
            child: Row(children: [
              _RoundButton(ZIcons.download, 'Download', widget.onDownload),
              const SizedBox(width: 10),
              _RoundButton(ZIcons.close, 'Close', () => Navigator.pop(context)),
            ]),
          ),
          Positioned(
            left: 0,
            right: 0,
            bottom: 0,
            child: _Controls(controller: _c, onPlay: _toggle),
          ),
        ],
      ),
    ),
  );
}

class _RoundButton extends StatelessWidget {
  const _RoundButton(this.icon, this.label, this.onTap);
  final String icon, label;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => Pressable(
    onTap: onTap,
    semantics: label,
    child: Container(
      width: 44,
      height: 44,
      decoration: const BoxDecoration(color: Color(0x66000000), shape: BoxShape.circle),
      alignment: Alignment.center,
      child: ZIcon(icon, size: 20, color: Colors.white, stroke: 2),
    ),
  );
}

/// One video or sound file on its own page, as opened from the Library.
class VideoPage extends StatefulWidget {
  const VideoPage({super.key, required this.url, required this.headers, required this.name, required this.onDownload, this.audio = false});
  final Uri url;
  final Map<String, String> headers;
  final String name;
  final VoidCallback onDownload;
  final bool audio;

  @override
  State<VideoPage> createState() => _VideoPageState();
}

class _VideoPageState extends State<VideoPage> {
  late final VideoPlayerController _c;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    _c = VideoPlayerController.networkUrl(widget.url, httpHeaders: widget.headers);
    _c.initialize().then((_) {
      if (!mounted) return;
      setState(() {});
      _c.play();
    }, onError: (_) => mounted ? setState(() => _failed = true) : null);
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => _FullScreenVideo(
    controller: _c,
    onDownload: widget.onDownload,
    title: _failed ? "This file couldn't be played. Download it to open it in another app." : widget.audio ? widget.name : null,
  );
}

/// A sound file in the chat: play, seek and download in one small bar.
class ChatAudio extends StatefulWidget {
  const ChatAudio({super.key, required this.url, required this.headers, required this.name, required this.onDownload});
  final Uri url;
  final Map<String, String> headers;
  final String name;
  final VoidCallback onDownload;

  @override
  State<ChatAudio> createState() => _ChatAudioState();
}

class _ChatAudioState extends State<ChatAudio> {
  late final VideoPlayerController _c;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    _c = VideoPlayerController.networkUrl(widget.url, httpHeaders: widget.headers);
    _c.addListener(_changed);
    _c.initialize().then((_) {}, onError: (_) => mounted ? setState(() => _failed = true) : null);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _c.removeListener(_changed);
    _c.dispose();
    super.dispose();
  }

  void _toggle() {
    final v = _c.value;
    if (!v.isInitialized) return;
    if (v.isPlaying) {
      _c.pause();
    } else {
      if (v.position >= v.duration) _c.seekTo(Duration.zero);
      _c.play();
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final v = _c.value;
    return Container(
      constraints: const BoxConstraints(maxWidth: 340),
      padding: const EdgeInsets.fromLTRB(8, 8, 4, 8),
      decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(18), border: Border.all(color: Z.line, width: .5)),
      child: Row(
        children: [
          Pressable(
            onTap: _toggle,
            semantics: v.isPlaying ? 'Pause' : 'Play',
            child: Container(
              width: 40,
              height: 40,
              alignment: Alignment.center,
              decoration: BoxDecoration(color: Z.accentSoft, shape: BoxShape.circle),
              child: ZIcon(v.isPlaying ? ZIcons.pause : ZIcons.play, size: 18, color: Z.accent, stroke: 2.2, fill: !v.isPlaying),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(widget.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, weight: FontWeight.w500)),
                if (_failed)
                  Text("Couldn't be played", style: Z.t(12.5, color: Z.textDim))
                else ...[
                  if (v.isInitialized)
                    VideoProgressIndicator(
                      _c,
                      allowScrubbing: true,
                      padding: const EdgeInsets.symmetric(vertical: 7),
                      colors: VideoProgressColors(playedColor: Z.accent, bufferedColor: Z.line, backgroundColor: Z.line),
                    ),
                  Text(v.isInitialized ? '${_clock(v.position)} / ${_clock(v.duration)}' : 'Loading…', style: Z.t(12, color: Z.textDim)),
                ],
              ],
            ),
          ),
          Pressable(
            onTap: widget.onDownload,
            semantics: 'Download ${widget.name}',
            child: SizedBox(width: 44, height: 44, child: Center(child: ZIcon(ZIcons.download, size: 18, color: Z.textDim, stroke: 2))),
          ),
        ],
      ),
    );
  }
}
