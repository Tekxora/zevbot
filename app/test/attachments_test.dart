import 'package:flutter_test/flutter_test.dart';
import 'package:zev/ui/chat.dart';

void main() {
  test('a shared video is played in the chat, not offered as a plain download', () {
    final (body, files) = splitAttachments(
      'Store tutorial\nAttached workspace files:\n'
      '".zev-files/bot1/received/${'a' * 32}/tour-1080p.MP4"\n'
      '".zev-files/bot1/received/${'b' * 32}/cover.jpg"\n'
      '".zev-files/bot1/received/${'c' * 32}/notes.pdf"',
    );
    expect(body, 'Store tutorial');
    expect(files.map((f) => (f.name, f.video, f.image)), [('tour-1080p.MP4', true, false), ('cover.jpg', false, true), ('notes.pdf', false, false)]);
    expect(files.first.url, '/api/bots/bot1/files/received/${'a' * 32}');
  });
}
