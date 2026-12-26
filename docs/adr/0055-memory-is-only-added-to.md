# 0055: Memory is only added to, and the owner's word comes from the database

Status: accepted (2026-12-24)

## Context
A bot's memory held 16,000 bytes and could only be saved as a whole. A full memory made one bot tell another that the owner had allowed shortening it. He had asked for the opposite: more room.

## Decision
- Memory holds 100,000 bytes. The `memory` tool adds lines or replaces one passage; replacing everything is for a clean-up the owner asked for.
- The version before every change is kept in the bot's `memory-history` (the last 40). Vault secrets are scrubbed there too.
- In work that a teammate asked for, a change that removes or rewords an old line is refused by the runtime.
- Every message between bots carries the owner's own recent words from the asker's chat, added by the runtime. A claim that he allowed something counts only when his words show it.
- A model session is not continued when an answer was given outside of it; it begins again with the whole chat, so an old request is never answered twice.

## Consequences
- The whole memory is part of every prompt, so a very long one costs more tokens on each cold start.
