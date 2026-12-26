# Private owner login

Set `ZEV_OWNER_LOGIN=on`, `ZEV_OWNER_ORIGIN=https://<console-host>`, `AUTH_USERNAME` and an initial `AUTH_PASSWORD` in the private service environment. `AUTH_EMAIL` is optional. Credentials initialize once in `DATA_DIR/owner.json`; later changes are made in Settings → Account & security. Keep the data directory private and outside the model filesystem. Back it up with its encrypted Vault key.

The public page shows only the login form, with the username or email and the password. Everything else needs a session.

On first login, scan the Settings QR code in Google Authenticator and verify a code. Save the one-time recovery codes privately. Access remains restricted to enrollment until a code is confirmed. Subsequent login requires password then an unused Authenticator or recovery code. Password/username/email changes require the current password and a fresh Authenticator code, and log out all sessions. Wait for the next code if the current code was already used. Replacing the Authenticator also requires current password and current code. Recovery codes are not accepted to change credentials.

Use an HTTPS reverse proxy with no Basic-auth fallback. Protect screen routes, including WebSockets, using an internal auth subrequest:

```nginx
location = /_owner_check {
    internal;
    proxy_pass http://127.0.0.1:<app-port>/api/auth/check;
    proxy_pass_request_body off;
    proxy_set_header Content-Length "";
    proxy_set_header Cookie $http_cookie;
    proxy_set_header Authorization "";
}
# Inside the existing screen location:
# auth_request /_owner_check;
```

Forward the owner's real IP from the trusted proxy, overwriting client headers, for rate limiting. Bind application and screen listeners to loopback. Disable access logs on OAuth callbacks and authentication routes so authorization codes are not logged. Keep noindex and robots restrictions enabled.

If the authenticator is lost, use an unused recovery code to log in. If no recovery code is available, a trusted administrator must recover the private account offline. There is no public password reset or factor-bypass endpoint. Changing the bootstrap environment password does not reset an initialized account.

## Direct Gmail

In Google Cloud, enable Gmail API and create an OAuth **Web application** client. Add the exact redirect URI shown in Apps → Gmail, configure the consent audience and add your account as a test user if needed. Enter the client ID and secret in ZevBot's secure Gmail form, optionally allow sending, and click Connect Google. Complete Google's consent yourself. ZevBot verifies the mailbox before marking it connected. For a personal OAuth app in testing, Google may expire refresh access after seven days; reconnect or change the app's publishing status as appropriate.

Search/read and optional sends use connected-app permissions. Disconnect removes local tokens and requests Google revocation; if Google cannot confirm revocation, remove the app from your Google Account permissions. Connecting Gmail does not grant shell tools access to Google tokens.
