# UI testing with screenshots

> Read before claiming any UI change works. Run the owner's exact scenario in the real page, take screenshots at mobile and desktop sizes in light and dark themes, compare them with the reference design, and check console errors.

## The rule
A UI fix is done only when you have:
1. run the **exact scenario the owner described** (the same message, clicks and page, for example opening the sidebar and sending "show me the themes") in the real app, not a hand-made HTML copy of a component;
2. taken screenshots of the result;
3. compared each one with the owner's reference with `view_image` and `reference` (the design first, your screenshot second), and fixed every visible difference that matters;
4. reported the screenshot paths, and plainly what you could not verify and why.
Never build a separate static harness to stand in for the app.

## Seeing your branch before it ships (`preview`)
Order: tests and typecheck pass, commit, push, open the pull request; then prove the UI. The PR keeps the work safe if the preview is slow, and the screenshots go into a PR comment afterwards.
1. `preview` with recipe next, `cwd` the app folder (for example /outputs/work/shop/dashboard) and `path` the page (for example /settings). It stops old preview servers, picks free ports, runs `next dev` (it compiles only the pages you open; changes show without a rebuild) behind a stub API, waits until the page answers and returns `url`. `mode` build runs next build then next start and keeps the .next cache; use it only when the bug is build-only.
2. API answers come from fixtures in your computer, never from the live database or services. `stub_misses` lists calls without a fixture: call preview again with `fixtures` ({"GET /themes": [...], "POST /messages": {...}, "GET /sites/*": {...}, an `{"__sse": [events]}` value streams}) or edit /tmp/zev-preview/fixtures.json (read on every request). Server-side fetches to the preview's own hostname work inside your computer; the owner's live hosts are blocked. Say in the report which parts came from fixtures.
3. `browser` open the url, then follow the steps below. `preview` operation stop ends the servers when you are done.
4. Never build or start servers by hand for a preview, never `rm -rf .next`, and never wait with `sleep`: the shell refuses all three. Long builds and test suites run as `job` start, then `job` status with wait.
5. Ten-minute limit: if the page is not on screen within 10 minutes of the first preview attempt, stop UI work and finish with the PR link and "UI not verified" with the exact last error. The runtime enforces this.
6. A full stack that needs the live database cannot run before merge: a second copy on the live database serves real users, so it is not a preview. Flows that need the real backend are checked on the live site after the owner-approved deploy, with the owner's test account, the same scenario and screenshots. If they fail, tell the owner and offer the rollback.

## Matrix (every UI change)
| Size | Viewport |
| --- | --- |
| Small phone | 360 × 800 |
| Phone | 390 × 844 |
| Desktop | 1440 × 900 |
Each in `light` and `dark`. Add tablet (768 × 1024) for layout changes.

## With the trusted browser (live site or a preview URL)
1. `browser` open the page; `snapshot` to get refs.
2. For each size and theme: `viewport` with width and height, `color_scheme` light or dark, then `screenshot`. The image is shown to you and saved under /outputs/screenshots.
3. Look at every screenshot: overflow, clipped or overlapping text, alignment, spacing, contrast, broken images, the state you meant to change.
4. Exercise the flow: click, type, `press` Enter or Escape, `scroll`, then screenshot the result. Test error and empty states too.
5. Reset with `viewport` 1440 × 900 and `color_scheme` dark or light as before.

## With Playwright in the shell (local dev server)
Start the app with `job`, then save this as a script and run it with the page's address:
```python
import sys
from itertools import product
from playwright.sync_api import sync_playwright

url, sizes, themes = sys.argv[1], [(360, 800), (390, 844), (1440, 900)], ("light", "dark")

with sync_playwright() as pw:
    chrome = pw.chromium.launch()
    for (width, height), theme in product(sizes, themes):
        tab = chrome.new_context(viewport=dict(width=width, height=height), color_scheme=theme).new_page()
        problems = []
        tab.on("pageerror", lambda e: problems.append(str(e)))
        tab.on("console", lambda m: problems.append(m.text) if m.type == "error" else None)
        tab.goto(url, wait_until="load")
        tab.wait_for_timeout(800)
        tab.screenshot(path=f"/outputs/screenshots/after-{width}-{theme}.png", full_page=True)
        print(width, theme, problems or "no errors")
        tab.context.close()
    chrome.close()
```
Look at the files with view_image (source `screenshots/<file>.png`). Take "before" screenshots too, so the owner can compare.

## Pass criteria
- No horizontal scroll; nothing hidden under the header, keyboard or bottom bar.
- Matches the reference design when there is one, checked side by side with `view_image` and `reference`.
- No console errors or failed network requests caused by the change.
- Text readable in both themes.
Report the screenshot paths with your result.
