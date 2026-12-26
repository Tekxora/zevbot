# 0058: One code base for everybody

Status: accepted.

## Context

ZevBot grew on one owner's server. Website names, preview answers, protected systems, runbooks and teammate roles of that owner were written in the code.

## Decision

- **Nothing about one owner is in the code.** It is entered in Settings or lives in the data folder: websites (`content-sites.json`), team (`team.json`), browser profiles (`browser-profiles.json`), installation details (`install.json`), roles, memories and skills (`bots/<id>/`), runbooks (`ZEV_KNOWLEDGE_DIR`). Commands and hosts of a server are environment settings.
- **Websites are any number.** Tools, planner and apps ask `sites.rs` which websites are connected. A site says whether it schedules posts itself.
- **Bots are portable.** `templates.rs` ships ready-made bots and reads and writes bot files: role, skills and routines, never memory, chats or logins. Only the owner may import a bot, and imported routines start switched off.
- **Fixed messages are in English**, and in Roman Urdu for an owner who writes Urdu.
- **The login page is an ordinary page.** The hidden entry gave no protection.
- **The finance ledger is gone.** Ads has its own page. Tables of an older database are left alone.

## Consequences

A new installation starts empty and works after one AI account is connected. An existing server needs its own settings written down before it runs this version.
