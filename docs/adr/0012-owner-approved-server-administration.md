# 0012: Owner-approved server administration

The owner can let the primary bot administer the whole host. botd stays sandboxed. A separate root service, `zev-rootd`, runs host commands. It listens on a Unix socket that only the botd binary of the bot user can use (peer uid plus `/proc/<pid>/exe` check). The bot's own isolated shell cannot reach the socket.

The owner guard (`server_guard.rs`) is enforced in botd and again in `zev-rootd`. A host command runs without asking only if every part is a known read-only inspection (allowlist) and it does not read secrets. Everything else, including scripts, command substitution, redirects, unknown commands and anything that cannot be proven read-only, shows an approval card with the exact command, the protected systems it touches (the owner's websites from `ZEV_PROTECTED`, the web server, databases, the hosting panel and others), the risk and the reason. The owner's "always allow" settings never apply to these cards and they cannot be remembered. (Changed by ADR 0053.) A denied or expired card runs nothing.

Stop closes the connection and `zev-rootd` kills the command's process group. Every request, refusal and result is appended to a root-only audit log. Owner-provided runbooks (`ZEV_KNOWLEDGE_DIR`) are summarised in the system prompt and readable with the `knowledge` tool; they stay on the server because they contain private details.

The guard is a safety net, not a sandbox: once approved, a command runs as root. The prompt also requires the bot to warn and ask before risky orders, to do only what was asked, and to back up before changing.
