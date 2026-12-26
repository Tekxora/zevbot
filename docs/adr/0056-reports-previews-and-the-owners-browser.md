# 0056: Reports, previews, studio and browser as screens of their own

Status: accepted (2026-12-26)

## Context
On a phone the chat showed raw file paths, cut pictures and long analyses as walls of text. Content Studio was a list of rows, and typing into a bot's browser reached the page only after Enter.

## Decision
- **Previews:** the server lists the files a message shows, with kind, size and still picture. Clients draw them, grouped by kind; a video loads only when played. Any picture can be answered on its own.
- **Reports:** a bot sends structured blocks with the `report` tool. The server keeps them, draws one page for web and app, and holds comments and pins. The chat shows a card.
- **Content Studio:** videos in a grid with their shorts under them. A short made there goes to the Video Editor as work at once; shorts without a video have their own tab.
- **The bot's browser:** each letter is sent as it is typed. The address bar is live. A tap asks the page whether a field took the focus, and the picture keeps its size while the keyboard is open. Bookmarks belong to the owner, and bots may add to them.
- **Articles:** scheduled articles are read from and written to the site's Content API. The site stays the source of truth.

## Consequences
- A new kind of preview or report block is added on the server first; an older client shows it as a plain file or text.
- The app and the web page show the same report page, so a change is made once.
