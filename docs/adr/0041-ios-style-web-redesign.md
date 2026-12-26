# iOS-style web redesign, file viewer and resizable panels

Restyle the web app with one CSS layer at the end of `styles.css`, between the `iOS REDESIGN` markers. It sets light and dark tokens, a floating labelled sidebar on desktop, one plain header per page, pill composer, accent user bubbles and inset list cards on phones. Transitions stay at 0.12s with no springs. Glass blur is limited to the sidebar and tab bar. No markup, setting or feature is removed.

Open PDF and text attachments in a right-side viewer instead of downloading them. PDFs load in a same-origin iframe; the server serves a PDF inline only when `?inline=true` is asked. Text, Markdown and CSV render from fetched text, with size caps (3 MB file, 600k characters, 2000 CSV rows). Markdown cards render as plain text in the viewer.

The details, team-work and viewer panels get a drag handle on their left edge. Width is clamped and saved per panel in local storage. Only one right panel is open at a time.

The Android app follows the same palette and radii through `theme.dart`. The bot list gets a large "ZevBot & Team" title and inset row cards. The chat header puts the bot name on the left in one bar, and replies have no bubble. Motion is capped at 150 ms with no bounce. Text, Markdown and CSV attachments open in a full-screen reader. PDFs open in an in-app reader drawn by Android's own `PdfRenderer` over a method channel, so no new package is added; pages are drawn as they scroll into view.
