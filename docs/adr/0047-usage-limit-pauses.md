# 0047. A used-up usage limit pauses the work, it does not fail it

Date: 2026-12-24

## Decision

When the provider says the usage limit is used up, the bot writes a normal message with the time
left, and the work is kept. When the time has come, one tiny request checks that the limit is back;
then the bot says so and goes on with the same work. Stop, or a new message, ends the wait.

Nothing runs meanwhile, so waiting costs no tokens. The code is in `limits.rs` and works for every
harness that reports a usage limit.
