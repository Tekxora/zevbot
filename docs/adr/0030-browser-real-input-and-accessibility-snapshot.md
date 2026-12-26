# 0030: The browser tool uses real input and agent-browser's accessibility snapshot

Date: 17 Dec 2026. Status: proposed (prototype).

## Context
The broker's `browser` tool used its own page script: a snapshot of `a, button, input,
textarea, select, [role=button]` (first 150, visible only), a script `click()` and a script that
sets `value`. Bots could not see or use rich post editors (contenteditable), elements in shadow
DOM or iframes, hidden file inputs behind "Select files" buttons, checkboxes, menus or tabs
with ARIA roles, and dropdowns. Script clicks ignore covering banners and some sites ignore
them. There was no wait, back, hover, select or dialog handling, and every action needed a
second call to see its result.

## Decision
- `snapshot` returns agent-browser's compact accessibility tree with its refs (`e12`). Sign-in
  codes and tokens in the page address are redacted and the read is bounded.
- click, type, select, check, hover, drag and press go through agent-browser (CDP input:
  trusted events, scrolled into view, refused with a reason when the target is hidden, disabled
  or covered). type falls back to focus plus text insertion for rich editors; keyboard types
  real keystrokes into the focused element.
- New operations: dblclick, keyboard, select, check, uncheck, hover, drag, wait (ms, text,
  url), back, forward, reload, close_tab, dialog_accept, dialog_dismiss.
- Every action that can change the page returns the page's controls, so the bot sees the
  result without another call.
- upload without a ref uses the page's file input, also a hidden one.
- Kept: password fields only through `request_login`, http(s)-only `open`, no browser-internal
  or file links, typed text sent on stdin, the Vault redaction of all output, owner approvals.
- Not in scope: hiding automation, fingerprint changes or CAPTCHA solving. Those break platform
  rules and put the owner's accounts at risk; CAPTCHAs and 2FA stay a handoff.
