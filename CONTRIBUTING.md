# Contributing

Thank you for helping. Small, focused pull requests are the easiest to take.

1. For anything big, open an issue first.
2. Read [AGENTS.md](AGENTS.md): the rules of this code base, for people and AI agents alike.
3. Check your change:

```sh
cargo test                       # the server
cd app && flutter analyze && flutter test   # the Android and desktop apps
```

Some server tests need Linux with bubblewrap. GitHub runs all of them on your pull request.

Never commit keys, server addresses, email addresses or real chats, also not in tests and screenshots. Use names such as `example.test`.
