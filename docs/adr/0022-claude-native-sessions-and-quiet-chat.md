# 0022: Claude with native tools in one session, and a chat that stays a chat

Date: 29 Nov 2026. Status: proposed.

## Context
The owner will run ZevBot's bots on a Claude account through the Claude CLI. Until now each model round started a new `claude -p` process with built-in tools off, put the whole history and tool list into one JSON message, and asked for a JSON-schema "proposal" with tool arguments as strings. That threw away what makes Claude strong in Claude Code: native tool use, a prompt cache that grows with the session, its own context handling, streaming, images, and the `xhigh`/`max` effort levels (the old path allowed only up to `high`). Every round paid the process start and re-sent everything, so runs were slower and used the account's limits faster.

The rest was about tone. A good assistant chats like a phone message thread. It acknowledges once, works quietly, answers "how much is left?" with a real status and a clock time, and keeps a conversation going while it works. ZevBot's status was a fixed template with file names. Its busy classifier could queue plain discussion. Some fixed lines ("kaafi waqt ho gaya", a bare "none", "NO_UPDATE" inside reports, repeated routine alerts) reached the chat.

## Decision
1. **Claude session per run (`adapters/claude_session.rs`).** For a Claude account with tools, botd keeps one `claude -p --input-format stream-json` process per run and serves ZevBot's tools to it as an MCP server (`zev`). Claude reaches that server through `zev-mcp`, a byte relay bound into the sandbox, and a Unix socket in the session folder.
   - A Claude tool call becomes an ordinary proposal for the broker. The broker checks it and runs it, and the result answers the MCP call. Claude still executes nothing.
   - Each round sends only what is new. Owner and runtime messages ride on the next tool result, or go in as a new user message when Claude is between turns.
   - Calls the broker drops (for example after a steer) are answered "not run".
   - The session continues only while the history extends what it already sent. Any other history (a summary fold, a model switch, a retry) starts a fresh session from the full history.
   - Sessions close after 20 idle minutes. At most 6 run at once.
   - Built-in tools, settings, plugins and other MCP servers stay off: `--tools ""`, `--setting-sources ""`, `--strict-mcp-config`, and only `mcp__zev` is allowed. `--safe-mode` is dropped here because it also disables `--mcp-config`. The sandbox is unchanged apart from the session folder and the relay.
   - Images reach Claude in session mode.
   - Effort levels come from the CLI's model list, so `xhigh` and `max` are allowed.
   - `ZEV_CLAUDE_SESSION=off` restores the old path.
2. **Quick replies on Haiku.** Busy replies and status use `ZEV_FAST_MODEL`, or Haiku on the same Claude account, so a status question never waits on the big model.
3. **Busy messages are answered, not queued.**
   - The classifier decides first; the keyword shortcut is only its fallback.
   - Questions, ideas and planning get a full reply while the task keeps running.
   - Queue is only for a clear order for separate new work. When unsure, ZevBot asks.
4. **Status like a teammate.**
   - The facts template gains a clock-time estimate ("taqreeban 3:40 PM tak") and estimates up to 4 hours instead of capping at 60 minutes.
   - The fast model rewrites it as two or three plain sentences: no file names, and no numbers the facts do not hold. This is on by default (`ZEV_STATUS_POLISH=off` keeps the template).
5. **Quiet chat.**
   - The long-run notice goes to the activity line only.
   - "NO_UPDATE" markers are removed from reports, and bare "none" replies are not posted.
   - Routines are told not to repeat what an earlier message already reported.
   - A routine run itself never shows in the chat. Only what it found does, as the Bot's own message.
   - Server restart notices are in the owner's language.
6. **New mail without a routine (`mailwatch.rs`).**
   - Every minute botd lists the newest inbox mail through the Gmail connection; no model is involved.
   - Only when there is new mail does one quick model call read the mail Bot's role and memory and decide what to tell. The mail Bot is `ZEV_MAIL_BOT`, else the Bot with a Gmail routine, else the primary Bot.
   - The owner's rule is saved as an "Email rule:" memory line, for example every email, only Facebook, or only urgent mail. Without a rule, only mail that needs the owner is reported.
   - Matching mail becomes one short message; nothing else is posted.
   - Mail already in the inbox when watching starts is not announced.

## Consequences
Claude bots get native tool use, a lasting cache and full effort while the broker stays the only executor. A session dies with its process: retries and restarts fall back to a fresh session with the history as text. Status replies cost one small Haiku call. Verified with a stand-in CLI (tests in `claude_session.rs`). A live run with a signed-in Claude account is still to be checked after deploy.
