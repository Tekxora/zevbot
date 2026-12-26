# 0023: Native Android app in Flutter

Date: 14 Dec 2026. Status: proposed.

## Decision
Add `app/`, a native Flutter Android app that calls the ZevBot API directly
(owner login with password and code, `/api/state`, bot messages).
CI builds the APK with GitHub Actions and uploads it as an artifact. No deploy, no store release.

## Why
- The owner wants ZevBot on their phone as a real app.
- It reuses the existing owner login: the session cookie is kept in encrypted storage, and writes send the
  server's own origin, so the same-origin rule needs no change.
- The first page logs in or changes the server address.
- The server address is entered once on the phone (or set as a CI variable), so no host is committed.
- Flutter is the owner's choice for the app. The Rust-first rule still holds for the server.

## Later
Live events, approvals, files, push and a real signing key come with the redesign.
