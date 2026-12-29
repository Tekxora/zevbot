# ZevBot Android app

A native Flutter app for your own ZevBot server. It talks to the server's API directly. The same `app/` folder also builds the native macOS and Windows apps: see [Desktop app](../DESKTOP.md).

- Package names: `com.zevbot.app` for development builds and `com.zevbot.app.stable` for signed releases. If you publish your own build, change them in `android/app/build.gradle.kts` and `verify-apk.sh`.
- First launch asks for the server address (https only) and remembers it. **Change server** on the login page changes it. Set the repository variable `ZEV_URL` to build your address in.
- Login is username or email, password, and the authenticator code.
- The session cookie is kept in Android's encrypted storage. Writes send an `Origin` header that matches the server, so the server's same-origin rule accepts them.

## Build

```sh
cd app
flutter pub get
flutter test
flutter build apk --release
```

GitHub Actions (`.github/workflows/android-apk.yml`) checks the app on every pull request and push to `main` that touches `app/`, and builds a test APK. When signing is set up, it also builds a signed APK, keeps it as the `zev-apk` artifact, and puts the latest one on the `apk-builds` branch.

## Signing

Keep an encrypted offline backup of the release keystore and password. Do not regenerate them for updates. CI uses the PKCS12 alias `zev`, Actions secrets `ZEV_ANDROID_KEYSTORE_B64` and `ZEV_ANDROID_STORE_PASSWORD`, and the repository variable `ZEV_ANDROID_CERT_SHA256` (lowercase hex). Only main publishes stable APKs. The version code is 30000000 plus the workflow run number. If the workflow is recreated, preserve the increasing sequence. For local stable builds set `ZEV_ANDROID_STORE` to the keystore path and supply the password via the same environment variable as CI. Run `bash verify-apk.sh <apk> <version-code>` with the expected certificate fingerprint and Android build tools on PATH.
