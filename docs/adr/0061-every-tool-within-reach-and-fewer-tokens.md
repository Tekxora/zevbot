# 0061: Every tool within reach, and fewer tokens

Status: accepted.

## Decision

- **Every bot can reach every tool.** A bot starts with the tools of its work and loads the other packs with `enable_tools`. Its instructions say so, and a test checks each kind of bot. A call to a tool of a pack that is not loaded is carried out, not refused.
- **A profile for coding bots.** A bot named Coder, Dev, Engineer and the like starts without the media and marketing tools, which were most of what it sent with each request. It may propose server commands where server administration is on; those still ask the owner.
- **No tool is larger than 3900 bytes.** Antigravity leaves out larger ones without saying so: `browser`, `video_assemble` and `planner` were missing there. A test measures all of them.
- **Side calls use a small model of the same account**: Haiku on Claude, a low Gemini on Antigravity. Helpers that only read code use it too, and fall back to the bot's model.
- **Keys saved in Settings count everywhere.** GitHub and the clean-up of dictation used to look only at the environment, or only at a connected API model.

## Consequences

Loading a pack changes the tool list, so the model reads the conversation once more in full. That is rarer and cheaper than sending all tools every time.
