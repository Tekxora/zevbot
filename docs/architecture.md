# Architecture

ZevBot is a self-hosted home for AI teammates. It does not contain its own AI agent: it runs the coding agents and models you already use, and gives them a chat, memory, tools, a computer and rules.

## Parts

- **`botd`**, the server. One Rust binary with the web app inside. It owns bots, chats, memory, skills, routines, approvals, the Vault and all connections, and stores them in SQLite and files.
- **Adapters**, one small file per agent: Claude Code, Codex and Pi. Only an adapter knows its agent; everything else is shared.
- **Broker**. With `ZEV_ENFORCE_ACTIONS=on`, a model only proposes actions. The broker checks each one, asks you where needed, runs it and logs it. Keys stay on the server.
- **Computers**. Each bot works in its own sandbox with its own screen and browser ([Computer](computer.md)).
- **`botctl`**, the command line that bots use for routines, hand-offs and asking each other.
- **`zev-rootd`**, optional. Runs approved commands as root on the server. Keep it the same build as `botd`.
- **Claude relay**, optional per sandbox run. Lets a skill test use the owner's Claude account without putting the login in the sandbox.
- **Apps**. A thin web app in `web/`, plus native Android, macOS, and Windows apps in `app/`. The desktop apps talk to a local computer-control program in `desktop-agent/`.

## Rules

- Rust first. JavaScript only where the browser needs it.
- Code for one agent stays in its adapter.
- Nothing about one owner is in the code ([Configuration](configuration.md)).

Decisions and their reasons are in [adr/](adr/).
