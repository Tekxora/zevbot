# 0021: Live deploy status, more actions per round

Date: 24 Nov 2026. Status: accepted.

## Context
A run finished its code, PR and merge in 8 minutes, then sat 12 minutes inside one blocking `server_shell` deploy call. During it, a question about what was left got a stale answer, because "left" came from the plan step and the PR and merge calls were not recognised as facts. The run averaged 1.6 actions per round, and three edits failed on a 99%-similar snippet.

## Decision
1. **The deploy script belongs to the owner.** ZevBot runs the command named in `ZEV_DEPLOY_COMMAND` and reads its progress lines. Build caches, health checks, switching and rollback live in that script.
2. **Host background jobs and status from events.** Long host commands (deploys, installs, builds) run through zev-rootd as detached jobs in `/var/lib/zev-hostjobs/<id>` (group-readable by ZevBot, kept 7 days). The model gets a job id at once and `job status` waits on it; a final report while one still runs is held back once. Run facts now record commits from cherry-pick, the PR and merge from the github tool's body, `gh pr`, the deploy (running, live, failed) and a health check. The status reply drops plan steps whose milestones the facts show, adds an "Abhi:" line with the deploy's live step and minutes, and estimates from the deploy's step table. A host job keeps running if the run is stopped.
3. **More actions per round.** Plan/update are not counted as actions; single actions that are naturally serial (commit, push, PR, merge, deploy, waits, browser) never count. After two avoidable single-action rounds the model is reminded to batch, backing off 2→4→8 while it keeps working one at a time. Edits: when old text is not found but one unique window matches after whitespace-only differences, or at ≥99% similarity with only a few substituted characters (no missing or extra text), it is replaced and the result carries a `fuzzy` diff; indentation drift moves the new text by the same amount; ambiguous matches, partial lines and uneven Python indentation are still refused.

## Consequences
The owner sees the deploy's real step while it runs, and a long deploy no longer blocks the chat.
