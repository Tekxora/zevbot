//! Mouse, keyboard, screen and permission calls of macOS, straight from the system frameworks.
//! They run inside the agent, so the grants the owner gave ZevBot are the ones that count.

use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Duration;

type Event = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub origin: Point,
    pub width: f64,
    pub height: f64,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> Event;
    fn CGEventGetLocation(event: Event) -> Point;
    fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: Point, button: u32) -> Event;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
    fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, w1: i32, w2: i32, w3: i32) -> Event;
    fn CGEventKeyboardSetUnicodeString(event: Event, len: usize, text: *const u16);
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventPost(tap: u32, event: Event);
    fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(id: u32) -> Rect;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn AXIsProcessTrusted() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

const MOVED: u32 = 5;
const LEFT: (u32, u32, u32, u32) = (1, 2, 6, 0); // down, up, dragged, button
const RIGHT: (u32, u32, u32, u32) = (3, 4, 7, 1);
const CLICK_COUNT: u32 = 1;
const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;
const FN: u64 = 1 << 23;

pub fn can_control() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

pub fn can_see_screen() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Every screen, the main one first, in the points the mouse uses.
pub fn displays() -> Vec<Rect> {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    unsafe {
        if CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) != 0 {
            return vec![];
        }
        ids[..n as usize].iter().map(|id| CGDisplayBounds(*id)).collect()
    }
}

/// The last screenshot: where its screen starts and how many points one of its pixels covers.
/// The bot points at places in that picture.
static VIEW: Mutex<(Point, f64)> = Mutex::new((Point { x: 0.0, y: 0.0 }, 1.0));

pub fn set_view(origin: Point, scale: f64) {
    *VIEW.lock().unwrap() = (origin, scale);
}

pub fn from_picture(x: i32, y: i32) -> Point {
    let (origin, scale) = *VIEW.lock().unwrap();
    Point { x: origin.x + x as f64 * scale, y: origin.y + y as f64 * scale }
}

pub fn mouse_at() -> Point {
    unsafe {
        let e = CGEventCreate(std::ptr::null());
        if e.is_null() {
            return Point { x: 0.0, y: 0.0 };
        }
        let p = CGEventGetLocation(e);
        CFRelease(e);
        p
    }
}

fn post(event: Event) {
    if event.is_null() {
        return;
    }
    unsafe {
        CGEventPost(0, event);
        CFRelease(event);
    }
}

fn mouse(kind: u32, at: Point, button: u32, clicks: i64) {
    unsafe {
        let e = CGEventCreateMouseEvent(std::ptr::null(), kind, at, button);
        if !e.is_null() && clicks > 0 {
            CGEventSetIntegerValueField(e, CLICK_COUNT, clicks);
        }
        post(e);
    }
}

async fn pause(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

pub fn move_to(at: Point) {
    mouse(MOVED, at, 0, 0);
}

pub async fn click(at: Point, right: bool, times: i64) {
    let (down, up, _, button) = if right { RIGHT } else { LEFT };
    move_to(at);
    pause(40).await;
    for n in 1..=times {
        mouse(down, at, button, n);
        pause(30).await;
        mouse(up, at, button, n);
        pause(60).await;
    }
}

pub async fn drag(from: Point, to: Point) {
    let (down, up, dragged, button) = LEFT;
    move_to(from);
    pause(40).await;
    mouse(down, from, button, 1);
    pause(80).await;
    // Apps start a drag only when the mouse visibly travels.
    for i in 1..=20 {
        let t = i as f64 / 20.0;
        mouse(dragged, Point { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t }, button, 1);
        pause(12).await;
    }
    pause(80).await;
    mouse(up, to, button, 1);
}

pub fn scroll(dx: i32, dy: i32) {
    post(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), 1, 2, dy, dx, 0) });
}

fn key(code: u16, flags: u64, down: bool) {
    unsafe {
        let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
        if !e.is_null() {
            CGEventSetFlags(e, flags);
        }
        post(e);
    }
}

async fn press(code: u16, flags: u64) {
    key(code, flags, true);
    pause(20).await;
    key(code, flags, false);
    pause(20).await;
}

fn write(units: &[u16], down: bool) {
    unsafe {
        let e = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
        if !e.is_null() {
            CGEventSetFlags(e, 0);
            CGEventKeyboardSetUnicodeString(e, units.len(), units.as_ptr());
        }
        post(e);
    }
}

/// Text in any language, whatever keyboard layout is on. Returns and tabs are real key presses.
pub async fn type_text(text: &str) {
    for piece in pieces(text) {
        match piece.as_str() {
            "\n" => press(36, 0).await,
            "\t" => press(48, 0).await,
            _ => {
                let units: Vec<u16> = piece.encode_utf16().collect();
                write(&units, true);
                write(&units, false);
                pause(12).await;
            }
        }
    }
}

