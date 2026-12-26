# 0008: Enforced action and secret broker

Enable `ZEV_ENFORCE_ACTIONS=on` to use the Rust tool runtime with the configured OpenAI-compatible provider. It uses the existing provider endpoint/key and model catalog. Model messages propose tool calls; they cannot execute server code. Existing conversations and per-bot browser profiles remain attached to the same bot. In this mode unsupported CLI-only models fail closed rather than falling back to unrestricted harness tools.

## Command boundary

Linux Bubblewrap creates separate user, PID, network, IPC and mount namespaces for every approved command. The environment is cleared. Only system/runtime files, a read-only project workspace and per-bot writable scratch output are mounted. The broker data directory, credentials, browser profiles, desktop sockets and host process tree are absent. Permanent project writes/deletes use separate captured-content approval gates, including a stale-content check, even if command permission is set to allow. Scratch output is not a project deployment directory.

Commands have no direct network access. A narrow HTTP proxy bridge connects to the broker's Unix socket. The broker resolves and pins public IPv4 destinations on ports 80/443; loopback, private, link-local, shared-address and multicast destinations are rejected. This also prevents connecting to host databases, the application API or browser debugging ports. Proxy-aware clients can use approved public network commands. Raw sockets and clients that ignore proxy configuration do not receive network access.

## Accounts and databases

GitHub and Composio credentials remain in the trusted broker. Connected app calls pass through their own owner approval gate. SQL uses only a server-configured database account, separate SQL approval, disabled local file loading and disabled interactive client commands. No account or permission for other hosted sites is implicitly granted. Owner-only settings can ask, allow or deny each category. Approval cards expire; denial and replay never grant an allow policy. A shell command cannot bypass the file or database gates through host sockets.

## Vault and browser

Vault credentials use AES-256-GCM, a random nonce per entry, and authenticated metadata binding the record identifier, title and exact HTTPS origin. A private master key stays outside the agent-visible filesystem. HTTP endpoints never return decrypted credentials. Owner forms post outside chat and optionally save the login. Filling checks the current origin and assigns native input values atomically in one browser document task. Filled fields are not equivalent to verified sign-in.

The browser tool exposes a bounded visible-page snapshot and opaque element references, not arbitrary JavaScript, DevTools, cookies, clipboard reads or profile files. Password input values are excluded. Known passwords are scrubbed from tool results as an additional defense, not as the isolation boundary. SSO, MFA and unusual forms use owner screen takeover. Recordings are delivered to the owner's private Received Library and are not mounted into command sandboxes or accessible through model file tools; uploaded Sent files remain available as inputs.

## Trust and operating limits

The kernel, Bubblewrap, application binary, broker dependencies, administrator and credential destination website remain trusted. An authorized website necessarily receives its login, and a site may expose data after sign-in. This is not a claim that a malicious destination cannot disclose information it receives. Always allow authorizes its entire labeled category. Keep this off for sensitive actions. Existing browser sessions are not revoked by deleting a saved Vault item; sign out of the website to revoke them.

The service requires owner authentication and `ZEV_OWNER_ORIGIN` in enforced mode. The trusted browser also uses public-only egress, with the owner's console hostname blocked, so remote browser pages cannot operate the approval console. Unsupported isolation primitives or operations fail rather than silently running on the host. The hardened runtime is Linux-specific. Model API compatibility is required; native CLI authentication and tool execution are not silently emulated.

References: [Bubblewrap options](https://github.com/containers/bubblewrap/blob/main/bwrap.xml), [systemd execution isolation](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html), [MySQL client command restrictions](https://dev.mysql.com/doc/refman/8.0/en/mysql-commands.html).
