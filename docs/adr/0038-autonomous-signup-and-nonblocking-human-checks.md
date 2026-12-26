# 0038: Autonomous signup passwords, browser Gmail fallback, and non-blocking human checks

Date: 19 Dec 2026. Status: accepted.

## Context
A 30-directory signup run stalled in three places. The browser refused to type into
`input[type=password]`, so the bot called `request_login` and asked the owner for a password
for an account that did not exist yet. The Gmail connector returned "authorization expired"
even though Gmail was already signed in inside the bot's browser. A Cloudflare "verify you
are human" page stopped the whole batch.

## Decision
- **`vault_signup`.** When the owner asked the bot to create an account, the broker generates
  a 20–24 character password (upper, lower, digit, symbol), fills every visible password and
  confirm-password field with the native value setter plus input/change events, and saves the
  login in the encrypted Vault. The password is never returned to the model, chat, or action
  logs. Submit is off by default so TOS boxes and the site's own button can be finished first.
- **Existing logins stay on the old path.** `request_login` and `vault_use` still fill saved
  or owner-entered credentials. The login filler now types every visible password field and
  clicks a visible submit button when the page has one.
- **Password-field errors** name both paths: `request_login` for an existing account,
  `vault_signup` for a new signup.
- **Gmail.** If the Gmail tool fails because Gmail is disconnected or authorization expired,
  the error tells the bot to open `https://mail.google.com` in its own browser when that
  inbox is already signed in.
- **Human checks.** The bot tries a simple checkbox or press-and-hold first. If it cannot
  pass Cloudflare, Turnstile, "verify you are human", or a CAPTCHA, it tells the owner the
  site and exact URL with `handoff`. `wait: false` posts the screen card and returns at once
  so remaining sites continue. That card stays open and does not mark the run as waiting.
  The bot waits only when nothing else is left.

## Consequences
New-account signups no longer need a Secure login card. Captcha pages in a batch are reported
without aborting the rest of the work. CAPTCHA solving, fingerprint hiding, and automation
stealth stay out of scope.
