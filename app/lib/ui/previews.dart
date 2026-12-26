import 'dart:math';

import 'package:material_ui/material_ui.dart';

import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'chat.dart';
import 'video.dart';

/// What the owner reads of a bot's message: file names instead of sandbox paths, checksums and
/// commands. The server prepares it (`shown`) together with the files the message names.
String wordsOf(Json m) {
  final shown = m['shown'];
  if (shown is Map && shown['report'] is Map) {
    final r = shown['report'] as Map;
    return ['${r['title'] ?? 'Report'}', '${r['intro'] ?? ''}'].where((x) => x.isNotEmpty).join('\n\n');
  }
  return '${(shown is Map ? shown['text'] : null) ?? m['text'] ?? ''}';
}

/// The files a bot's message names.
List<SentFile> filesNamedIn(Json m) {
  final shown = m['shown'];
  final list = shown is Map && shown['files'] is List ? shown['files'] as List : const [];
  return [for (final f in list) if (f is Map) SentFile('${f['url']}', '${f['name']}')];
}

ImageProvider posterImage(Store s, SentFile f) => NetworkImage(s.api.resolve('${f.url}?poster=true').toString(), headers: s.api.authHeaders);

/// A picture or a video in the slider.
GalleryItem galleryItem(Store s, SentFile f, {String? title, Json? message}) =>
    GalleryItem(f.video ? posterImage(s, f) : netImage(s, f), f.name, file: f, title: title, message: message);

/// The picture of a message that carries exactly one, for an album.
SentFile? pictureOf(Json? m) {
  if (m == null || m['role'] != 'bot' || m['question'] is Map || m['error'] == true) return null;
  final (words, files) = splitAttachments('${m['text'] ?? ''}');
  return files.length == 1 && files[0].image && words.length <= 200 ? files[0] : null;
}

/// Two pictures sent one after another belong to one album.
bool sameAlbum(Json? a, Json? b) =>
    pictureOf(a) != null && pictureOf(b) != null && (((b!['at'] as num?) ?? 0) - ((a!['at'] as num?) ?? 0)).abs() <= 10 * 60000;

class PlayBadge extends StatelessWidget {
  const PlayBadge({super.key, this.size = 36});
  final double size;
  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    alignment: Alignment.center,
    decoration: const BoxDecoration(color: Color(0x9E000000), shape: BoxShape.circle),
    child: ZIcon(ZIcons.play, size: size * .48, color: Colors.white, fill: true),
  );
}

/// Pictures a bot sent one after another: uncropped, side by side, each with its own title.
class AlbumStrip extends StatelessWidget {
  const AlbumStrip({super.key, required this.store, required this.group, required this.onOpen, required this.onHold});
  final Store store;
  final List<Json> group;
  final void Function(List<GalleryItem>, int) onOpen;
  final ValueChanged<Json> onHold;

  @override
  Widget build(BuildContext context) {
    final items = [
      for (final m in group) galleryItem(store, pictureOf(m)!, title: ownWords('${m['text']}'), message: m),
    ];
    final wide = min(300.0, MediaQuery.sizeOf(context).width * .7);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
          child: Text('${group.length} images', style: Z.t(12.5, color: Z.textFaint)),
        ),
        SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          padding: const EdgeInsets.symmetric(horizontal: 14),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final (i, item) in items.indexed)
                Padding(
                  padding: EdgeInsets.only(right: i == items.length - 1 ? 0 : 10),
                  child: Pressable(
                    scale: .98,
                    onTap: () => onOpen(items, i),
                    onLongPress: () => onHold(group[i]),
                    semantics: 'Open ${item.label}',
                    child: SizedBox(
                      width: wide,
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Stack(
                            clipBehavior: Clip.none,
                            children: [
                              Container(
                                width: wide,
                                height: wide * .62,
                                clipBehavior: Clip.antiAlias,
                                decoration: BoxDecoration(
                                  color: const Color(0x33000000),
                                  borderRadius: BorderRadius.circular(14),
                                  border: group[i]['pinned'] == true ? Border.all(color: Z.accent, width: 2) : null,
                                ),
                                child: Image(image: item.image, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox()),
                              ),
                              if ('${group[i]['reaction'] ?? ''}'.isNotEmpty)
                                Positioned(
                                  right: 8,
                                  bottom: -10,
                                  child: Container(
                                    padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                                    decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(999)),
                                    child: Text('${group[i]['reaction']}', style: Z.t(13)),
                                  ),
                                ),
                            ],
                          ),
                          const SizedBox(height: 8),
                          Text(item.label, maxLines: 3, overflow: TextOverflow.ellipsis, style: Z.t(14.5, height: 1.4)),
                        ],
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ),
      ],
    );
  }
}

/// The files a message names, by kind: pictures and videos as a strip that opens the slider,
/// sound with its player, and documents as cards.
class FilePreviews extends StatefulWidget {
  const FilePreviews({super.key, required this.store, required this.message, required this.onOpen});
  final Store store;
  final Json message;
  final void Function(List<GalleryItem>, int) onOpen;
  @override
  State<FilePreviews> createState() => _FilePreviewsState();
}

class _FilePreviewsState extends State<FilePreviews> {
  bool _all = false;

  static String _count(int n, String one) => n == 0 ? '' : '$n $one${n > 1 ? 's' : ''}';

