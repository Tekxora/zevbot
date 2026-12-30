# 0064. Proven reads, safe resume after a restart, and fewer questions

Date: 2026-12-30. Changes ADR 0012 and ADR 0053.

## Decision

- A host command that we can prove only reads runs without a card. That includes a
  Python script that opens SQLite with `mode=ro` and only SELECTs, `$(find …)` or
  `xargs` that feeds a read-only tool such as `ffprobe`, `ls`, `stat`, `cat`,
  `head`, `tail`, `grep` or `wc`, and `ffprobe` itself. Anything that can write,
  delete, send, pay, publish, read secrets or `.env`, change the system, or deploy
  keeps the old protection. `every_time` still asks for those even when server
  changes are always allowed.
- After a restart, interrupted work that only rendered, checked, drafted, built
  locally, researched or read starts again, at most twice per task. If the action
  log shows a send, payment, publish, upload or deploy, or the same task has
  already been resumed twice, the owner is asked to write "continue".
- When the owner asked a bot to finish a job, the bot keeps going. It does not ask
  what next, how it looks, or whether to finalize, and it does not re-ask a
  question whose card is already answered. Several independent items the owner
  asked for can move together; one render at a time does not hold the others.
  Spending, publishing, sending to other people and deleting user data still wait.

## Reason

The owner set every permission to always allow, yet read-only checks still showed
cards, a restart waited hours for "jari rakho", and bots asked the same questions
again. Those stops slowed video work without making a send or a deploy safer.
