# Debugging

> Read when something is broken: a bug, a failing test, a build error, a strange result. Look in the code first, prove the cause, then make one fix with a test that would have caught it.

**You may change code once you can say what is wrong and show it.** Until then you are looking, not fixing.

## 0. Where to look, cheapest first
1. The code map's `## Past bugs`. The same screen or kind of failure often has the same cause.
2. The code behind the symptom. For a UI bug, start at the component on screen and walk back: what decides that it shows, which field it reads, who writes that field. `edit` search with context and one batched view do most of this; `investigate` follows several paths at once.
3. Names that no longer match: a status written as "complete" and read as "done", a renamed field, a missing CSS class.
4. Live data, env files, the database and the server come last. Each call costs the owner time or an approval, so use them only when the code shows that the answer depends on data you cannot see, and say what you checked before.

## 1. See it fail
- Read the full message and the log lines around it: file, line, code.
- Find the exact steps or command that make it fail each time. If it fails only sometimes, collect more cases before you guess.
- Ask what is different: the last commits, a dependency, a setting, the theme, the screen size, live against local.
- When a request passes through several parts, look once at what enters and leaves each part. The first wrong value tells you which part to open. Browser console, network answers and server logs show most of it.

## 2. Name the cause
- Put 2 or 3 possible causes in the plan (`hypotheses`: the claim, the file:line or command that checks it, cost read/run/live). Check the cheapest first and stop when the evidence settles it.
- A place in the project where the same thing works is the best reference. Go through the differences one by one.
- Change one thing per test. When a guess is wrong, undo its change before you try the next.
- If you do not understand a part, say so and read up on it.

## 3. Fix it once
- Fix the place where the wrong value is made, not the place where it hurts.
- First a test that fails because of the bug, then the fix, then the whole suite. For UI, a screenshot of the original steps.
- Keep unrelated changes out of the diff.
- When a third fix does not hold, stop and tell the owner what you know: the design itself is probably the problem.

## Stop when you notice
You are changing several things at once, writing "probably", skipping the test, opening the same file again, or reading live data for a bug you have not followed through the code. When the run sends a SELF-CHECK, answer it in a few lines before the next call.
