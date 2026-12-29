import Cocoa
import FlutterMacOS

@main
class AppDelegate: FlutterAppDelegate {
    private var statusItem: NSStatusItem?
    private var agentProcess: Process?

    override func applicationDidFinishLaunching(_ notification: Notification) {
        setupMenuBarItem()
        startBundledDesktopAgent()
        super.applicationDidFinishLaunching(notification)
    }

    override func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        // Keep running in menu bar / floating avatar mode when main window closes
        return false
    }

    override func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
        return true
    }

    override func applicationWillTerminate(_ notification: Notification) {
        // FlutterAppDelegate has no such method: calling super here stops the app from quitting.
        agentProcess?.terminate()
    }

    private func setupMenuBarItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let btn = item.button {
            btn.image = NSImage(systemSymbolName: "bubble.left.and.bubble.right.fill", accessibilityDescription: "ZevBot")
            btn.action = #selector(toggleMainWindow)
            btn.target = self
        }
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: "Open ZevBot", action: #selector(showMainWindow), keyEquivalent: "o"))
        menu.addItem(NSMenuItem(title: "Floating Avatar Mode", action: #selector(enterFloatingMode), keyEquivalent: "f"))
        menu.addItem(NSMenuItem.separator())
        menu.addItem(NSMenuItem(title: "Quit ZevBot", action: #selector(quitApp), keyEquivalent: "q"))
        item.menu = menu
        statusItem = item
    }

    private func startBundledDesktopAgent() {
        guard let helperUrl = Bundle.main.url(forAuxiliaryExecutable: "zev-desktop-agent") else { return }
        let proc = Process()
        proc.executableURL = helperUrl
        try? proc.run()
        agentProcess = proc
    }

    @objc private func toggleMainWindow() {
        if let win = mainFlutterWindow as? MainFlutterWindow {
            win.restoreMainWindow()
        }
    }

    @objc private func showMainWindow() {
        (mainFlutterWindow as? MainFlutterWindow)?.restoreMainWindow()
    }

    @objc private func enterFloatingMode() {
        (mainFlutterWindow as? MainFlutterWindow)?.enterFloatingAvatarMode(x: nil, y: nil)
    }

    @objc private func quitApp() {
        agentProcess?.terminate()
        NSApplication.shared.terminate(nil)
    }
}
