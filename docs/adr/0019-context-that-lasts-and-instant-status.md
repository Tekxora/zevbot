# 0019: Context that lasts, instant status, prefix-stable requests

## Context
A replay of a real 31-minute bug-fix run: the root cause came in 3.6 minutes, then 27 minutes went to
22 summaries (one every ~85 s, 4 of them raw tool-call markup), refused re-reads after each summary,
a stale repository bundle, and a "kitna hua" reply that pasted the model's narration.

## Decision
- The context budget is ~70 % of the model's window (known by name or `ZEV_CONTEXT_TOKENS`),
  capped by `ZEV_HISTORY_CAP_CHARS` (700k chars) for latency. The owner's task and code maps are
  never shortened.
- The summarizer gets the owner's task, the plan, the run facts and the working copy's diff; output
  with tool markup or without a goal is rejected (one retry, then a digest). Summary calls are model
  rows in the action log. Run facts (branch, files read and changed, skills, checks, failures, PR)
  are kept by the runtime and re-injected after every summary.
- Tool-call markup written as text (DSML) is parsed into real tool calls and never shown.
- Reasoning is sent for every step since the latest user message, and runtime notes ride in the
  latest tool result, so the rendered prefix stays the same and the provider cache keeps growing.
- A progress question during a run is answered from the plan, run facts and elapsed time (done,
  left, an estimate), without a model call. The busy classifier has its own short prompt.
- Reads: batched reads do not count, the budget resets after a summary, reads past it carry a
  warning and are refused only at twice the budget. Steering is time-based (no change for 6 min
  after the plan) or on identical repeated calls, not on similar narration.
- `edit outline`, `symbol` views and big-file views that return an outline keep large files out of
  the context. Working copies install dependencies in the background once per lockfile version.
- The final reply streams into the chat draft once it is clearly a reply.
- `ZEV_FAST_MODEL` (optional) answers summaries, the busy classifier and status polish.

## Consequences
Prompts are larger but cached; folds become rare. The replay test of the run
(`broker::tests::replay_of_run_303_*`) guards the numbers.
