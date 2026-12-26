# 0037: Output caps that leave room for thinking, and length cut-offs that recover

Date: 19 Dec 2026. Status: accepted.

## Context
Video Editor and ZevBot both failed with `The model returned no reply or tool call (finish_reason: length)`. Work rounds asked for 8,192 output tokens. The connected reasoning model counts thinking against that cap, so a hard round spent the whole budget on `reasoning_content` and returned empty content. The provider adapter treated that as an empty reply, retried twice at the same 8,192 cap, and the broker aborted. Cap recovery only ran when the adapter returned a partial reply, so the empty length case never raised `max_tokens`. The action log then stored a blank `finish_reason` and `retries: 0`. Delegation cards also stripped `_` from `finish_reason`.

The owner asked that large tasks not be held to those small caps.

## Decision
1. **Work rounds start at 65,536 output tokens.** `ZEV_MAX_OUTPUT_TOKENS` defaults to 393,216 and may go up to 1,048,576. After a cut-off the cap still doubles, up to that ceiling. Review, helper, and summary calls get the same room to think. Short side calls send `reasoning_effort: low` so a small visible-answer cap is not eaten by thinking.
2. **An empty `length` / `max_tokens` reply is a cut-off, not a failed call.** The adapter returns it, the broker raises the cap, and the run continues. The same empty reply is not retried at the unchanged cap.
3. **At the ceiling, recover instead of dying.** The next round uses low effort and a short “call the next tool” note. Only repeated cut-offs at the ceiling end the run. Three cut-offs no longer stop a large task.
4. **A provider that rejects a high `max_tokens` is stepped down** (half, then half again) and the working cap is remembered for that model only. A refusal that names some other problem is not treated as a cap limit. The request cap is also kept inside the model’s remaining context window. Short side calls keep their own small caps.
5. **Logs and cards keep the real stop reason.** Failed model rows store `finish_reason` and `retries`. Delegation summaries keep underscores, so `finish_reason` stays readable.
6. **Stream and body limits** are large enough for a full reasoning reply.

## Consequences
- The first work call can use more output tokens when the model thinks hard. A provider with a lower ceiling pays a few rejected requests once, then stays at the cap it accepted.
- Long generations need the existing stream idle timeout; the whole-call timeout is one hour.
