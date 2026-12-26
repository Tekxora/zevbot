# The bots' computer

On Linux every bot can have a screen with a real browser. You watch it in the app and can take the mouse at any time.

## Install

Ubuntu 24.04 or newer, on x86_64:

```sh
sudo deploy/install-computer.sh <user that runs botd>
```

Then do the two things it prints at the end. It takes a few minutes, because the live view is built on your server. Run it again later to update.

It also adds 4 GB of swap and `earlyoom`. When memory runs out, that ends a browser and not your server.

## What does what

| Part | Program |
| --- | --- |
| Screen | Xvfb and Openbox, one per bot, started when the bot needs it (`server/src/screen.rs`) |
| Browser | Chrome, driven by [agent-browser](https://github.com/vercel-labs/agent-browser) |
| Desktop apps | [agent-desktop](https://github.com/vercel-labs/agent-desktop) |
| Live view | [voxl](https://github.com/tembo/voxl) |
| Documents | Python, LibreOffice, pandoc, poppler |
| Web pages as text | `webread`, from `deploy/runtime-bin` |

An idle screen closes after `SCREEN_IDLE_MINUTES`. At most `MAX_SCREENS` are open; when one more is needed, the idle one that was used longest ago closes.

**Room.** Plan 0.5 to 1 GB of memory for each open browser, and one processor core for each busy screen you watch. Three screens fit on 2 cores and 8 GB.

## Signing in

- A bot's browser remembers its sign-ins, in `DATA_DIR/bots/<id>/browser`. Teammates can [share one browser](team.md).
- Passwords come from the Vault. ZevBot types them itself, only on the exact site they were saved for, and the AI model never sees them. When none is saved, you get a private form.
- When you ask for a new account somewhere, ZevBot makes up the password and keeps it in the Vault.
- For a code on your phone or a human check, the bot gives you its screen: **Open screen**, do that step, then **Done**. If other work is left, it goes on with that meanwhile.

Google does not accept sign-ins from test builds of Chrome. ZevBot therefore uses the normal Google Chrome where it is installed. `ZEV_BROWSER_EXECUTABLE` names another browser, or `bundled` for agent-browser's own.

## The web server

The live view needs its own route. Screen number *n* is on port `6800 + SCREEN_BASE + n`, so 6901, 6902 and so on. For Caddy:

```
@screen path_regexp port ^/screen/(69\d\d)/
handle @screen {
	uri strip_prefix /screen/{re.port.1}
	reverse_proxy 127.0.0.1:{re.port.1}
}
```

Each address carries a token that voxl checks. With the owner login on, also send these requests through `/api/auth/check`, as [Login and security](auth.md) shows.

## Limits

A screen is a place to work and not a wall between bots: they share one Linux user. `ZEV_ENFORCE_ACTIONS=on` runs each bot's commands in a box of its own.
