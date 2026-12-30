# Using ZevBot

A new ZevBot is empty. It has one bot, ZevBot, and knows nobody's websites, accounts or keys. This page says what to connect, and what you can do after each step.

You need only the first step. Do the others when you want what they give.

| Connect | Where | Then you can |
| --- | --- | --- |
| [An AI model](#1-an-ai-model) | Settings → AI connections | Chat, and give bots work |
| [A website](#3-your-website-and-articles) | Settings → Websites | Plan, write and publish articles |
| [Google](#4-search-and-visitor-figures) | Settings → APIs & Integrations | See searches and visitors, use Gmail and YouTube |
| [Meta, LinkedIn, TikTok](#5-social-media) | Settings → APIs & Integrations, then Apps | Plan and publish posts |
| [Other apps](#7-other-apps-with-composio) | Settings → APIs & Integrations, then Apps | Use Slack, Notion, Google Sheets and many more |
| [Ad accounts](#6-ads) | Ads | See results, plan campaigns, approve changes |

Keys, tokens and passwords stay on your server. The AI model never gets them.

## 1. An AI model

Sign in with a Claude, Codex or Google Antigravity account, or add an API key. Any provider with an OpenAI-compatible address works. Add a second one as a fallback, so work goes on when the first reaches its limit.

Each bot can use its own model: open the bot, then **Settings**.

**Google Antigravity:** the server needs Google's program `agy` ([how to install it](backend.md#google-antigravity)). Press **Connect**, sign in at Google, and paste the code Google shows. All models of your subscription then appear in the model list. Use it only for yourself: Google does not allow sharing a subscription or using it as a general model service, and may pause Antigravity access for use outside its terms ([ADR 0059](adr/0059-antigravity-by-its-own-program.md)).

## 2. Bots

Press **+** next to **Bots**. Take a ready-made one (Writer, Video Editor, Social Manager, Researcher, Inbox Assistant), or start a blank one and tell it in the chat what its job is. It writes down what it should remember.

You can write to every bot. When you are not sure who should do something, tell ZevBot, who passes it on.

A bot can also work on a schedule. Say "every Monday at 9, send me five article ideas", or open **Routines**. The switch there pauses a routine without deleting it.

More: [Bots, teams and skills](team.md).

## 3. Your website and articles

ZevBot does not need your website's database or a login to its admin area. The website offers a small door, the **Content API**: list posts, read one, save one, upload a picture. ZevBot knocks with a token that you can take back at any time.

**Give your website the door.** Somebody who can change its code does this once. An AI coding tool can do it too, with a message like this:

> Add the API described in docs/content-api.md of ZevBot to this website, on top of its existing blog. Make one secret token, store only its hash, and show me the token once.

ZevBot has no ready-made plugin for WordPress, Shopify or Wix yet. On those, the site needs a small plugin or app that offers this API.

**Connect it.** In **Settings → Websites**, fill in the name, the domain, the Content API address (it must be https) and the token. Turn on **The website schedules posts itself** only if the site supports that. To add another website, fill in the empty form below the saved ones. Each has its own address and token, and there is no limit.

**Write.** Ask in chat, for example: "Make a 30-day article plan for My Shop", or "Write an article about cleaning running shoes for My Shop and schedule it for Friday at 10". Everything shows under **Articles**: drafts, scheduled and published. You can open, change and move each one there.

**What is checked.** An article goes live only when it passes these checks. If not, it waits and says why.

- It starts with an introduction that answers the search and has the main keyword in it.
- It has at least three sections, with short paragraphs.
- It has a featured image. All pictures are WebP and have a description.
- Links to other websites are marked `nofollow`.

**When it goes live.** A scheduled article is published at its time without asking again: scheduling it is the approval. To look first, ask for a draft. Removing an article from the plan does not delete it from your website.

## 4. Search and visitor figures

This part is separate from articles, and only reads.

1. In **Settings → APIs & Integrations**, open the **?** at Google and follow the steps. You make your own Google app and paste its two keys.
2. Open **Websites** and press **Connect Google**.
3. Choose the sites. ZevBot shows clicks, searches, positions and visitors, and suggests articles from searches where you nearly rank.

**Health check** sends a bot through a site to look for errors and broken links.

## 5. Social media

1. In **Settings → APIs & Integrations**, follow the **?** for the network. You use your own developer app there; some networks review it before it may post in public.
2. Open **Apps**, choose the network and connect your account.
3. In **Planner**, make a brand and add the accounts to it.
4. Ask for posts, or add them in the planner. They go out at their time.

Accounts without a connection can still be used through a bot's [own browser](computer.md), where you sign in once.

## 6. Ads

ZevBot reads your ad accounts and proposes. Spending starts only when you say so.

Press **Create Ads bot** first if you want one bot for this alone. Without it, your Social Manager takes the work.

**See results.** For Meta, save your Meta app (step 5), then press **Authorize Meta Ads** on the **Ads** page. Every ad account you allow shows with its spend, clicks and campaigns. For Google Ads, or without a Meta app, press **Ad account** and enter its number: a bot reads the figures through a connected app or in its browser and fills in the page. Set a monthly budget there to be warned at 90 percent.

**Improve.** A bot that finds something to change files a request, such as "pause this campaign", with its figures. It waits under **Change requests**. On **Approve**, the bot makes that one change.

**Start a campaign.**

1. Say "Plan a Meta campaign for the summer sale, at most 10 dollars a day".
2. The plan shows under **Ad plans**. On **Approve (paused)**, a bot creates it switched off.
3. To start it, press **Authorize Meta launch** once. Then open the live Meta report, press **Review launch**, look at the budget and press **Activate campaign**. You can also start it in Meta or Google yourself.

You pay Meta or Google directly. ZevBot never holds payment details.

## 7. Other apps with Composio

Slack, Notion, Google Sheets, Calendar and many other apps connect through [Composio](https://composio.dev), with **your own** account. ZevBot has no shared key; without yours, this part is off and all else works.

1. Sign in to Composio, open **Settings → Project Settings → API Keys** and copy the project API key.
2. In **Settings → APIs & Integrations**, paste it at **Composio** and save.
3. Open **Apps**, choose an app, press **Connect** and sign in there.

If the server's user is already signed in with Composio's own program (`composio login`), that account works without a key.

A few apps need an OAuth app of your own. ZevBot says so; you add it once in the Composio dashboard. A bot asks you before it uses a connected app, unless you allow it always.

## 8. Video rendering on Google Colab

Long videos take hours on a server without a graphics card. Bots can render them on a GPU in **your own** Google Colab instead.

1. Get Colab Pro or compute units at [colab.research.google.com/signup](https://colab.research.google.com/signup). The machine is paid from your units.
2. In **Settings → APIs & Integrations**, save your own Google OAuth client; the **?** there shows each step. Copy the **Colab URI** from that page into the client's redirect URIs, and add yourself as a test user.
3. Open **Settings → Video rendering**, press **Connect Google Colab**, and leave the Colab permission ticked.

From then on bots send heavy renders there by themselves and bring the files back. The machine turns off a few minutes after the last job. In the same place you choose the GPU, see the units used this month, or switch it off. Work stops at 180 units a month; `ZEV_GPU_MONTHLY_UNITS` changes that. When Colab has no free GPU, the server renders as before.

A job sends that project's files to Google. Keys, `.env` files and the rest of the server stay where they are.

## 9. Asking you first

With `ZEV_ENFORCE_ACTIONS=on`, every action is checked, and one that needs your word shows as a card in the chat. In **Settings → Permissions** you choose per kind of action: always ask, always allow or always deny. A command that only reads, such as a read-only database query or `ffprobe`, runs without a card. After a restart, safe unfinished work (a render, a check, a draft) continues by itself; a send, payment, publish or deploy still waits for you.

## Start again, move, back up

All that is yours is in `DATA_DIR` and `WORKSPACE_DIR`. Copy both to back up or to move to another server. Without them, the same program is an empty ZevBot again.

## Updates

When a new version is out, a green dot appears on your profile icon. Open the menu, choose **Update available**, read what is new and press **Update now**. ZevBot builds the new version while your bots go on working, waits until they are done, backs up the database, and restarts. Bots, chats, memories and connections stay. If anything fails, the version you have goes on.
