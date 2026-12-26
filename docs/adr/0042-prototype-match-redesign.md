# 0042. Web and Android app match the Dec 23 prototypes

Date: 2026-12-23
Status: accepted (replaces the look in 0041; its file viewer and resizable panels stay)

## Context

The owner approved two iOS-style prototypes (website and phone app) and asked for ZevBot to look
exactly like them, with his own changes on top and no feature removed. The first pass (0041)
kept the old layout and only changed colours, so it did not match.

## Decision

Web:
- A floating glass sidebar: logo, search (Ctrl K opens a palette for pages, bots and actions),
  Workspace and Business groups, the bot list, and a footer with the profile menu and a
  light / dark / device switch. The sidebar can be hidden on a computer.
- One header per page: the page or bot name on the left only, glass capsule buttons on the
  right (work, computer, attach, details panel, more). No descriptions under titles.
- Composer: a round + on its own and a pill field. No hint text and no effort tag in the field;
  reasoning effort moved into the + menu. Past one line the field grows upward and its buttons
  move to a row below. The mic turns into send when there is text.
- Files in chat show as file cards; panels (details, computer, file viewer) are cards on the
  right and stay resizable. Motion is about 120 ms with no bounce.

Android app:
- A floating glass tab bar: Chats, Content, Planner, Ads, More. There is no Home tab.
  Websites, Routines, Apps, Notifications, Usage, Settings, look and log out live in More.
- Chats: large title, search, All / Unread / Pinned, one inset list (ZevBot first, pinned bots,
  then each section under its label). Long-press a bot for pin, read state and sections.
- Chat: round glass back button, the bot in a glass capsule (tap for settings), a round menu
  (bot settings, bot's computer, pinned messages). Composer as on the web.
- Pages: round glass buttons on top, then a large title; filters always visible, actions behind
  the + button.

Bot icons and colours are unchanged. Replies carry no bot icon or name, and neither does the
"working" line or the tag on another bot's message.

Owner follow-up (same day): every page, app and web, has exactly one header row with the page
name on the left and its buttons on the right in that same row; there is no large title under
it. Web filters sit on their own row under the header. The side panel's drag handle is always
visible, and images open in a full-window viewer with arrows.

## Consequences

- Nothing was removed: every old menu entry has a place (profile menu items are in More on the
  phone and in the sidebar footer on the web).
- Screens can be checked against the prototypes with `test/dec23b_screens_test.dart` (app) and
  the headless browser shots (web).

Follow-up 2 (Dec 23): every page header is now exactly one row with no background, on web and app.
View switches, site/brand/status chips and extra buttons move into a filter menu (and a + menu on
phones) opened from that row. Month arrows and project cards stay on the page. The app header sits
straight under the status bar, with no extra gap. The Chats All/Unread/Pinned filter moved into
the same kind of menu.
