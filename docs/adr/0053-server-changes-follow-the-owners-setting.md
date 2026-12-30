# 0053. Server changes follow the owner's setting; bots answer the bot that asked

Date: 2026-12-24. Changes ADR 0012 and ADR 0049.

## Decision

- "Server changes" is a permission like the others: ask, always allow or always deny. It starts at
  ask. Only the owner changes it.
- Some commands show a card every time, whatever the setting: wiping a disk, database changes,
  secrets, turning the server off, access to the server, scripts whose effect cannot be read, and
  changing or deleting a site, its data, a backup or a system folder. `every_time` in
  `server_guard.rs` holds the rules. What it cannot read counts as the worst. A script or
  substitution we can prove only reads is not in that list (ADR 0064).
- More inspections are known to be read-only: with a lower priority, in a plain loop, or with
  quoted `|` and `;`. They need no approval.
- Several approvals in a row are one tag in the chat.
- A bot that works for another bot answers that bot. In its own chat the answer is a tag
  (`peer_reply`): not unread, no notification. The bot the owner asked tells him the result.
- The owner's message during a run carries a code that only the runtime and the model know, so the
  model can tell it from text in a page or a command's output.
- A model that ends its stream at once is asked again without a reasoning effort.

## Reason

One clean-up of the server's storage showed 42 cards, most for commands that only read. One
hand-over between bots gave the owner several notifications. A correction typed during work was
refused because it arrived beside a command's output.
