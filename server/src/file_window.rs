//! The native "Open File" window that Chrome shows when a page asks for a file.
//! The bot picks files through the browser itself, never through that window, so nothing ever
//! closed it and it stayed on top of the page. Closed here the way a person does: its X button.

#[cfg(target_os = "linux")]
mod x {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, Window};
    use x11rb::rust_connection::RustConnection;

    type Fail = Box<dyn std::error::Error>;

    fn text(c: &RustConnection, w: Window, property: u32) -> Result<String, Fail> {
        let p = c.get_property(false, w, property, AtomEnum::ANY, 0, 64)?.reply()?;
        Ok(String::from_utf8_lossy(&p.value).into_owned())
    }

    /// Asks every file window on this display to close; returns how many there were.
    pub fn close(display: &str) -> Result<usize, Fail> {
        let (c, screen) = x11rb::connect(Some(display))?;
        let root = c.setup().roots[screen].root;
        let atom = |name: &str| -> Result<u32, Fail> { Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let (clients, role, title) = (atom("_NET_CLIENT_LIST")?, atom("WM_WINDOW_ROLE")?, atom("_NET_WM_NAME")?);
        let (kind, dialog) = (atom("_NET_WM_WINDOW_TYPE")?, atom("_NET_WM_WINDOW_TYPE_DIALOG")?);
        let (protocols, delete) = (atom("WM_PROTOCOLS")?, atom("WM_DELETE_WINDOW")?);
        let list = c.get_property(false, root, clients, AtomEnum::WINDOW, 0, 256)?.reply()?;
        let windows: Vec<Window> = list.value32().map(Iterator::collect).unwrap_or_default();
        let mut closed = 0;
        for w in windows {
            // A window can go away while we look at it; the others still count.
            let Ok(role) = text(&c, w, role) else { continue };
            let title = text(&c, w, title).unwrap_or_default();
            let is_dialog = c
                .get_property(false, w, kind, AtomEnum::ATOM, 0, 8)?
                .reply()
                .is_ok_and(|p| p.value32().is_some_and(|mut v| v.any(|a| a == dialog)));
            if super::is_file_window(&role, &title, is_dialog) {
                c.send_event(false, w, EventMask::NO_EVENT, ClientMessageEvent::new(32, w, protocols, [delete, 0, 0, 0, 0]))?;
                closed += 1;
            }
        }
        c.flush()?;
        // Wait for the server to have taken the requests before the connection drops.
        c.get_input_focus()?.reply()?;
        Ok(closed)
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_file_window(role: &str, title: &str, dialog: bool) -> bool {
    role == "GtkFileChooserDialog"
        || dialog && ["Open File", "Open Files", "Select Folder to Upload", "Save File"].contains(&title.trim())
}

/// Closes file windows left open on a screen. Never fails: a screen without one is the normal case.
pub async fn close(display: &str) -> usize {
    #[cfg(target_os = "linux")]
    {
        let display = display.to_string();
        let work = tokio::task::spawn_blocking(move || x::close(&display).unwrap_or(0));
        tokio::time::timeout(std::time::Duration::from_secs(2), work).await.ok().and_then(Result::ok).unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = display;
        0
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_file_windows_are_closed() {
        assert!(super::is_file_window("GtkFileChooserDialog", "Open File", true));
        assert!(super::is_file_window("", "Open Files", true));
        // Chrome itself, a login popup, and a page that only calls itself that.
        assert!(!super::is_file_window("browser", "Studio - Google Chrome", false));
        assert!(!super::is_file_window("pop-up", "Sign in - Google Accounts", true));
        assert!(!super::is_file_window("browser", "Open File", false));
    }

    /// Needs a screen with an open file window: `ZEV_TEST_DISPLAY=:199 cargo test -- --ignored`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore]
    async fn closes_the_open_file_window() {
        let display = std::env::var("ZEV_TEST_DISPLAY").unwrap();
        assert_eq!(super::close(&display).await, 1);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert_eq!(super::close(&display).await, 0);
    }
}
