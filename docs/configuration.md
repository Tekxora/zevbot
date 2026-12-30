# Configuration

Most things are set in the app under **Settings**: AI models, websites, social accounts, API keys, media, appearance and security. The rest is environment settings and a few optional files.

## Environment

[.env.example](../.env.example) lists the common settings with their defaults. These are the others.

| Setting | Meaning |
| --- | --- |
| `ZEV_ENFORCE_ACTIONS` | `on` sends every action of a bot through the broker, which checks it and asks for approval where needed. Recommended. |
| `ZEV_OWNER_ORIGIN` | The https address of your ZevBot. Needed for login and for connecting accounts. |
| `ZEV_SESSION_DAYS` | Days a signed-in browser stays signed in without use. |
| `ZEV_VOICE_LANGUAGES` | Languages you dictate in, such as `en-US,es-ES`. Empty detects them. For Urdu use `hi-IN,en-IN`. |
| `ZEV_WHISPER_PYTHON` | Python with faster-whisper, for dictation without a cloud key. |
| `ZEV_BROWSER_EXECUTABLE` | Another Chrome for the bots; `bundled` uses agent-browser's own. |
| `ZEV_GEMINI_LIVE_MODEL` | Another Gemini Live model for dictation. |
| `ZEV_ANTIGRAVITY_BIN` | Google Antigravity's program, when `agy` is not on the service's `PATH`. |
| `ZEV_REPOSITORY` | `owner/name` on GitHub where updates come from. Usually the one in `server/Cargo.toml`. |
| `ZEV_SOURCE_DIR` | The Git copy ZevBot was built from, when `botd` runs from another folder. |
| `ZEV_UPDATE_CHECK` | `off` never asks GitHub for new versions. |
| `ZEV_SHOW_PRODUCTS` | `off` leaves the maker's other products out of the profile menu. |
| `ZEV_STRONG_MODEL` | `connection/model` used for the hard rounds of a task. |

## Server administration

Off by default. With `ZEV_SERVER_ADMIN=on` and `zev-rootd` running, a bot can ask to run commands on the server. Read [ADR 0012](adr/0012-owner-approved-server-administration.md) first.

| Setting | Meaning |
| --- | --- |
| `ZEV_ROOT_CLIENT_USER`, `ZEV_ROOT_CLIENT_EXE` | The user and the path of `botd`. `zev-rootd` answers nobody else. |
| `ZEV_DEPLOY_COMMAND` | Name of your deploy script. It is treated as a change to a live website. |
| `ZEV_SWITCH_COMMAND` | Name of the script that switches or rolls back the live version. |
| `ZEV_PROTECTED` | Your systems, named on approval cards: `shop=My Shop,blog=My Blog`. |

Set the last three for both `botd` and `zev-rootd`. Update and restart both programs together ([ADR 0065](adr/0065-read-cards-rootd-and-claude-relay.md)).

## Claude relay for sandbox tests

Off unless a shell or job call sets `claudeRelay`. The sandbox then reaches a local relay. The owner's Claude login stays in `botd`. The relay allows only Anthropic message calls, limits how many requests a test may send, and writes `claude-relay.log` in the data folder without secrets. No extra setting is required.

## Files in the data folder

All are optional and private. Back up the whole folder.

| File | What it holds | Set in the app |
| --- | --- | --- |
| `content-sites.json` | Connected websites ([Content API](content-api.md)) | Settings → Websites |
| `team.json` | Team order and what teammates share ([Bots and teams](team.md)) | no |
| `browser-profiles.json` | Browser profiles | Settings |
| `install.json` | Details of this installation, below | no |

`install.json`:

```json
{
  "vocabulary": ["Names dictation should know"],
  "keepComputers": ["<id of a bot that renders for hours>"],
  "liveHosts": ["api.shop.example"],
  "previews": [
    {
      "repository": "you/shop",
      "fixtures": {"GET /me": {"user": {"id": "preview"}}},
      "cookies": "session=preview",
      "note": "Run the preview in /outputs/work/shop/dashboard."
    }
  ]
}
```

`liveHosts` are never reached from a preview. The hosts of connected websites are always blocked there.
