# ZevBot skills

Checklists ZevBot reads before a kind of work. Each skill's first quoted paragraph is its summary in ZevBot's instructions; ZevBot reads the whole file with the `knowledge` tool. The files are built into the server binary, so a change ships with a normal deploy.

Skills of the ready-made bots are in `templates/skills/`.

Add a skill: write `<name>.md` (lowercase, digits and dashes) with a `#` title and a `> summary` paragraph, add it to `SKILLS` in `server/src/skills.rs`.
