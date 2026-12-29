<p align="center">
  <img src="docs/images/hero.png" alt="ZevBot open-source self-hosted AI agents: your own team of bots on your own server, any AI model" width="100%">
</p>

# ZevBot: open-source, self-hosted AI agents

**ZevBot is an open-source, self-hosted AI agent platform and a Grok Bot alternative.** It gives you a team of personal AI agents on your own server. Each bot has a name, a job, a memory, and its own computer.

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-478c4b?style=flat-square" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/server-Rust-478c4b?style=flat-square" alt="Server written in Rust">
  <img src="https://img.shields.io/badge/apps-web%20%C2%B7%20Android%20%C2%B7%20desktop-478c4b?style=flat-square" alt="Web, Android, macOS, and Windows apps">
</p>

ZevBot is also an **AI content factory**: articles, social posts, video, websites, ads, and routines in one self-hosted workspace. You write to your bots like colleagues. They plan the work, do it, show you the result, and ask before anything risky.

Keys, chats, memories, and files stay on your machine. You choose the AI model. You own the data.

<p align="center">
  <img src="docs/images/card-team.png" alt="Multi-agent AI team: ZevBot passes work to Writer, Video, Social, and Research bots" width="49%">
  <img src="docs/images/card-memory.png" alt="Self-hosted AI assistant memory in plain text you can read and change" width="49%">
  <img src="docs/images/card-routines.png" alt="AI automation routines that run on a schedule and can be switched off" width="49%">
  <img src="docs/images/card-articles.png" alt="AI content factory articles published, scheduled, and saved as drafts" width="49%">
  <img src="docs/images/card-ads.png" alt="Ad results with change requests that wait for owner approval" width="49%">
  <img src="docs/images/card-control.png" alt="Owner approval cards and a password vault the AI model never sees" width="49%">
</p>

## Why run ZevBot on your own server

- **Open source.** MIT license. Read the code, run it, and change it.
- **Self-hosted AI assistant.** One Rust program, `botd`, keeps the bots, chats, and connections on a computer you control.
- **Any AI model.** Connect Claude, Codex, Google Antigravity, or any OpenAI-compatible API key. Each bot can use a different one.
- **A computer for every bot.** On Linux a bot can have a screen, a browser, and a terminal. Watch live, and take over when you want.
- **Approvals before risky work.** With checked actions on, the broker asks you before mail, publishing, spending, and other sensitive steps.

A hosted assistant such as Grok Bot lives on someone else’s servers. ZevBot is the self-hosted path: your hardware, your accounts, your rules.

## What it does

- **Ready-made bots.** Add a Writer, Video Editor, Social Manager, Researcher, or Inbox Assistant in one tap. Save your own bots as files and share them.
- **Multi-agent team.** Tell ZevBot what you need. It passes work to the right teammate and brings the result back.
- **Memory that stays.** Each bot keeps notes in plain text you can read and change.
- **Content Studio.** Plan reels from long videos, keep brand editing styles, and send finished work to the planner.
- **Your websites.** Connect as many as you like. Bots research, write, schedule, and publish SEO articles.
- **Social media automation.** Plan and publish to Instagram, Facebook, LinkedIn, TikTok, YouTube, and X with your own accounts.
- **Video.** Scripts, voiceover, captions, screen recordings, and finished videos, rendered on your server or on your own Google Colab GPU.
- **Ads.** See Meta and Google campaigns in one place. Bots propose changes. Spending starts only when you say so.
- **Routines.** Put work on a schedule. Pause a routine with a switch.
- **Live voice calls.** Talk to a bot in real time with Gemini Live. The bot can use tools, show visuals, and work with the team.
- **Voice typing.** Dictate in the chat. Live transcription can keep English as English and write Urdu or Hindi as Roman Urdu.
- **Android app.** Native phone app with chat, notifications, dictation, live calls, and in-app updates from your server.
- **Desktop apps.** Native macOS and Windows apps, a floating on-screen avatar, and optional control of that computer.
- **Gmail and other apps.** Watch mail, draft answers, and connect Slack, Notion, Google Sheets, and more through your own accounts.
- **Storage you choose.** Keep files on the server, or offload large media to Backblaze B2 or Wasabi.

A new ZevBot is empty. Every website, account, and key in it is one that you connect: [Using ZevBot](docs/using-zevbot.md) shows how.

<p align="center">
  <img src="docs/images/card-android.png" alt="ZevBot Android app for chat, live calls, dictation, and notifications" width="49%">
  <img src="docs/images/card-desktop.png" alt="ZevBot native desktop apps for macOS and Windows with a floating bot avatar" width="49%">
  <img src="docs/images/card-calls.png" alt="Live voice calls with a ZevBot personal AI agent" width="49%">
  <img src="docs/images/card-studio.png" alt="Content Studio for reels, brand editing styles, and the social planner" width="49%">
  <img src="docs/images/card-voice.png" alt="Voice typing in ZevBot chat, with Roman Urdu for Urdu and Hindi dictation" width="49%">
  <img src="docs/images/card-storage.png" alt="ZevBot file storage on the server, or Backblaze B2 and Wasabi for large media" width="49%">
</p>

## AI content factory

ZevBot keeps content work in one place, from idea to publish.

