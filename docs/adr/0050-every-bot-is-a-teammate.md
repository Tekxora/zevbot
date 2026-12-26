# 0050. Every bot is a teammate

Date: 2026-12-24

## Decision

A new bot joins the team the moment it is made. `team.json` no longer decides who is in the team;
it only orders the members and holds the shared browser, skills and sites. A bot listed under
`private` stays outside.

- The prompt lists every teammate with its job: from `ROLE.md`, else from its memory.
- `ask_bot` looks teammates up when it is called, so running work reaches a new bot too. An
  unknown name is answered with the names that exist.
- `memory` and `chat_history` take `bot`: a bot reads what a teammate knows and did. Only the
  owner of a memory changes it.
- A bot that joins by itself uses the shared browser, unless it already has a browser of its own.

## Reason

The hand-kept list missed a bot, and its teammates told the owner that it did not exist.
