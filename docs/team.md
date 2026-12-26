# Bots, teams and skills

## Ready-made bots

**New bot** offers these. Each comes with a role, skills and a job; it uses the AI model, websites and accounts you connect.

| Bot | Job |
| --- | --- |
| Writer | Researches and writes articles, makes their images, saves them to your website |
| Video Editor | Scripts, voiceover, captions, screen recordings and finished videos |
| Social Manager | Captions, schedules and posts for your social accounts |
| Researcher | Finds and checks facts and writes them up with sources |
| Inbox Assistant | Watches Gmail, sorts mail and drafts answers |

They live in `templates/bots/` and `templates/skills/`. To add one, write the two files and list it in `server/src/templates.rs`.

## Share a bot

A bot's **Settings → Export as a file** saves its name, look, role, skills and routines. **New bot → Import a bot file** makes a bot from that file. Memory, chats, logins and tokens are never in it. Imported routines start switched off. Read a file from somebody else before you use it: its role and skills are instructions your bot will follow.

```json
{
  "format": "zevbot.bot",
  "version": 1,
  "name": "Writer",
  "color": "#4f7cff",
  "shape": "orb",
  "role": "You write articles...",
  "skills": [{"name": "seo-article-writer", "text": "# ..."}],
  "routines": [{"name": "Weekly ideas", "cron": "0 9 * * 1", "instruction": "..."}]
}
```

## Where things are kept

- `DATA_DIR/bots/<id>/ROLE.md`: the bot's role, shown in its instructions.
- `DATA_DIR/bots/<id>/MEMORY.md`: what it has learned.
- `DATA_DIR/bots/<id>/skills/<name>.md`: its own skills.
- `$ZEV_KNOWLEDGE_DIR/skills/<name>.md`: skills for the whole team. A file here replaces the shipped skill of the same name.
- `$ZEV_KNOWLEDGE_DIR/<name>.md`: your runbooks.

A skill starts with a `#` title and a `> summary` line. The bot sees the summary and reads the whole file when the work needs it.

## Team settings

`DATA_DIR/team.json` is optional. Every new bot joins the team by itself. This file only orders the members and says what they share. A bot listed under `private` stays outside.

```json
{
  "members": ["<bot id>", "<bot id>"],
  "shared_browser": "<bot id>",
  "skills": {"<bot id>": ["content-quality", "seo-article-writer"]},
  "sites": ["shop.example"]
}
```

- Teammates use one browser profile and screen, one at a time, so you sign in once for all.
- Search Console in the browser is limited to `sites`, besides the connected websites.
- `ask_bot` hands work to a teammate. A bot cannot ask itself or ask back the bot that asked it, and there are at most 30 asks per hour.
- A routine that answers exactly `NO_UPDATE` shows nothing in the chat.
