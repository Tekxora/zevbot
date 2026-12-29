import Cocoa
import FlutterMacOS

class MainFlutterWindow: NSWindow, NSWindowDelegate {
    private var desktopChannel: DesktopChannel?
    private var keepFloatingAvatarOnClose: Bool = true
    private var isFloatingMode: Bool = false
    private var savedMainFrame: NSRect = NSRect(x: 160, y: 120, width: 1180, height: 780)

    private let avatarXKey = "zev_floating_avatar_x"
    private let avatarYKey = "zev_floating_avatar_y"

    // A borderless window takes no typing by default; the floating popup has a message field.
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }

    override func awakeFromNib() {
        let flutterViewController = FlutterViewController()
        self.contentViewController = flutterViewController
        self.setFrame(savedMainFrame, display: true)
        self.title = "ZevBot"
        self.titleVisibility = .hidden
        self.titlebarAppearsTransparent = true
        self.styleMask.insert(.fullSizeContentView)
        // Narrower than this the app turns into its phone layout.
        self.minSize = NSSize(width: 920, height: 620)
        self.delegate = self

        RegisterGeneratedPlugins(registry: flutterViewController)
        desktopChannel = DesktopChannel(messenger: flutterViewController.engine.binaryMessenger, window: self)

        super.awakeFromNib()
    }

    func setKeepFloatingAvatarOnClose(_ enabled: Bool) {
        keepFloatingAvatarOnClose = enabled
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if keepFloatingAvatarOnClose && !isFloatingMode {
            enterFloatingAvatarMode(x: nil, y: nil)
            return false
        }
        return true
    }

    func enterFloatingAvatarMode(x: Double?, y: Double?) {
        if !isFloatingMode {
            savedMainFrame = self.frame
        }
        isFloatingMode = true
        let screenFrame = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let savedX = UserDefaults.standard.object(forKey: avatarXKey) as? Double
        let savedY = UserDefaults.standard.object(forKey: avatarYKey) as? Double
        let targetX = x ?? savedX ?? Double(screenFrame.maxX - 96)
        let targetY = y ?? savedY ?? Double(screenFrame.minY + 42)

        self.styleMask = [.borderless]
        self.isOpaque = false
        self.backgroundColor = .clear
        // Only the floating avatar needs a see-through page; drawing the big window that way is slow.
        (self.contentViewController as? FlutterViewController)?.backgroundColor = .clear
        self.hasShadow = false
        self.level = .floating
        self.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        self.setFrame(NSRect(x: targetX, y: targetY, width: 76, height: 76), display: true, animate: true)
        self.orderFrontRegardless()
        desktopChannel?.notifyFloatingModeChanged(true)
    }

    func setFloatingPopupExpanded(_ expanded: Bool) {
        guard isFloatingMode else { return }
        let cur = self.frame
        let targetW: CGFloat = expanded ? 404 : 76
        let targetH: CGFloat = expanded ? 626 : 76
        let screen = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        var newX = cur.maxX - targetW
        var newY = cur.minY
        newX = max(screen.minX + 8, min(newX, screen.maxX - targetW - 8))
        newY = max(screen.minY + 8, min(newY, screen.maxY - targetH - 8))
        self.setFrame(NSRect(x: newX, y: newY, width: targetW, height: targetH), display: true, animate: true)
    }

    func moveFloatingWindow(dx: Double, dy: Double) {
        guard isFloatingMode else { return }
        var f = self.frame
        f.origin.x += CGFloat(dx)
        f.origin.y -= CGFloat(dy)
        self.setFrameOrigin(f.origin)
        UserDefaults.standard.set(Double(f.origin.x), forKey: avatarXKey)
        UserDefaults.standard.set(Double(f.origin.y), forKey: avatarYKey)
    }

    func restoreMainWindow() {
        isFloatingMode = false
        self.level = .normal
        self.isOpaque = true
        self.backgroundColor = .windowBackgroundColor
        (self.contentViewController as? FlutterViewController)?.backgroundColor = .black
        self.hasShadow = true
        self.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        self.titleVisibility = .hidden
        self.titlebarAppearsTransparent = true
        self.setFrame(savedMainFrame, display: true, animate: true)
        self.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        desktopChannel?.notifyFloatingModeChanged(false)
    }
}
