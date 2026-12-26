# 0052. The conversation stays warm

Date: 2026-12-24. Changes ADR 0049.

## Decision

- A bot's conversation with the owner is kept for an hour. The next message adds only what is new:
  the live state, what sub-agents reported, a changed memory, and the message.
- What changes by the minute is not in the conversation's system prompt.
- The line to the owner is posted when the model starts its `task` call, not when the long brief
  is finished.
- Conversation turns use low effort. Sub-agents keep the bot's effort.
- When the owner starts to write, `POST /api/bots/{id}/ready` starts the Claude process. It sends
  nothing, so it costs no tokens.

## Reason

Each message started a new Claude process with no cache and waited for the whole brief: 8 to 17
seconds before the first word.
