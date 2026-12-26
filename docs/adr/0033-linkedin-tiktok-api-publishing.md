# 0033: LinkedIn and TikTok through their official APIs

Date: 18 Dec 2026. Status: accepted.

## Context
ADR 0029 publishes Facebook, Instagram and later YouTube through official APIs, and leaves
every other planner profile on the social bot's browser. LinkedIn and TikTok already appear
as planner platforms, but only for browser posting. Both now offer a public posting API that
a self-hosted owner can connect with their own developer app. X stays on the browser because
its API is paid.

## Decision
- **Connecting.** Settings → APIs & Integrations and Apps take the owner's LinkedIn Client ID
  and secret, and TikTok Client Key and secret. Secrets stay sealed in `integrations.json`.
  Connect opens the platform login; callbacks at `/oauth/linkedin/callback` and
  `/oauth/tiktok/callback` check a one-time state against a cookie. Tokens live sealed in
  `linkedin.json` and `tiktok.json`. Bots and models never see a secret or a token.
- **LinkedIn.** OAuth 2.0 three-legged flow with `openid`, `profile`, `email` and
  `w_member_social`. An optional Organization ID also asks for `w_organization_social` and
  `r_organization_social`. The member `sub` becomes `urn:li:person:…`. Posts go through the
  versioned Posts API: text, a link article, an image, or a video.
- **TikTok.** Login Kit OAuth on the web callback, with CSRF `state` and PKCE
  (`code_challenge` is hex SHA-256 of the verifier, as TikTok documents for Login Kit).
  Scopes: `user.info.basic`, `user.info.profile`, `user.info.stats`,
  `video.upload`, `video.publish`, `video.list`. Access tokens refresh before expiry, and the
  rotated refresh token is stored. Direct Post uses `creator_info/query`, then
  `video/init` (`FILE_UPLOAD` or `PULL_FROM_URL`) or photo `content/init` (`PULL_FROM_URL`).
  Local photos are staged at `/media/<64 hex>.<ext>` for a few hours.
- **Profiles.** "Add to brand" writes `linkedin:person:<id>`, `linkedin:organization:<id>` or
  `tiktok:user:<open_id>` on the planner profile `api` field. The planner shows the API badge.
- **Publishing and stats.** Due posts on those profiles go through the API. A target falls
  back to the browser only when nothing could have been published: not connected, the account
  is gone, media could not be staged, or the platform refused access. Organization and TikTok
  stats use the API first. LinkedIn member follower counts are not on this API, so those
  profiles still go to the social bot for stats.
- **Browser fallback.** A LinkedIn or TikTok profile that is not API-linked still posts
  through the social bot's browser, as before.

## Consequences
- LinkedIn posting needs the Share on LinkedIn / Community Management products on the owner's
  app. Organization posting needs a Company Page role.
- TikTok Direct Post stays private until the app passes Content Posting API audit. Photo
  `PULL_FROM_URL` needs the owner's HTTPS domain verified in the TikTok app.
- Developer apps must list the exact redirect URIs
  `https://<owner-origin>/oauth/linkedin/callback` and
  `https://<owner-origin>/oauth/tiktok/callback`.
