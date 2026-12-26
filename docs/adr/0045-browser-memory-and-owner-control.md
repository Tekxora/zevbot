# 0045. The browser remembers its tabs, and the owner can use it any time

Date: 2026-12-24

## Decision

- Tabs keep the browser's own stable id. The bot gets the list of open tabs and its recent browser
  steps at the start of a run and after a summary, so it goes back to the tab it left (a code from
  email into the sign-up tab) instead of starting again.
- The owner has an address bar, tabs, back and reload over the bot's screen, whether the bot works
  or rests.
- In the app the screen behaves like a photo: two fingers zoom, one finger moves or scrolls, a tap
  clicks, a hold right-clicks. This runs in the viewer page ahead of voxl's touch code and hands
  voxl plain mouse events (`app/lib/ui/screen_touch.dart`).
- Files go into a page through the browser itself. A native file window that a page opens is
  closed at once (`file_window.rs`), because nothing would ever close it.
