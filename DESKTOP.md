# ZevBot Native Desktop App & Computer Control

ZevBot Desktop is a **true native cross-platform desktop application** (GPU-rendered Skia/Impeller Flutter Desktop + native Rust `zev-desktop-agent` local control daemon) — **never** a WebView wrapper.

Supported targets:
- **macOS Apple Silicon (`arm64`)** — native `.app` / `.dmg`
- **macOS Intel (`x86_64`)** — native `.app` / `.dmg`
- **Windows (`x64`)** — native Win32 `.exe` bundle
- **Android** — native `.apk` with full Gemini Live Calling & Voice Settings parity

## Architecture

1. **Native Desktop UI (`app/`)**:
   - Native `NSWindow` + `NSStatusItem` menu bar on macOS (`app/macos/Runner/`).
   - Native Win32 `HWND` + `Shell_NotifyIcon` system tray on Windows (`app/windows/runner/`).
   - **Floating Draggable Screen Avatar**: Closing the main window minimizes to a frameless, always-on-top floating bot avatar in the corner of your screen (persisting last `(x, y)` coordinates). Drag anywhere on screen; click to open the Quick Control Popup to switch bots, send commands, trigger Computer Control, or launch a Live Voice Call over any active app.
2. **Local Computer-Control Engine (`desktop-agent/`)**:
   - Compiled Rust binary (`zev-desktop-agent`) bundled inside the macOS `.app` and Windows release folder.
   - Connects over authenticated WebSocket to `botd` (`/api/desktop/connect`) and serves a localhost-only control API on `127.0.0.1:47821`. The app tells it where you are signed in (kept in memory only, guarded by a token file only your user can read), and signing out disconnects it.
   - Strictly enforces `ComputerControlPolicy`:
     - Master **"Always Allow Full Computer Control"** toggle (one-time grant for everything)
     - Granular `Allow` / `Ask` / `Deny` per capability:
       - Files (Read & Write)
       - Files (Delete / Move)
       - Open & Control External Apps
       - Mouse & Keyboard Automation
       - Screen Capture & Visual Reading
       - Terminal / Shell Commands
3. **Server Bridge (`server/src/computer_bridge.rs`)**:
   - Exposes `GET /api/desktop/nodes`, `GET /api/desktop/connect`, `GET/PUT /api/desktop/policy`, and `POST /api/desktop/execute`.
   - Wired directly into Gemini Live Voice Calls (`desktop_control` tool) and into every bot's chat, so bots can control your paired computer. **Ask** in the settings shows you an approval card for each action.
   - Screenshots are shown to the bot at a size whose pixels match its clicks, on Retina screens too.

## Local Build Instructions

### macOS (Apple Silicon or Intel)
```bash
cargo build --release -p zev-desktop-agent
cd app
flutter config --enable-macos-desktop
flutter pub get
flutter build macos --release
cp ../target/release/zev-desktop-agent build/macos/Build/Products/Release/ZevBot.app/Contents/MacOS/zev-desktop-agent
codesign --force --sign - build/macos/Build/Products/Release/ZevBot.app/Contents/MacOS/zev-desktop-agent
codesign --force --sign - --entitlements macos/Runner/Release.entitlements build/macos/Build/Products/Release/ZevBot.app
```

### Windows (x64)
```powershell
cargo build --release -p zev-desktop-agent
cd app
flutter config --enable-windows-desktop
flutter pub get
flutter build windows --release
Copy-Item ..\target\release\zev-desktop-agent.exe build\windows\x64\runner\Release\zev-desktop-agent.exe
```

Building needs full Xcode. Without it, use the `macos-app` workflow on GitHub: it makes a `.dmg` for Apple Silicon and Intel together.

The app has no Apple certificate, so macOS stops it the first time. Open it once, then allow it under **System Settings → Privacy & Security → Open Anyway**.

## One-Time OS Permission Setup

### macOS
1. Open **Settings → Computer Control** inside ZevBot Desktop.
2. Click **Open Settings** next to **Accessibility** and enable **ZevBot** (required for mouse, keyboard, and controlling external apps).
3. Click **Open Settings** next to **Screen Recording** and enable **ZevBot** (required for screenshots).
4. Grant **Microphone** permission when prompted, for voice typing and Gemini Live Voice Calls.
5. The app is not signed by Apple, so macOS asks for steps 2 and 3 again after each update, and once whether the new version may read the saved login (choose **Always Allow**).

### Windows
- No special OS privacy toggles are required beyond allowing Microphone access in Windows Privacy Settings for Gemini Live Voice Calls.