  Widget _section(String label, Widget body) => Padding(
    padding: const EdgeInsets.only(top: 14),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [Text(label, style: Z.t(12.5, color: Z.textFaint)), const SizedBox(height: 8), body],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final s = widget.store;
    final files = filesNamedIn(widget.message);
    if (files.isEmpty) return const SizedBox();
    final videos = files.where((f) => f.video).toList(), images = files.where((f) => f.image).toList();
    final audio = files.where((f) => f.audio).toList();
    final docs = files.where((f) => !f.video && !f.image && !f.audio).toList();
    final media = [...videos, ...images];
    final items = [for (final f in media) galleryItem(s, f, message: widget.message)];
    final shownDocs = _all ? docs : docs.take(4).toList();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (media.isNotEmpty)
          _section(
            [_count(videos.length, 'video'), _count(images.length, 'image')].where((x) => x.isNotEmpty).join(', '),
            SizedBox(
              height: 122,
              child: ListView.separated(
                scrollDirection: Axis.horizontal,
                shrinkWrap: true,
                itemCount: media.length,
                separatorBuilder: (_, _) => const SizedBox(width: 10),
                itemBuilder: (_, i) => Pressable(
                  scale: .97,
                  onTap: () => widget.onOpen(items, i),
                  semantics: 'Open ${media[i].name}',
                  child: SizedBox(
                    width: 148,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        ClipRRect(
                          borderRadius: BorderRadius.circular(12),
                          child: Container(
                            width: 148,
                            height: 96,
                            color: const Color(0x33000000),
                            child: Stack(
                              fit: StackFit.expand,
                              children: [
                                Image(image: items[i].image, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox()),
                                if (media[i].video) const Center(child: PlayBadge()),
                              ],
                            ),
                          ),
                        ),
                        const SizedBox(height: 5),
                        Text(media[i].name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(12, color: Z.textDim)),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        if (audio.isNotEmpty)
          _section(
            _count(audio.length, 'audio file'),
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                for (final f in audio)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: FileCard(file: f, onTap: () => openFile(context, s, f)),
                  ),
              ],
            ),
          ),
        if (docs.isNotEmpty)
          _section(
            _count(docs.length, 'document'),
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                for (final f in shownDocs)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: FileCard(file: f, onTap: () => openFile(context, s, f)),
                  ),
                if (docs.length > shownDocs.length)
                  Pressable(
                    onTap: () => setState(() => _all = true),
                    semantics: 'Show all documents',
                    child: Padding(
                      padding: const EdgeInsets.symmetric(vertical: 10),
                      child: Text('${docs.length - shownDocs.length} more', style: Z.t(13.5, color: Z.textDim)),
                    ),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}

/// A document: a coloured type badge, its name and its kind.
class FileCard extends StatelessWidget {
  const FileCard({super.key, required this.file, required this.onTap});
  final SentFile file;
  final VoidCallback onTap;

  static const _kinds = {
    'pdf': ('PDF', Color(0xFFE8590C)),
    'md': ('Markdown', Color(0xFF2F6FED)),
    'txt': ('Text', null),
    'csv': ('CSV', Color(0xFF1F8F43)),
    'xlsx': ('Spreadsheet', Color(0xFF1F8F43)),
    'xls': ('Spreadsheet', Color(0xFF1F8F43)),
    'docx': ('Document', Color(0xFF2F6FED)),
    'doc': ('Document', Color(0xFF2F6FED)),
    'pptx': ('Slides', Color(0xFFE8590C)),
    'html': ('Web page', Color(0xFF2F6FED)),
    'json': ('JSON', null),
    'srt': ('Subtitles', null),
    'vtt': ('Subtitles', null),
    'zip': ('Archive', null),
    'mp3': ('Audio', Color(0xFF2F6FED)),
    'wav': ('Audio', Color(0xFF2F6FED)),
    'm4a': ('Audio', Color(0xFF2F6FED)),
  };

  @override
  Widget build(BuildContext context) {
    final dot = file.name.lastIndexOf('.');
    final ext = dot < 0 ? '' : file.name.substring(dot + 1).toLowerCase();
    final (kind, color) = _kinds[ext] ?? ('File', null);
    return Pressable(
      scale: .97,
      onTap: onTap,
      semantics: 'Open ${file.name}',
      child: Container(
        constraints: const BoxConstraints(maxWidth: 340),
        padding: const EdgeInsets.fromLTRB(10, 9, 16, 9),
        decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(16), border: Border.all(color: Z.line, width: .5)),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 38,
              height: 44,
              alignment: Alignment.center,
              decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(8)),
              child: Text((ext.isEmpty ? 'file' : ext.substring(0, min(4, ext.length))).toUpperCase(), style: Z.t(10, weight: FontWeight.w700, color: color ?? Z.textDim)),
            ),
            const SizedBox(width: 12),
            Flexible(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(file.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, weight: FontWeight.w600)),
                  Text(kind, style: Z.t(12.5, color: Z.textFaint)),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// A video in the slider: its still picture until it is played.
class GalleryVideo extends StatelessWidget {
  const GalleryVideo({super.key, required this.store, required this.file, required this.onDownload});
  final Store store;
  final SentFile file;
  final VoidCallback onDownload;
  @override
  Widget build(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8),
      child: ChatVideo(
        url: store.api.resolve('${file.url}?inline=true'),
        headers: store.api.authHeaders,
        poster: posterImage(store, file),
        name: file.name,
        bare: true,
        onDownload: onDownload,
      ),
    ),
  );
}
