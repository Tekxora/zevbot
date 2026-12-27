# 0062: What a long run costs

## Context
Every round sends the whole conversation again. Measured on a busy server: a browser run of 300 to 500
rounds sent 100k tokens on average each time, 95% of the rounds made a single call, and the counter showed
Claude nearly three times as high as it was.

## Decision
- **Old reasoning leaves in batches.** It used to go whenever a user message came, and each screenshot is one.
  Every removal changed the prompt and the provider billed the rest in full again. It now goes when 30,000
  characters have gathered.
- **The context is capped at 400,000 characters** (about 120k tokens), 700,000 before. A Claude session keeps
  its own cache and starts over after a summary, so it keeps its size. `ZEV_HISTORY_CAP_CHARS` changes it.
- **A browser step can look in the same call.** `then: screenshot` or `then: snapshot` saves the round that
  only looked. A bot that keeps looking in rounds of its own is reminded.
- **One Claude message is counted once**, also when its calls are served over several rounds.

## Consequences
A very long run is summarized a little more often. The owner's task, the plan and the verified facts stay.
