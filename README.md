<p align="center">
  <img src="docs/images/hero.png" alt="ZevBot: your own team of AI bots. Open source, self-hosted, any AI model." width="100%">
</p>

<p align="center">
  <b>ZevBot gives you a team of AI bots on your own server.</b><br>
  Each one has a name, a job, a memory and its own computer.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-478c4b?style=flat-square" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/server-Rust-478c4b?style=flat-square" alt="Server in Rust">
  <img src="https://img.shields.io/badge/app-web%20%2B%20Android-478c4b?style=flat-square" alt="Web and Android app">
</p>

You write to your bots like to colleagues. They plan the work, do it, show you the result, and ask before anything risky.

<p align="center">
  <img src="docs/images/card-team.png" alt="A team, each with one job: ZevBot passes work to Writer, Video, Social and Research" width="49%">
  <img src="docs/images/card-memory.png" alt="Memory that stays, in plain text you can read and change" width="49%">
  <img src="docs/images/card-routines.png" alt="Work while you sleep: routines you can switch on and off" width="49%">
  <img src="docs/images/card-articles.png" alt="Articles on your website: published, scheduled and drafts" width="49%">
  <img src="docs/images/card-ads.png" alt="Ads you can follow: bots propose changes and you approve them" width="49%">
  <img src="docs/images/card-control.png" alt="Nothing risky without you: actions wait for your answer" width="49%">
</p>

## What it does

- **Ready-made bots.** Add a Writer, Video Editor, Social Manager, Researcher or Inbox Assistant in one tap. Save your own bots as files and share them.
- **Any AI model.** Use a Claude, Codex or Google Antigravity account, or any OpenAI-compatible API key. Each bot can have a different one.
- **A real computer.** Bots have a screen, a browser and a terminal. Watch live, and take over when you want.
- **Your websites.** Connect as many as you like. Bots research, write, schedule and publish articles on them.
- **Social media.** Plan and publish to Instagram, Facebook, LinkedIn, TikTok and YouTube with your own accounts.
- **Video.** Scripts, voiceover, captions, screen recordings and finished videos, rendered on your server or on your own Google Colab GPU.
- **Ads.** See Meta and Google campaigns in one place, and plan new ones that start only when you say so.
- **Phone app.** An Android app with notifications and dictation. The web app also installs on an iPhone.

A new ZevBot is empty. Every website, account and key in it is one that you connect: [Using ZevBot](docs/using-zevbot.md) shows how.

## A look inside

<p align="center">
  <img src="docs/images/zevbot-chat.png" alt="The chat with ZevBot, the main bot" width="49%">
  <img src="docs/images/zevbot-new-bot.png" alt="Adding a ready-made bot" width="49%">
  <img src="docs/images/zevbot-articles.png" alt="Planned articles" width="49%">
  <img src="docs/images/zevbot-ads.png" alt="Ad results and a change request" width="49%">
  <img src="docs/images/zevbot-routines.png" alt="Routines with their switches" width="49%">
  <img src="docs/images/zevbot-websites.png" alt="Connecting a website in Settings" width="49%">
</p>

## Quick start

You need [Rust](https://rustup.rs) and one AI account or API key.

```sh
git clone https://github.com/Tekxora/zevbot.git && cd zevbot
cargo build --release
cp .env.example .env     # set AUTH_PASSWORD
set -a; . ./.env; set +a
./target/release/botd
```

Open `http://127.0.0.1:3000` and log in with any username and your password. Then:

1. **Settings → AI connections:** connect Claude, Codex, Google Antigravity or an API key.
2. **New bot:** pick a ready-made bot or describe your own.
3. **Settings → Websites** and **Apps:** connect what your bots should work with.
4. Say hi to **ZevBot**, your main bot, and give it a job.

Bots' computers need Linux. On a Mac you can try the app and the chat.

### On your own server

For a VPS with Ubuntu 24.04, from Contabo or anyone else. This installs everything, https included:

```sh
curl -fsSL https://raw.githubusercontent.com/Tekxora/zevbot/main/deploy/install-server.sh -o install-server.sh
sudo bash install-server.sh bots.example.com
```

[Install on a VPS](docs/install-vps.md) has the details.

## How it works

```mermaid
flowchart LR
  You["You<br>web or phone"] --> ZevBot["ZevBot<br>main bot"]
  ZevBot --> W["Writer"]
  ZevBot --> V["Video Editor"]
  ZevBot --> O["Your own bots"]
  W & V & O --> B{"Broker<br>checks, asks, logs"}
  B --> C["Computer<br>screen, browser, files"]
  B --> S["Your websites<br>and accounts"]
```

One Rust program, `botd`, runs everything and stores it on your server. The AI model proposes the next step. The broker checks it, asks you when needed, and does it. More in [Architecture](docs/architecture.md).

## Docs

| | |
| --- | --- |
| [Using ZevBot](docs/using-zevbot.md) | Connect websites, articles, social media and ads |
| [Install on a VPS](docs/install-vps.md) | One command, from an empty server to https |
| [Backend](docs/backend.md) | How the server works, and running it by hand |
| [Configuration](docs/configuration.md) | Every setting |
| [Login and security](docs/auth.md) | Owner account, authenticator, Gmail |
| [Computer](docs/computer.md) | Screens and browsers of the bots |
| [Bots, teams and skills](docs/team.md) | Ready-made bots, import and export |
| [Content API](docs/content-api.md) | Connect your own website |
| [Android app](app/README.md) | Build the phone app |
| [Decisions](docs/adr/) | Why things are the way they are |

## Status

Early. Expect changes. Run it on a server you can afford to reset, and keep backups of `DATA_DIR`.

## License

[MIT](LICENSE)

ZevBot is an open-source alternative to Grok Bot. It is not affiliated with xAI, X, Anthropic, OpenAI, Google or Meta. All product names belong to their owners.
