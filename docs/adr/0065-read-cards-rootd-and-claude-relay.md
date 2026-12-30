# 0065. Read cards, matching root executor, and a Claude relay for sandbox tests

Date: 2026-12-30. Changes ADR 0012, ADR 0053 and ADR 0064.

## Decision

- A host command is a secret read only when it opens a secret file or searches a
  credential folder such as `/etc` or `/root`. A `grep` pattern or a `sed`
  redaction may name `token`, `password` or `.env`. That text alone does not
  raise a card. Reading `.env`, SSH keys, `token.json` or another credential
  store still asks, even when server changes are always allowed.
- A proven read may use a folder assignment such as `D=/work/skills-test`,
  `sed` that prints or substitutes to stdout, `ls .`, and `xargs` into a
  read-only tool. `sed -i`, writes, deletes and `xargs rm` still ask.
- Output of a broad recursive search has secret values replaced with `***`
  before the bot sees it. Names stay visible.
- A card for a read says "Allow this server read?". An expired card tells the
  bot the card expired and to continue other safe work. It does not say the
  owner denied the command. A proven host read, such as a search for finished
  videos, is not treated as a live-data detour in a code task. A database query
  still is.
- `botd` and `zev-rootd` share a guard id. If `botd` classed a command as a
  read and an older `zev-rootd` refuses it, the bot is told to rebuild and
  restart `zev-rootd`. Updates install both binaries and restart the root
  executor when that service is already running.
- Sandboxed skill tests may use the owner's Claude account through a local
  relay. The login stays in `botd`. The sandbox gets a short-lived run token
  and `ANTHROPIC_BASE_URL=http://127.0.0.1:18081`. The relay forwards only
  Anthropic message calls, limits requests, and writes an audit log without
  secrets. The relay is off unless the shell or job call sets `claudeRelay`.

## Reason

On 30 Dec the bot raised seven cards for commands that only read, then stalled.
Six cards came from matching secret words anywhere in the command text. An old
`zev-rootd` also refused a read the new `botd` allowed. Skill tests in the
sandbox could not use Claude without putting the login inside the sandbox.
