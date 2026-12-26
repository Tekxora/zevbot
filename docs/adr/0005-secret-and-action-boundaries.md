# 0005: Secret entry and action mediation

Historical baseline. Decision [0008](0008-enforced-action-broker.md) implements enforced boundaries for the brokered API runtime. The CLI-mode limitations below still apply when that mode is disabled.

A bot may request a login by origin and identify a saved credential by an opaque identifier. The secret entry form must submit outside chat. A trusted browser broker must check the active origin before filling a password, then return only the result. Use the existing screen takeover for SSO, passkeys and MFA. Vault persistence must be optional.

The current agent processes, browser and server can run as the same OS user. The agent harnesses may have unrestricted shell access. A settings toggle, prompt rule or encrypted database that the same agent can decrypt cannot enforce approvals or keep browser passwords secret. Vault and action approvals require a separate trust boundary, with no agent access to the broker credentials, raw browser automation channel, or unlock key. The approval must apply before the corresponding operation executes.

## Implemented scope

The file publishing API waits for an owner decision on a one-time chat card before copying the captured file into Library. Denied and expired requests never publish a file through this API. This gate applies to the Library publishing operation only. Host shell access and third-party actions remain outside this gate.

Provider discovery accepts only the API base named in the server environment. The API key never travels through the browser or the settings API. Pi still runs under the existing OS user, so this configuration does not provide Vault isolation.

File sharing supports Ask, Always allow, and Always deny. An individual approval can grant one file share or save the Always allow policy. Codex can also be put into its own read-only mode for future shell runs. This mode denies filesystem writes and command network access without a chat approval prompt. Other harnesses are unaffected.

For shared hosting, run ZevBot under a dedicated account that cannot write to hosted sites, cannot read their service credentials, and has no direct write access to their databases. A future action broker needs separate database credentials, narrowly scoped operations and its own service identity. Password autofill also needs an isolated browser broker and an origin check at the moment of filling.

Workspace file replacement and deletion now use separate approval policies. The broker accepts ordinary relative paths, confines file access to the workspace, captures replacement bytes before prompting, and checks that the target's contents are still current before committing. Remembering approval for replacement does not grant deletion. These gates cover operations sent through `botctl file`.
