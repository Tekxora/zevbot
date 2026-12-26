# 0029: Facebook Pages and Instagram through Meta's API

Date: 17 Dec 2026. Status: accepted.

## Context
ADR 0028 publishes every planner post with the social bot's browser. That is slow, breaks when
a site changes its page, and a browser that posts like a robot risks the account. Meta offers an
official API for Facebook Pages and Instagram professional accounts, so those two can be
published and read by the server itself.

## Decision
- **Connecting.** Apps has a native "Facebook & Instagram" app. The owner pastes their Meta
  app's ID, secret and (optionally) the Facebook Login for Business configuration ID there, never
  in a chat. Connect opens Meta's login dialog; the callback at `/oauth/meta/callback` checks a
  one-time state against a `__Host-` cookie, swaps the code for a long-lived user token and lists
  the Pages the user manages with their Page tokens and linked Instagram accounts. Everything is
  sealed with the vault key in `meta.json` in the data dir. Bots and models never see a secret
  or a token; every Graph call carries `appsecret_proof`.
- **Profiles.** "Add to brand" turns a Page or Instagram account into a planner profile with an
  `api` key (`meta:facebook:<id>` or `meta:instagram:<id>`). The planner shows those profiles
  with an API badge.
- **Publishing.** When a post is due, the server publishes its API profiles itself: Page text,
  one or more photos, or a video; Instagram photos, reels and carousels (media is required; images
  are converted to JPEG). Meta fetches media by URL, so the server stages a copy under an
  unguessable name, served at `/media/<64 hex>.<ext>` outside the login for six hours. The link
  of each post is saved on its target. The remaining profiles go to the social bot as before.
- **Fallback.** A target falls back to the browser only when nothing could have been published:
  not connected, the account is gone, the media could not be staged, or Meta refused access (a
  missing permission or an expired token). Any later error fails that target instead, so a post
  is never published twice. A target that already has a link is never published again.
- **Stats.** "Update now" and the daily read ask the API first for followers, daily views,
  reach, engagement, today's posts and the top posts of API profiles, and hand only the rest to
  the bot.
- **Uploads.** The post form has an upload button: the file goes into the social bot's outputs
  and its `/outputs/...` path is added to the post's media.

## Consequences
- While the Meta app is in development mode, posts are visible only to people with a role on the
  app. Going live needs a privacy policy link and may need App Review for the permissions used.
- Tokens last about 60 days; Reconnect renews them. A missing permission shows on the Apps screen.
- Other platforms keep using the browser until they get their own API connection.
  LinkedIn and TikTok follow the same pattern (ADR 0033).
