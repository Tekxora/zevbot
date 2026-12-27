import 'package:material_ui/material_ui.dart';

import '../api.dart';
import '../glass.dart';
import '../theme.dart';
import 'common.dart';

Color get _bg => Z.bgMain;
Color get _dialog => Z.surface;

/// The first page when nobody is signed in: log in, or point the app at another server.
class EntryScreen extends StatefulWidget {
  const EntryScreen({super.key, required this.api, required this.onSignedIn, this.onChangeServer});
  final ZevApi api;
  final void Function({required bool setupRequired}) onSignedIn;
  final VoidCallback? onChangeServer;

  @override
  State<EntryScreen> createState() => _EntryScreenState();
}

class _EntryScreenState extends State<EntryScreen> {
  void _openLogin() {
    Navigator.of(context).push(PageRouteBuilder(
      opaque: false,
      barrierDismissible: false,
      transitionDuration: const Duration(milliseconds: 150),
      pageBuilder: (context, a, b) => _LoginDialog(api: widget.api, onSignedIn: widget.onSignedIn),
      transitionsBuilder: (context, a, b, child) => FadeTransition(opacity: CurvedAnimation(parent: a, curve: Z.ease), child: child),
    ));
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Scaffold(
      backgroundColor: _bg,
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 360),
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Center(child: ClipRRect(borderRadius: BorderRadius.circular(22), child: Image.asset('assets/brand/zev.png', width: 88, height: 88))),
                const SizedBox(height: 22),
                Text('ZevBot', textAlign: TextAlign.center, style: Z.t(28, weight: FontWeight.w600)),
                const SizedBox(height: 6),
                Text(Uri.tryParse(widget.api.server)?.host ?? '', textAlign: TextAlign.center, style: Z.t(15, color: Z.textDim)),
                const SizedBox(height: 26),
                ZButton('Log in', primary: true, expand: true, onTap: _openLogin),
                if (widget.onChangeServer != null) ...[
                  const SizedBox(height: 12),
                  ZButton('Change server', expand: true, onTap: widget.onChangeServer),
                ],
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

class _LoginDialog extends StatefulWidget {
  const _LoginDialog({required this.api, required this.onSignedIn});
  final ZevApi api;
  final void Function({required bool setupRequired}) onSignedIn;

  @override
  State<_LoginDialog> createState() => _LoginDialogState();
}

class _LoginDialogState extends State<_LoginDialog> {
  final _id = TextEditingController();
  final _password = TextEditingController();
  final _code = TextEditingController();
  bool _codeStep = false, _busy = false, _hidden = true;
  String _error = '';

  Future<void> _login() async {
    if (_id.text.isEmpty || _password.text.isEmpty) return;
    setState(() {
      _busy = true;
      _error = '';
    });
    try {
      final result = await widget.api.login(_id.text.trim(), _password.text);
      _password.clear();
      if (!mounted) return;
      if (result['setupRequired'] == true) {
        Navigator.of(context).pop();
        widget.onSignedIn(setupRequired: true);
      } else {
        setState(() => _codeStep = true);
      }
    } catch (e) {
      setState(() => _error = e is ApiException ? e.message : 'Login failed');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _verify() async {
    if (_code.text.trim().isEmpty) return;
    setState(() {
      _busy = true;
      _error = '';
    });
    try {
      await widget.api.verify(_code.text.replaceAll(RegExp(r'\s'), ''));
      if (!mounted) return;
      Navigator.of(context).pop();
      widget.onSignedIn(setupRequired: false);
    } catch (e) {
      _code.clear();
      setState(() => _error = e is ApiException ? e.message : 'Login failed');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _input(TextEditingController c, {bool obscure = false, TextInputType? keyboard, Iterable<String>? autofill, int? max, VoidCallback? submit, bool autofocus = false}) =>
      TextField(
        controller: c,
        obscureText: obscure && _hidden,
        keyboardType: keyboard,
        autofillHints: autofill,
        maxLength: max,
        autofocus: autofocus,
        onSubmitted: (_) => submit?.call(),
        cursorColor: Z.text,
        style: Z.t(16, color: Z.text),
        decoration: InputDecoration(
          counterText: '',
          suffixIcon: obscure ? EyeButton(hidden: _hidden, onTap: () => setState(() => _hidden = !_hidden)) : null,
          filled: true,
          fillColor: _bg,
          contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
          enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(14), borderSide: BorderSide(color: Z.lineStrong)),
          focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(14), borderSide: BorderSide(color: Z.accent)),
        ),
      );

  Widget _label(String t) => Text(t, style: Z.t(14, color: Z.textDim));

  Widget _submit(String label, VoidCallback onTap) => Padding(
        padding: const EdgeInsets.only(top: 12),
        child: Pressable(
          onTap: _busy ? null : onTap,
          child: AnimatedOpacity(
            opacity: _busy ? .5 : 1,
            duration: const Duration(milliseconds: 150),
            child: Container(
              padding: const EdgeInsets.all(13),
              alignment: Alignment.center,
              decoration: BoxDecoration(color: Z.text, borderRadius: BorderRadius.circular(24)),
              child: Text(label, style: Z.t(16, color: _bg)),
            ),
          ),
        ),
      );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final narrow = mq.size.width <= 420;
    return Scaffold(
      backgroundColor: const Color(0x99000000),
      body: Center(
        child: SingleChildScrollView(
          padding: EdgeInsets.only(bottom: mq.viewInsets.bottom),
          child: Container(
            width: (mq.size.width - 32).clamp(0, 420),
            padding: narrow ? const EdgeInsets.fromLTRB(24, 30, 24, 30) : const EdgeInsets.all(36),
            decoration: BoxDecoration(color: _dialog, borderRadius: BorderRadius.circular(28), border: Border.all(color: Z.line)),
            child: AutofillGroup(
              child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, mainAxisSize: MainAxisSize.min, children: [
                Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
                  ClipRRect(borderRadius: BorderRadius.circular(9), child: Image.asset('assets/brand/zev.png', width: 34, height: 34)),
                  const SizedBox(width: 12),
                  Expanded(child: Text('Log in', style: Z.t(25, weight: FontWeight.w500, color: Z.text))),
                  GestureDetector(
                    onTap: () => Navigator.of(context).pop(),
                    child: Text('×', style: Z.t(28, color: Z.textDim)),
                  ),
                ]),
                const SizedBox(height: 28),
                if (!_codeStep) ...[
                  _label('Email or username'),
                  const SizedBox(height: 12),
                  _input(_id, autofill: const [AutofillHints.username], max: 254, autofocus: true),
                  const SizedBox(height: 12),
                  _label('Password'),
                  const SizedBox(height: 12),
                  _input(_password, obscure: true, autofill: const [AutofillHints.password], max: 1024, submit: _login),
                  _submit('Log in', _login),
                ] else ...[
                  _label('Authenticator code'),
                  const SizedBox(height: 12),
                  _input(_code, keyboard: TextInputType.visiblePassword, autofill: const [AutofillHints.oneTimeCode], max: 40, submit: _verify, autofocus: true),
                  const SizedBox(height: 12),
                  Text('Enter your six-digit code or an unused recovery code.', style: Z.t(13, color: Z.textDim, height: 1.5)),
                  _submit('Verify', _verify),
                ],
                Padding(
                  padding: const EdgeInsets.only(top: 16),
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(minHeight: 20),
                    child: Text(_error, style: Z.t(13, color: Z.bad, height: 1.5)),
                  ),
                ),
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

/// App-only: which ZevBot server to talk to (asked once, or set at build time).
class ServerSetup extends StatefulWidget {
  const ServerSetup({super.key, required this.onSaved, this.initial});
  final ValueChanged<String> onSaved;
  final String? initial;

  @override
  State<ServerSetup> createState() => _ServerSetupState();
}

class _ServerSetupState extends State<ServerSetup> {
  late final _c = TextEditingController(text: widget.initial ?? '');
  String _error = '';

  void _save() {
    final url = normalizeServer(_c.text);
    if (url == null) {
      setState(() => _error = 'Enter your ZevBot address, like zev.example.com');
      return;
    }
    widget.onSaved(url);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Scaffold(
      backgroundColor: Z.bgSidebar,
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 420),
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Center(child: ClipRRect(borderRadius: BorderRadius.circular(22), child: Image.asset('assets/brand/zev.png', width: 88, height: 88))),
                const SizedBox(height: 22),
                Text('ZevBot', textAlign: TextAlign.center, style: Z.t(28, weight: FontWeight.w600)),
                const SizedBox(height: 6),
                Text('Your ZevBot address', textAlign: TextAlign.center, style: Z.t(15, color: Z.textDim)),
                const SizedBox(height: 26),
                TextField(
                  controller: _c,
                  keyboardType: TextInputType.url,
                  autocorrect: false,
                  onSubmitted: (_) => _save(),
                  style: Z.t(16),
                  cursorColor: Z.text,
                  decoration: InputDecoration(
                    hintText: 'zev.example.com',
                    hintStyle: Z.t(16, color: Z.textFaint),
                    filled: true,
                    fillColor: Z.card,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
                    enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(Z.rMd), borderSide: BorderSide(color: Z.lineStrong)),
                    focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(Z.rMd), borderSide: BorderSide(color: Color(0x2EFFFFFF))),
                  ),
                ),
                const SizedBox(height: 14),
                ZButton('Continue', primary: true, expand: true, onTap: _save),
                const SizedBox(height: 12),
                Text(_error, textAlign: TextAlign.center, style: Z.t(14, color: Z.bad)),
              ]),
            ),
          ),
        ),
      ),
    );
  }
}
