# 0049. The main bot only talks; sub-agents do every piece of work

Date: 2026-12-24
Status: accepted (replaces the parts of 0043 on who does small jobs and how results are told)

## Context

With 0043 the bot did small jobs itself, so it was busy while the owner wanted to talk, and a
sub-agent's result waited for one more turn of the bot. The owner wants the main bot free at
all times, work running side by side, and results without added delay. He also found the
website and the phone app slow.

## Decision

Sub-agents:

- The main bot answers in a short talking turn and starts a sub-agent for every piece of work.
  A sub-agent has the bot's own model, tools, browser and memory, so it can do all the bot could.
- A sub-agent writes its result into the chat itself; the bot does not retell it.
- The owner typing "stop" stops the bot and all its sub-agents. There is no stop button; the
  chat shows one typing pill.
- This costs one small extra model call per message.
- Replies sit in bubbles. The owner can put an emoji on a message (`messages.reaction`).

Speed:

- Phone app: no live blur. About 13 blurs were redrawn on each frame, which took longer than a
  frame lasts. Bars are a near-solid tint. The tab bar has one highlight that glides, and a page
  opened again shows its last data at once and refreshes behind.
- Website: file addresses carry the build's fingerprint, and the service worker keeps only the
  app's own public code for that build. Chats, sign-ins and API answers are never kept.
- `boot.js` sets the theme and asks for the first data before the rest of the code loads; the
  page shows soft shapes until it arrives. No outside fonts.

## Consequences

- The owner can talk while several pieces of work run.
- Bars no longer look like frosted glass in the app.
- A new release is fetched once per browser, then opening needs only the page and the data.
