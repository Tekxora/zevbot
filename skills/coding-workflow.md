# Coding workflow

> Read before writing or changing any code. The owner's rules for clean, minimal, tested changes, and the path from task to pull request: understand, reproduce, smallest change that follows existing patterns, tests, verify, self-review, independent review, PR.

## The owner's code rules (always)
- Change only what the task needs. No "while I'm here" refactors, renames, reformatting or dependency bumps. Suggest extras in chat instead.
- Follow the code around you: same patterns, naming, file layout, error handling, styling system and test style. Reuse existing helpers before writing new ones.
- No dead code, commented-out code, unused imports or variables, duplicated logic, placeholder or TODO stubs, fake data, debug prints or speculative options "for later".
- No hacks: no hard-coded IDs or URLs where config exists, no swallowed errors, no `any`/`unwrap` shortcuts where the codebase handles errors, no disabling lint or tests.
- Comments explain why, never what the next line does. No chatty or AI-sounding comments.
- Every behaviour change has a test that fails before the change and passes after it. UI changes also get screenshots (see the ui-testing skill).
- Leave nothing behind: temporary files, scripts, logs and branches you created are removed before you report.

## Steps
1. **Understand.** Restate the goal in one line. Read the relevant code, its tests and recent history (`git log -p -n 5 -- <file>`). Use `edit` search to find code, `edit` outline on big files and then view only the ranges or the one `symbol` you need, and `investigate` to look into several independent questions at once. Put every independent read of a step in one response: they run side by side. Find the existing pattern you will follow. If the request is ambiguous, ask one question before coding.
2. **Get the code.** Always a `repo` checkout, then run its `next` command: it clones `/outputs/work/<name>` the first time and only fetches afterwards, so installed dependencies and caches stay. Start from the code map the checkout returns instead of exploring again. If `git status` shows unfinished work, commit or stash it on its own branch first. Dependencies install by themselves in the background after `next` (once per lockfile version, from the local cache); before a typecheck or test, run the `dependencies.wait` command the checkout returned. Create the task branch from the latest default branch: `git switch -c fix/<short-topic> origin/<default>`; if it already exists from an earlier attempt, `git switch fix/<short-topic>` and keep its commits. Never `switch -C` or `checkout -B`: they silently reset a branch.
   Keep the exact typecheck and test commands per package in the code map's `## Commands` section (e.g. `npx tsc --noEmit --incremental --tsBuildInfoFile /outputs/work/.tsbuildinfo/<repo>/<package>.json -p <package>`), so the next task runs them at once.
   Before the final report, update the map with `code_map` write: new or changed key files, commands that worked, and the bug locations you fixed as file:line.
3. **Write down the cause and the plan.** For a bug, first post a plan whose root-cause step carries 2 or 3 hypotheses (claim, file:line or command to check, cost read/run/live), check the cheapest first and work code first (debugging skill, section 0). When the fix is done, add it to the code map's `## Past bugs` as symptom -> cause (file:line). Then: As soon as you know the cause, say it in a few lines with the evidence, then post the plan with the `plan` tool (a one-line summary, step titles of a few words, in the owner's language) and start the first step. Mark each step with `plan` `step` as you start it. Do not re-read files you have already read or repeat the same status; if you need a detail again (for example after a summary, whose run facts list what you read), view that range only.
4. **Show the problem.** A test, a script or a screenshot in which the bug or the missing behaviour can be seen (see the debugging skill).
5. **Turn it into a test** before you change the code: one behaviour, a name that says it, the real code instead of mocks where you can. Run it once and read why it fails; a test that fails for another reason proves nothing.
6. **Make the smallest change** that passes the test. Run the full relevant test suite, the linter, the type checker and the build. Long commands (builds, full test suites, installs): `job` start and keep working; when you need the result, `job` status with wait (up to 600 s) returns the moment it ends. Never wait with `sleep` or a polling loop (refused), never delete `.next` or other build caches, one heavy build at a time. Give `check` with an edit to type-check in the same step.
7. **Verify the code.** Tests, typecheck and lint pass. Report only what you ran, with the command and its result. UI proof comes after the PR (step 12).
8. **Self-review the diff.** `git diff origin/<default>...HEAD`. Remove anything not needed for the goal, any leftover debug output, any duplication. Check names, error paths, edge cases (empty, long, slow, offline, unauthorised).
9. **Independent review, at most twice.** Call `review` with the diff command and the goal. It lists only blocking problems. Fix those and review once more if you changed much; there is no third round. Note minor points in the PR body instead of looping, and explain to the owner any blocking point you think does not apply.
10. **Commit** with a message saying what and why (`fix(sidebar): show one question card at a time`). One logical change per commit.
11. **Push and open the PR.** `git bundle create /outputs/repos/<branch>.bundle <branch> ^origin/<default>`, `repo` push, then the github tool: `POST /repos/<owner>/<name>/pulls` with title, a body listing the change, how it was tested and screenshots paths, and the rollback. Never push to the default branch.
12. **UI proof (UI changes).** Now `preview` recipe next and the screenshots (ui-testing skill); post them as a PR comment. At most 10 minutes from the first preview attempt to a page on screen; otherwise report "UI not verified" with the reason.
13. **Report** in the owner's language: what changed, test and build results, screenshots, PR link, anything not done.

## Stop and think again when
- you have read for several rounds and there is still no plan and no edit;
- the diff touches files the task does not need;
- you add an option, helper or layer that only one place uses;
- a test turned green because it was skipped, removed or made weaker;
- your report would contain "should work".