/// One keyboard event carries at most 20 UTF-16 units; a character is never cut in half.
fn pieces(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut open = false;
    for c in text.replace("\r\n", "\n").replace('\r', "\n").chars() {
        if c == '\n' || c == '\t' {
            out.push(c.to_string());
            open = false;
            continue;
        }
        let fits = open && out.last().is_some_and(|p| p.encode_utf16().count() + c.len_utf16() <= 20);
        if fits {
            out.last_mut().unwrap().push(c);
        } else {
            out.push(c.to_string());
            open = true;
        }
    }
    out
}

/// Presses keys such as ["cmd", "shift", "t"]; one string "cmd+shift+t" works too.
pub async fn hotkey(keys: &[String]) -> Result<(), String> {
    let (code, flags) = combination(keys)?;
    press(code, flags).await;
    Ok(())
}

fn combination(keys: &[String]) -> Result<(u16, u64), String> {
    let parts: Vec<String> = match keys {
        [one] if one.len() > 1 && one.contains('+') => one.split('+').map(str::to_string).collect(),
        _ => keys.to_vec(),
    };
    let (mut flags, mut code) = (0, None);
    for part in &parts {
        let name = if part == " " { "space".to_string() } else { part.trim().to_lowercase() };
        match name.as_str() {
            "cmd" | "command" | "meta" | "super" | "win" => flags |= COMMAND,
            "ctrl" | "control" => flags |= CONTROL,
            "alt" | "opt" | "option" => flags |= OPTION,
            "shift" => flags |= SHIFT,
            "fn" => flags |= FN,
            _ if code.is_some() => return Err("Give one key with its modifiers, for example cmd and t".into()),
            _ => code = Some(key_code(&name).ok_or(format!("Unknown key '{part}'"))?),
        }
    }
    code.map(|c| (c, flags)).ok_or("Give a key besides the modifiers".into())
}

fn key_code(name: &str) -> Option<u16> {
    Some(match name {
        "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6, "x" => 7, "c" => 8, "v" => 9,
        "b" => 11, "q" => 12, "w" => 13, "e" => 14, "r" => 15, "y" => 16, "t" => 17, "1" => 18, "2" => 19,
        "3" => 20, "4" => 21, "6" => 22, "5" => 23, "=" | "plus" | "equal" => 24, "9" => 25, "7" => 26,
        "-" | "minus" => 27, "8" => 28, "0" => 29, "]" => 30, "o" => 31, "u" => 32, "[" => 33, "i" => 34,
        "p" => 35, "return" | "enter" => 36, "l" => 37, "j" => 38, "'" => 39, "k" => 40, ";" => 41, "\\" => 42,
        "," | "comma" => 43, "/" | "slash" => 44, "n" => 45, "m" => 46, "." | "period" => 47, "tab" => 48,
        "space" => 49, "`" => 50, "delete" | "backspace" => 51, "esc" | "escape" => 53,
        "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97, "f7" => 98, "f8" => 100,
        "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
        "home" => 115, "pageup" | "page_up" => 116, "forwarddelete" | "forward_delete" | "del" => 117,
        "end" => 119, "pagedown" | "page_down" => 121,
        "left" | "arrowleft" => 123, "right" | "arrowright" => 124, "down" | "arrowdown" => 125, "up" | "arrowup" => 126,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn keys_and_modifiers() {
        assert_eq!(combination(&keys(&["cmd", "shift", "T"])).unwrap(), (17, COMMAND | SHIFT));
        assert_eq!(combination(&keys(&["cmd+c"])).unwrap(), (8, COMMAND));
        assert_eq!(combination(&keys(&["enter"])).unwrap(), (36, 0));
        assert_eq!(combination(&keys(&[" "])).unwrap(), (49, 0));
        assert!(combination(&keys(&["cmd"])).is_err());
        assert!(combination(&keys(&["a", "b"])).is_err());
        assert!(combination(&keys(&["cmd", "nokey"])).is_err());
    }

    #[test]
    fn text_goes_in_whole_characters() {
        let text = "یہ ایک لمبا جملہ ہے 👍👍👍👍👍👍 done\nnext\tcell";
        let p = pieces(text);
        assert_eq!(p.concat(), text);
        assert!(p.iter().all(|x| x.encode_utf16().count() <= 20));
        assert!(p.contains(&"\n".to_string()) && p.contains(&"\t".to_string()));
    }

    #[test]
    fn places_in_the_picture_become_places_on_the_screen() {
        // A machine without a lit screen lists none, and that must not fail.
        let _ = displays();
        set_view(Point { x: 1000.0, y: -200.0 }, 1.5);
        assert_eq!(from_picture(100, 40), Point { x: 1150.0, y: -140.0 });
        set_view(Point { x: 0.0, y: 0.0 }, 1.0);
        assert_eq!(from_picture(7, 9), Point { x: 7.0, y: 9.0 });
    }
}
