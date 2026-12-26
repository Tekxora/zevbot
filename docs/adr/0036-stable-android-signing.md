# Android update continuity

Earlier Android releases used disposable runner debug certificates. The signing key for those installations is unavailable. Give stable builds a separate application ID so the owner can keep the old installation and its local data. The new installation requires its own login.

Use a persistent release certificate and increasing version codes. Verify both the signer and package before publishing. Reject stale builds and use a branch lease so an older job cannot overwrite a newer release.
