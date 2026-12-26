# 0024: Saving logins to the Vault from chat

Date: 14 Dec 2026. Status: proposed.

## Decision
Bots get `vault_save`: when the owner gives a login or other secret in chat and asks to save it,
the bot stores it in the encrypted Vault (label, optional HTTPS site, username, secret, notes).
`vault_find` and `vault_use` find saved items by label. A secret without a website is never typed
into a page.

Right after a save, the value is removed everywhere it was kept: saved chat messages and cards of
every bot, MEMORY.md, ROLE.md, USER.md, action logs, the conversation hand-off, live run state and
queued prompts, and the running conversation sent to the model (the owner's message, the call's
arguments, narration). Bot replies and memory writes are also cleaned of any saved Vault password.

## Why
- The owner wants to say "save this login" instead of opening Settings.
- A password that stays in chat history, logs or memory is readable by every later model call.

## Guards
- Only a value the owner typed himself in one of his last 200 messages can be saved, so a web page,
  a file or another bot cannot plant a login that later sign-ins would use.
- Values shorter than 4 characters are refused from chat (they would also blank ordinary words when
  scrubbed); Settings > Vault still takes them.
- Results and lookups return label, website and id only, never the username or the secret.

## Limits
- The model sees the value once, in the owner's own message, before it calls `vault_save`.
- A Claude account session that already held the value is not continued (the history changed), and
  it closes with the usual idle timeout.
- Values the model copied into other places (files on its computer, other services) are not traced.
