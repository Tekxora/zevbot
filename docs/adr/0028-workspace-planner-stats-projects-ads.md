# 0028: A workspace beside the chats: social planner, stats, projects and ads

Date: 16 Dec 2026. Status: proposed.

## Decision
- The web gets five tabs: Chat, Planner, Stats, Projects and Ads. Computers show them in a top
  bar; phones show them in a bottom bar that hides while a chat is open or the keyboard is up.
  The app gets the same five screens. Each view reloads when the server sends a `workspace`
  event for its area.
- **Planner.** Brands hold social profiles (YouTube, Instagram, Facebook, X, TikTok, LinkedIn).
  A post has a brand, a title for the owner, a caption, optional media, the profiles it goes to
  and a time. Views: list, week and month. A post the owner makes is scheduled at once; a post a
  bot makes waits in `approval` until the owner approves it, because every post is public.
- **Publishing.** When a post's time comes the server hands it to the social bot, which
  publishes it from its own computer with its browser and reports the links or the reason it
  failed with the `planner` tool. A post with no report after 45 minutes is marked failed and
  can be retried. Platform APIs can take over later per platform, once one is connected.
- **Stats.** The social bot reads each profile's followers, views, reach, engagement and posts
  and records one row per profile per day. The owner presses Update now, or turns on a daily
  read at 06:00. The dashboard shows totals against the period before, a row per profile with a
  trend line, views by day and the top posts.
- **Projects.** A project has a repo, an optional site and a worker bot. Its items move
  inbox → research → prototype → your approval → building → review → live. A bot may research,
  prototype and ask for approval; it can only start building an approved item, and only the
  owner marks an item live. Errors land in the same inbox (a watched site is opened every five
  minutes; a failure files one error and closes it when the site is back).
- **Ads.** Meta and Google ad accounts, read-only. The ads bot records spend, impressions,
  clicks and results per campaign per day with the `ads` tool. The dashboard sums them, shows
  the month's spend against a budget and flags rising cost. A bot never changes an ad on its own:
  it files a change request, and only an approved request is handed back to it to carry out.

## Defaults for the six open questions in the plan
1. Posts go out through the social bot's browser for now; an API replaces it per platform once
   that platform is connected.
2. The planner starts with three brands and no profiles. The owner adds each profile.
3. Bot-written posts always wait for the owner's approval.
4. X is posted through the browser, since its API costs money.
5. Ads work goes to a bot named "Ads" when there is one (the Ads page offers to make it), and to
   the social bot until then.
6. Meta and Google are connected later through Apps, with the owner's own sign-in. Until then
   the bot reads the figures in its browser.

## Why
The owner runs several brands and products from his phone. He wants one place to see what is
going out and when, how each profile is doing, what each product needs next and what the ads
cost, with the bots doing the work and him approving anything public or anything that spends.