1. **Plan.** Ask for a 30-day article calendar, reel ideas, or a week of social posts.
2. **Make.** Writer drafts SEO articles. Video Editor cuts scripts, voiceover, and screen recordings. Social Manager writes captions.
3. **Review.** Articles, planner posts, and ad plans wait in the workspace. Bot-made social posts wait for your approval.
4. **Publish.** Scheduled articles go live through your website’s Content API. Linked social accounts can publish through the platform API, or through the bot’s browser.
5. **Repeat.** Routines run the same jobs every morning, every Monday, or on any cron time you set.

Images and video can come from Google Flow or your Gemini API key. Heavy renders can run on a GPU in your own Google Colab.

## Apps, desktop, and calls

| App | What you get |
| --- | --- |
| **Web** | The full workspace in the browser. Install it as an app, including on iPhone from Safari. |
| **Android** | Native Flutter app. Chat, live calls, dictation, notifications, and updates from your own server. [Build the Android app](app/README.md). |
| **macOS and Windows** | Native desktop apps. Close the window and keep a floating bot on screen. Bots can use that computer when you allow it. [Desktop app](DESKTOP.md). |

Live voice calls need a Gemini API key in Settings. Each bot can have its own voice. During a call the bot can show an article, image, file, or card under the call screen.

On a Mac you can try the chat and the desktop app. The bots’ screens and browsers need Linux.

## A look inside

<p align="center">
  <img src="docs/images/zevbot-chat.png" alt="ZevBot chat with the main bot planning an article and a short video" width="49%">
  <img src="docs/images/zevbot-new-bot.png" alt="Adding a ready-made Writer, Video Editor, Social Manager, Researcher, or Inbox Assistant" width="49%">
  <img src="docs/images/zevbot-articles.png" alt="Article planner with scheduled and draft SEO posts" width="49%">
  <img src="docs/images/zevbot-ads.png" alt="Ads page with spend, clicks, and a campaign change request" width="49%">
  <img src="docs/images/zevbot-routines.png" alt="Routines page with scheduled AI automation jobs and on-off switches" width="49%">
  <img src="docs/images/zevbot-websites.png" alt="Connecting a website Content API in ZevBot Settings" width="49%">
</p>

## Also from the maker of ZevBot

<p align="center">
  <a href="https://bizlif.com/?utm_source=github&utm_medium=readme&utm_campaign=zevbot">
    <img src="docs/images/bizlif-banner.png" alt="Bizlif all-in-one website builder, online store, POS, CRM, invoicing, and social planner for small businesses, with a free plan, Pro at $15.99 a month, and Advance at $21.99 a month" width="100%">
  </a>
</p>

[Bizlif](https://bizlif.com/?utm_source=github&utm_medium=readme&utm_campaign=zevbot) is the all-in-one website builder, online store, POS, CRM, invoicing, and social planner for small businesses. Start on the free plan. Pro is $15.99/month and Advance is $21.99/month, US pricing. Bizlif takes 0% platform commission on sales.

[Start free on Bizlif](https://bizlif.com/?utm_source=github&utm_medium=readme&utm_campaign=zevbot) · [See Bizlif pricing](https://bizlif.com/pricing?utm_source=github&utm_medium=readme&utm_campaign=zevbot)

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

1. **Settings → AI connections:** connect Claude, Codex, Google Antigravity, or an API key.
2. **New bot:** pick a ready-made bot or describe your own.
3. **Settings → Websites** and **Apps:** connect what your bots should work with.
4. Say hi to **ZevBot**, your main bot, and give it a job.

Bots’ computers need Linux. On a Mac you can try the app and the chat.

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
  You["You<br>web, phone, or desktop"] --> ZevBot["ZevBot<br>main bot"]
  ZevBot --> W["Writer"]
  ZevBot --> V["Video Editor"]
  ZevBot --> O["Your own bots"]
  W & V & O --> B{"Broker<br>checks, asks, logs"}
  B --> C["Computer<br>screen, browser, files"]
  B --> S["Your websites<br>and accounts"]
  You --> Call["Live voice call"]
  Call --> ZevBot
```

One Rust program, `botd`, runs everything and stores it on your server. The AI model proposes the next step. The broker checks it, asks you when needed, and does it. More in [Architecture](docs/architecture.md).

## Docs

| | |
| --- | --- |
| [Using ZevBot](docs/using-zevbot.md) | Connect websites, articles, social media, and ads |
| [Install on a VPS](docs/install-vps.md) | One command, from an empty server to https |
| [Backend](docs/backend.md) | How the server works, and running it by hand |
| [Configuration](docs/configuration.md) | Every setting |
| [Login and security](docs/auth.md) | Owner account, authenticator, Gmail |
| [Computer](docs/computer.md) | Screens and browsers of the bots |
| [Bots, teams and skills](docs/team.md) | Ready-made bots, import and export |
| [Content API](docs/content-api.md) | Connect your own website |
| [Android app](app/README.md) | Build the phone app |
| [Desktop app](DESKTOP.md) | Build the macOS and Windows apps |
| [Decisions](docs/adr/) | Why things are the way they are |

## Status

Early. Expect changes. Run it on a server you can afford to reset, and keep backups of `DATA_DIR`.

## License

[MIT](LICENSE)

ZevBot is an open-source alternative to Grok Bot. It is not affiliated with xAI, X, Anthropic, OpenAI, Google, or Meta. All product names belong to their owners.
