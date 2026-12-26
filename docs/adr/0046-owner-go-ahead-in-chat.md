# 0046. The owner's words in chat are the go-ahead for a deploy

Date: 2026-12-24

## Decision

A deploy step (merge, push, an ordinary server command) runs without an approval card when the
owner's own recent message already asked for it. The bot passes the exact words as
`owner_permission`. The server (`consent.rs`) checks that they stand in a recent owner message, that
they are not a "do not" or "ask first", and lets a fast model judge that they cover this step. The
decision is traced.

- Without such words the approval card stays, and "never deploy without asking" always wins.
- Only ordinary deploy steps qualify (`server_guard.rs`): anything that deletes files, drops or
  rewrites data, or touches another site still needs the card.
- A preview link (`*.zev-preview.invalid`) in a reply opens full screen on the bot's own computer.
  No local port is put on the internet.
