# 0018: Code-first debugging: hypotheses, drift self-checks, live data last, past bugs in the code map

**Why.** In a recorded UI bug-fix run the cause was a render condition (theme cards shown only for tasks with status "done" while tasks end as "complete"). The bot found the component early but spent about half an hour on production data and env files (five server or database calls, three of them owner approvals), re-read the same ranges many times after context summaries, and kept a root-cause step active for the whole run.

**Hypotheses.** A plan with a root-cause step (finding, diagnosing, "dhoondna", "wajah" and similar) must carry 2 or 3 hypotheses, each with the file:line, search or command that checks it and its cost: read (repository code), run (a test, build or script) or live (database, env files, server). A plan whose hypotheses are all live is refused until one can be checked in code. The broker orders them cheapest first and returns that order with the plan.

**Live data last.** In a run that works on a repository, the first server, database or env-file call made while investigating (or before any change) is not run; the reply explains how to trace the code from the component to its data and that the call may be repeated with the code already checked named in its reason. Deploys and checks after a fix are never held back.

**Drift self-check.** While investigating a repository, the run gets a SELF-CHECK message (restate the bug, the file:line evidence for the current path, the cheapest unchecked code path) after 25 calls or 8 minutes without a change, after the same code is read a third time, and when it reaches for live data; at most one every six calls. A change ends the stretch.

**Past bugs.** The code map has a `## Past bugs` section (symptom -> cause, file:line). When a map is loaded at the start of a run, that section comes first with the instruction to check those locations before anything else when the symptom looks alike.

**Regression check.** The recorded run is replayed, reduced to call kinds and times, through the guard in the tests: the first live call (at about 8 minutes) is held back, the first self-check comes within 25 calls, and every later live-data detour meets a self-check within a minute.
