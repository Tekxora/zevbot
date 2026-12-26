# 0031: Phase 0: AI-first interface, durable jobs and media provider setting

Date: 18 Dec 2026. Status: accepted (Phase 0).

## Context
ZevBot is used mostly by talking to it, but the console opened on a list of bots with a tab bar of
tools (Planner, Stats, Projects, Ads) in a blue, colourful style. Long work (renders, uploads,
syncs) had no durable record: a restart lost it. SQLite ran without WAL or a busy timeout, so a
long write could block readers. Bots had no way to read a page's console errors or failed
requests when checking a site, and there was no place to choose how images and video are made.

## Decision
- **Chat is home.** Web and app open on ZevBot's chat in a ~760px column with a welcome prompt and
  suggestions. ZevBot can answer with inline cards: a fenced `zev-card` JSON block (title,
  subtitle, tag, items, up to 3 actions, one primary). A card button sends its reply text as the
  owner's next message, so cards need no new endpoints.
- **Sidebar:** New chat, Search, then Content, Planner, Ads, Websites, Routines, then
  Chats, profile and Settings. Stats, Projects and the detailed Ad accounts page stay, one level
  down (from Content, Routines and Ads). Phones use a 6-item bottom bar; in the app the
  bot list is the drawer behind the chat.
- **Monochrome design:** backgrounds #131314 / #101011 / #1B1B1C / #212122, lines #2A2A2B, text
  #EDEDEC / #9A9A98 / #6E6E6C, one white primary (#F4F4F2 with #111 text), Inter, 14px card radius.
  Colour only in small status dots (green, amber, grey, red). Brand and platform colours are not
  used as fills.
- **SQLite:** WAL, `busy_timeout = 5000`, `synchronous = NORMAL`, foreign keys on.
- **Durable jobs:** a `jobs` table (kind, status, payload, attempts, max attempts, run after,
  lock time, last error, result). One worker claims a due job atomically, retries failures with
  backoff (30s doubling, 1h cap) until `max_attempts`, and on startup (and every few minutes)
  puts jobs locked for more than 15 minutes back in the queue. The owner can list, cancel and
  retry jobs. Only the `noop` kind is enqueued over HTTP for now; real kinds (render, upload,
  sync) are added with their features.
- **Media provider setting:** `google_flow_mcp` (default), `google_flow_browser`, `gemini_api`,
  stored in preferences; `GET/PUT /api/preferences/media`, shown in Settings -> Media generation.
- **Browser debug reads:** the `browser` tool gains `console`, `errors` and `network`
  (read-only, no approval, URL query strings stripped, output capped), and `screenshot` with
  `full` for the whole page. The computer installer pins agent-browser v0.45.1 and keeps Chrome
  on the current stable.

## Consequences
- Every existing flow and setting keeps its place; only navigation and styling moved.
- Pages for Content, Ads and Websites are scaffolds until their data sources (Gmail
  sync, Search Console and GA4, the video pipeline) land in later phases.
- New long-running features must go through the jobs table instead of in-memory tasks.
