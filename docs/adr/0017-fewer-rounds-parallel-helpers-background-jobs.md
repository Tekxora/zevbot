# 0017: Fewer model rounds: code search, edit with check, background jobs, parallel helpers, cache-friendly context

**Why.** A recorded UI bug-fix run took 111 model rounds (about 13.7 s and 29,000 input tokens each, 3.2 million input tokens in all) for 146 tool calls, of which 62 were grep/rg/find through the shell, 53 were file reads and only 5 were edits. Time went to exploring one small step per round, not to changing code.

**Search.** `edit` search finds a regular expression in a file or folder of the working copy with numbered context lines and an optional file glob, skipping .git, dependencies and build output, in one call. It is a read: it needs no approval, runs side by side with other reads and counts toward the read budget like a view.

**Edit with check.** `edit` replace or create takes `check`, a command run from the repository root right after a successful change (type checker, linter, one test); the result carries its exit code and the end of its output. A change and its verification cost one model round instead of two. The check needs the same approval as a shell command; when it is denied, the edit is kept.

**Background jobs.** `job` start runs a long command detached inside the bot's computer (in /tmp/zev-jobs/<id>) and returns at once; `job` status shows it, optionally waiting up to ten minutes. Before every round the loop checks the jobs this run started and, when one has finished, adds a note with its exit code and the end of its log, so the model keeps working instead of polling. Jobs end with the computer, like other background processes.

**Parallel helpers.** `investigate` hands one to four independent questions to helpers that run at the same time. Each helper is a short loop (at most eight rounds) on the bot's model with its own small context and only read tools: edit view and search, code_map read and knowledge. Helpers never get approval cards, shell, writes or further helpers. Their model calls and tool calls are logged like the bot's own (tools as `helper:<name>`), and only their findings (capped) enter the main context.

**Cache-friendly context.** Rewriting an earlier message makes the provider's prompt cache miss from that point. Old long tool output is therefore shortened in batches, once 120,000 characters of it are waiting, instead of on every step. In a replay of a 60-step run (in the tests) the characters a prefix cache cannot reuse drop by a third (2.99 M to 1.90 M) while about a tenth more characters are sent. The system prompt and tool list stay fixed for a run, so the head of every request is identical. Each `model` log entry now also records the provider's cached prompt tokens (when it reports them) and the request size.

**Measurement.** `bench/run_metrics.py` summarises a run from a bot's `actions.jsonl`: wall time, model calls and time, first-token time, input, cached and output tokens, tool calls by name, refused reads and errors. It prints numbers and tool names only.
