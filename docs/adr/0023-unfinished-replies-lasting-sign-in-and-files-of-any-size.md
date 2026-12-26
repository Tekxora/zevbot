# 0023: Unfinished replies, a sign-in that lasts, and files of any size

Date: 14 Dec 2026. Status: proposed.

## Context
A video the owner asked for was never made. The Video Editor's replies hit the 8,192-token output limit, and the broker took a reply with no tool call as the final answer and ticked the plan done. The owner was told the work was going on after the bot had stopped, and a status question ("ruko, video ka kya bana?") stopped a working run.

The owner had to sign in again almost every time he opened ZevBot. Sessions lasted eight hours with no renewal, the SameSite=Strict cookie was not sent when ZevBot was opened from a link or another app, and a 65th sign-in cleared every session.

Files were capped at 8 MiB both ways, read whole into memory.

## Decision
1. **A cut-off reply is never final.** When the provider reports `length`/`max_tokens`, the broker throws the partial text away, doubles the output cap (up to `ZEV_MAX_OUTPUT_TOKENS`, default 32,768, at most 131,072) and asks for the rest in smaller parts. After three cut-offs in a row the run ends with a plain error and the plan stays open. A provider that refuses the larger cap falls back to 8,192 once and stays there. A tool call whose arguments arrived cut off gets an error result instead of running.
2. **A question is not a stop.** A message ending in `?` never stops a run.
3. **Live teammate state.** Each teammate line in ZevBot's prompt says whether it is working now, idle, or idle after an error, so ZevBot does not report work that has stopped.
4. **Sessions last.** A session lasts `ZEV_SESSION_DAYS` (default 30, 1 to 180) and is extended at most once a day while the browser is used. The session cookie is SameSite=Lax; every cookie-authenticated change still needs the exact same Origin, so Lax adds no cross-site request risk. Past 64 sessions the unfinished sign-ins and then the oldest sessions are dropped, not all of them. The hidden sign-in page, the password and the second factor are unchanged. This supersedes the session length and SameSite parts of ADR 0009.
5. **Files of any size.** Uploads stream to a temporary file and are renamed into the Library. The web app uploads in 4 MiB pieces to `/files/chunks`; a piece at the wrong offset gets 409 with the stored size, so a dropped connection resumes. Downloads stream in 256 KiB pieces and answer Range requests (resume, video seeking). `share_file` and `publish` copy files in pieces through a symlink-safe open. Library files can be deleted, and unfinished uploads are removed after 48 hours. File reads that go into the model's context keep their 8 MiB limit.
6. **Logs.** botd writes run start, finish (with duration), run errors and cut-offs to stderr, so the service journal shows what happened.

## Consequences
- The web server in front of ZevBot must let 4 MiB request bodies through and stop buffering file requests, and long transfers need longer proxy timeouts. That is a server setting, outside this repository.
- Large files use disk. The owner deletes them from the Library; nothing deletes finished files automatically.
- Longer replies cost more output tokens when a reply would have been cut off.
