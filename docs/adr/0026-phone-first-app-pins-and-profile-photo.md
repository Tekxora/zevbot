# 0026: Phone-first navigation, pinned messages, profile photo and app logos

Date: 15 Dec 2026. Status: proposed.

## Decision
- On a phone the app and the web open on the Bot list. A chat slides in on top and goes back by
  the back button, the system back or a swipe from the left edge. The last Bot is reopened only on
  wide screens, and no row is highlighted on a phone.
- A message can be pinned: `POST /api/bots/{id}/messages/{message}/pin` with `{pinned}` sets a
  `pinned` column on the message and sends a `message` event. The chat shows the latest pin in a
  bar under the header.
- Another Bot's message shows as a small centred tag ("Message from Writer · time"). Tapping it,
  or holding any bubble, opens a sheet with Reply, Pin and Copy. A reply puts a short quote of
  the message (`> **Name:** ...`) above the owner's words.
- The owner's photo is one file in the data directory: `GET/PUT/DELETE /api/me/photo`, raster
  images only (PNG, JPEG, WebP, GIF by their first bytes), 8 MB at most. `me` carries its URL.
- App logos come through `GET /api/connections/logo/{app}`, fetched once from the catalog's logo
  host and cached in the data directory, so the app can draw SVG logos it could not load before.
- The composer keeps focus when + is pressed, picks photos from the phone's gallery, shows
  waiting files as thumbnails inside itself, and gives a long prompt its own full-width row with
  the buttons below.

## Why
The owner found the phone app treating the Bot list like a sidebar, always reopening the last
Bot, missing app logos, no way to set a photo, other Bots' messages looking like his own, and a
composer that closed the keyboard and hid attachments.
