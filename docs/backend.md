# Backend

The server is one program, `botd`. It serves the web app, keeps everything in one SQLite database, and starts the AI program behind each bot.

## Start it

```sh
cargo build --release
cp .env.example .env
set -a; . ./.env; set +a
./target/release/botd
```

Fill in `.env` before the third line; [Configuration](configuration.md) explains the settings. The build also makes `botctl`, the bots' command line, and `zev-rootd`, the optional root executor. Leave `botctl` in the same folder as `botd`. When server administration is on, install the new `zev-rootd` and restart that service in the same update as `botd`.

`GET /healthz` answers `{"ok":true}` when the server is up. It needs no login.

## From a message to an answer

1. Your message is saved and joins that bot's line. One bot does one thing at a time; different bots work side by side.
2. `botd` starts the bot's AI program (its *harness*) with the bot's role, its memory and your message.
3. What the program reports is saved and sent to every open page as it comes: words, steps, tool use.
4. The finished answer stays in the chat. An answer that ends in a `question` block shows as a card with buttons.

A message still in line after a restart is taken up again. Work that was cut off is reported and not repeated, because doing it twice could send an email twice.

## Where a bot's knowledge is

Plain text files in `DATA_DIR`, read again at each run and written by the bots themselves:

| File | What it holds |
| --- | --- |
| `USER.md` | You, for all bots |
| `bots/<id>/MEMORY.md` | What one bot learned |
| `bots/<id>/ROLE.md` | What one bot is for |

## Harnesses

| Name | Program | Sign in as botd's user with |
| --- | --- | --- |
| `claude` | Claude Code | `claude login`, or `ANTHROPIC_API_KEY` |
| `codex` | Codex | `codex login`, or `OPENAI_API_KEY` |
| `pi` | Pi, for API keys of other providers | the provider's key, or **Settings → AI connections** |

Each has one file in `server/src/adapters/`. That file says how to start the program and how to read what it prints; nothing else in the server knows which one runs. For another program, write such a file and list it in `adapters/mod.rs`.

With `ZEV_ENFORCE_ACTIONS=on` a bot can only propose an action. The broker checks it, asks you where needed, and carries it out. When this is off, the program acts by itself without asking, with everything its Linux user may do. Leave it on unless the server holds nothing else.

### Google Antigravity

Connected under **Settings → AI connections**, with checked actions on. Install Google's program where every user finds it; bots run it in a sandbox that does not see home folders:

```sh
curl -fsSL https://antigravity.google/cli/install.sh | sudo bash -s -- --dir /usr/local/bin
```

ZevBot then runs `agy` with a private home folder in `DATA_DIR/ai/antigravity`. `agy` keeps its sign-in in the system's keyring where there is one. If it asks to sign in again and again on a server without a desktop, that is why: see Google's [troubleshooting](https://antigravity.google/docs/cli/troubleshooting/).

## botctl

Bots without native tools reach ZevBot from their shell:

| Command | What it does |
| --- | --- |
| `botctl bots` | Lists the teammates |
| `botctl routine add "<name>" "<cron>" "<task>"` | Work on a schedule; also `list`, `pause`, `resume`, `rm` |
| `botctl ask "<bot>" "<message>"` | Asks a teammate and waits. A late answer arrives as a message |
| `botctl handoff "<what you need>"` | Asks you to take over the bot's screen |

## On a server

**[Install on a VPS](install-vps.md)** does all of this with one command. By hand:

- Give `botd` a Linux user of its own, never root. Claude Code does not work without prompts as root.
- Let systemd start it, with `Restart=always`. It finishes tidily when systemd stops it.
- Let a web server such as Caddy take care of https and pass requests on. Leave `HOST=127.0.0.1` then.
- That web server must pass `/api/events` through at once, without buffering. The live chat depends on it.
- Turn on the [owner login](auth.md) before the address is public.
- Set `TZ` to your time zone. Routines follow it.
- Back up `DATA_DIR`: it is your ZevBot. `WORKSPACE_DIR` holds the bots' working files.
- Keep addresses and secrets in the server's `.env`, never in the repository.

### Updates with one click

**Update now** in the profile menu works when:

- ZevBot was built from a Git copy (`git clone`) without changes of your own, and that copy is where `botd` runs or is named in `ZEV_SOURCE_DIR`;
- botd's user may write to that folder and to the folder with the programs, and has Git and Rust.

A new version is a GitHub release with a tag such as `v0.2.0`, equal to `version` in `server/Cargo.toml`. It is built in `DATA_DIR/update`, and must start before anything is replaced. The database is copied to `DATA_DIR/backups` first, and the old programs stay as `botd.previous` and so on. To go back, put those in place again. `zev-rootd` belongs to root: update it by hand in the same window as `botd`, then restart the root executor before `botd`. An old `zev-rootd` can refuse a read that the new `botd` allows. Where one click is not possible, the same window says why and shows the commands.

To update server administration by hand, from the source folder, as root:

```sh
cargo build --release
install -o root -g root -m 0755 target/release/zev-rootd /usr/local/sbin/zev-rootd
systemctl restart zev-rootd
systemctl restart zevbot
```

If your unit runs another path, such as a second root executor, replace that binary and restart that unit. Then restart `botd`.

For screens and browsers, go on with [Computer](computer.md).

## API

The web and phone apps use the same JSON API, under `/api`. The routes are listed in `server/src/main.rs`. The main ones:

| Path | What it is |
| --- | --- |
| `/state` | You, your bots, and what this server can do |
| `/events` | Everything that changes, as server-sent events |
| `/bots`, `/bots/{id}` | Make, change and delete bots |
| `/bots/{id}/messages` | Read the chat and write to it |
| `/bots/{id}/routines`, `/routines/{id}` | Work on a schedule |
| `/bots/{id}/screen` | The address of the live screen |
| `/bot-templates`, `/bots/import`, `/bots/{id}/export` | [Ready-made bots and bot files](team.md) |
| `/content-sites`, `/article-planner/posts` | [Connected websites](content-api.md) and their articles |
| `/planner/...`, `/ads/...`, `/content/...` | Social posts, ads and videos |
