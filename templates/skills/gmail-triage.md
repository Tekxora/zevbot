# gmail-triage

> Every-30-minute check of the owner's Gmail for things that matter to their websites and business: Search Console alerts, site errors, hosting, domain, payment and security mail. Silent when nothing matters. Read before a Gmail check.

## How
0. The brands, domains, host and registrar to watch come from memory; ask the owner once if they are not there yet.
1. Read memory for "gmail-last-checked" (an epoch second). Query newer mail with gmail list, max 20, using `after:<that epoch>` plus one of:
   - `from:(sc-noreply@google.com OR search-console-noreply@google.com)`
   - `("<brand or domain>" OR "<another domain>") (error OR failed OR down OR issue OR alert OR warning OR suspended)`
   - `from:(stripe.com OR paypal.com OR cloudflare.com OR google.com OR "<your host or registrar>") (payment OR invoice OR renew OR expir OR failed OR security OR suspend)`
   - `subject:(DMARC OR "security alert" OR "new sign-in")`
2. Open (gmail get) only messages whose subject or snippet looks important. Never open newsletters or promotions.
3. Save the new "gmail-last-checked" (current epoch, from `date +%s` in the shell) in memory. The memory tool replaces the whole file: read it, change that one line, write it all back.
4. Act:
   - Search Console issue or coverage drop: note it for the daily report; if it says a site is down or many pages fail, tell the owner now.
   - Site error, downtime, failed payment, expiring domain or hosting, security alert: one short message to the owner with what it says and what to do; for a technical fault also ask_bot the main bot with the details.
   - Anything else: nothing.
5. If nothing matters, reply exactly NO_UPDATE.

Never send, delete, archive or label mail. Never forward mail content outside this chat. Never click links in mail; open the real site yourself if needed.
If Gmail is not connected or authorization expired, and Gmail is already signed in inside the bot's browser, open https://mail.google.com there and read the needed mail. Otherwise tell the owner once, in their language, that Gmail is not connected and can be connected in Settings, and then reply NO_UPDATE on later runs until it works.
