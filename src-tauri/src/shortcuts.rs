//! System-wide keyboard shortcuts: parsing, and registering them with Windows.
//!
//! A shortcut is written like `Ctrl+Alt+Digit1`, where the last part names a physical key as
//! the web's `event.code` does, whatever character that key types.

use std::{fmt, sync::mpsc, thread, time::Duration};

use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            MapVirtualKeyW, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MAPVK_VSC_TO_VK,
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE,
            WM_APP, WM_HOTKEY,
        },
    },
};

const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// How Windows is told which key is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// A key of the typing area, by scan code: its virtual key depends on the layout.
    Scan(u32),
    /// A key that means the same in every layout.
    Virtual(u32),
}

/// Letters A to Z.
const LETTER_SCANS: [u32; 26] = [
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
];

fn key_of(code: &str) -> Option<Key> {
    let number = |prefix: &str| {
        let digits = code.strip_prefix(prefix)?;
        let value: u32 = digits.parse().ok()?;
        // Refuses other spellings of a number, such as "01" or "+1".
        (digits == value.to_string()).then_some(value)
    };
    if let Some(letter) = code.strip_prefix("Key") {
        return match letter.as_bytes() {
            [letter @ b'A'..=b'Z'] => Some(Key::Scan(LETTER_SCANS[usize::from(letter - b'A')])),
            _ => None,
        };
    }
    if let Some(digit @ 0..=9) = number("Digit") {
        return Some(Key::Scan(if digit == 0 { 0x0b } else { digit + 1 }));
    }
    if let Some(digit @ 0..=9) = number("Numpad") {
        return Some(Key::Virtual(0x60 + digit));
    }
    if let Some(function @ 1..=24) = number("F") {
        return Some(Key::Virtual(0x6f + function));
    }
    Some(match code {
        "Minus" => Key::Scan(0x0c),
        "Equal" => Key::Scan(0x0d),
        "BracketLeft" => Key::Scan(0x1a),
        "BracketRight" => Key::Scan(0x1b),
        "Semicolon" => Key::Scan(0x27),
        "Quote" => Key::Scan(0x28),
        "Backquote" => Key::Scan(0x29),
        "Backslash" => Key::Scan(0x2b),
        "Comma" => Key::Scan(0x33),
        "Period" => Key::Scan(0x34),
        "Slash" => Key::Scan(0x35),
        "IntlBackslash" => Key::Scan(0x56),
        "Backspace" => Key::Virtual(0x08),
        "Tab" => Key::Virtual(0x09),
        "Enter" => Key::Virtual(0x0d),
        "Escape" => Key::Virtual(0x1b),
        "Space" => Key::Virtual(0x20),
        "PageUp" => Key::Virtual(0x21),
        "PageDown" => Key::Virtual(0x22),
        "End" => Key::Virtual(0x23),
        "Home" => Key::Virtual(0x24),
        "ArrowLeft" => Key::Virtual(0x25),
        "ArrowUp" => Key::Virtual(0x26),
        "ArrowRight" => Key::Virtual(0x27),
        "ArrowDown" => Key::Virtual(0x28),
        "PrintScreen" => Key::Virtual(0x2c),
        "Insert" => Key::Virtual(0x2d),
        "Delete" => Key::Virtual(0x2e),
        "NumpadMultiply" => Key::Virtual(0x6a),
        "NumpadAdd" => Key::Virtual(0x6b),
        "NumpadSubtract" => Key::Virtual(0x6d),
        "NumpadDecimal" => Key::Virtual(0x6e),
        "NumpadDivide" => Key::Virtual(0x6f),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    code: String,
}

impl Shortcut {
    pub fn parse(text: &str) -> Result<Self, String> {
        let unknown = || format!("\"{text}\" is not a key combination SnipRecord knows.");
        let mut parts: Vec<&str> = text.split('+').collect();
        let code = parts.pop().ok_or_else(unknown)?;
        let mut shortcut = Self {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            code: code.into(),
        };
        for part in parts {
            let modifier = match part {
                "Ctrl" => &mut shortcut.ctrl,
                "Alt" => &mut shortcut.alt,
                "Shift" => &mut shortcut.shift,
                "Win" => &mut shortcut.win,
                _ => return Err(unknown()),
            };
            if std::mem::replace(modifier, true) {
                return Err(unknown());
            }
        }
        let key = key_of(code).ok_or_else(unknown)?;
        if code == "F12" {
            return Err("F12 is reserved by Windows for debuggers.".into());
        }
        let stands_alone =
            code == "PrintScreen" || matches!(key, Key::Virtual(value) if value >= 0x70);
        if !(stands_alone || shortcut.ctrl || shortcut.alt || shortcut.win) {
            return Err(
                "Use Ctrl, Alt or Win with that key. Only function keys and Print Screen work \
                 alone."
                    .into(),
            );
        }
        Ok(shortcut)
    }

    fn prefix(&self) -> String {
        [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.win, "Win+"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect()
    }

    /// As shown to the user.
    pub fn label(&self) -> String {
        let code = self.code.as_str();
        let key = if let Some(letter) = code.strip_prefix("Key") {
            letter.into()
        } else if let Some(digit) = code.strip_prefix("Digit") {
            digit.into()
        } else if let Some(key) = code.strip_prefix("Numpad") {
            format!("Num {key}")
        } else if let Some(arrow) = code.strip_prefix("Arrow") {
            arrow.into()
        } else {
            match code {
                "PrintScreen" => "Print Screen",
                "PageUp" => "Page Up",
                "PageDown" => "Page Down",
                "Minus" => "-",
                "Equal" => "=",
                "BracketLeft" => "[",
                "BracketRight" => "]",
                "Semicolon" => ";",
                "Quote" => "'",
                "Backquote" => "`",
                "Backslash" => "\\",
                "IntlBackslash" => "\\ (102nd key)",
                "Comma" => ",",
                "Period" => ".",
                "Slash" => "/",
                other => other,
            }
            .to_string()
        };
        format!("{}{key}", self.prefix())
    }

    fn register(&self, id: i32) -> bool {
        let virtual_key = match key_of(&self.code) {
            // SAFETY: only reads the keyboard layout.
            Some(Key::Scan(scan)) => unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) },
            Some(Key::Virtual(key)) => key,
            None => 0,
        };
        let modifiers = [
            (self.ctrl, MOD_CONTROL),
            (self.alt, MOD_ALT),
            (self.shift, MOD_SHIFT),
            (self.win, MOD_WIN),
        ]
        .into_iter()
        .filter(|(held, _)| *held)
        // Holding the keys down reports them once.
        .fold(MOD_NOREPEAT, |all: HOT_KEY_MODIFIERS, (_, one)| all | one);
        // SAFETY: without a window, the hotkey belongs to the calling thread.
        virtual_key != 0 && unsafe { RegisterHotKey(None, id, modifiers, virtual_key) }.is_ok()
    }
}

/// The stored form.
impl fmt::Display for Shortcut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{}", self.prefix(), self.code)
    }
}

type Request = (Vec<(i32, Shortcut)>, mpsc::Sender<Vec<i32>>);

/// A thread that owns the registrations, because Windows ties them to one. It ends with
/// the process, and so do they.
pub struct Hotkeys {
    requests: mpsc::Sender<Request>,
    thread: u32,
}

impl Hotkeys {
    /// `pressed` gets the id and the window that was in front.
    pub fn start(pressed: impl Fn(i32, isize) + Send + 'static) -> Result<Self, String> {
        let (requests, received) = mpsc::channel::<Request>();
        let (ready, started) = mpsc::channel();
        thread::spawn(move || {
            let mut message = MSG::default();
            // SAFETY: plain message handling on this thread; the first call creates its queue.
            unsafe {
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                let _ = ready.send(GetCurrentThreadId());
                let mut registered = Vec::new();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    if message.message == WM_HOTKEY {
                        pressed(message.wParam.0 as i32, GetForegroundWindow().0 as isize);
                        continue;
                    }
                    for (wanted, reply) in received.try_iter() {
                        for id in registered.drain(..) {
                            let _ = UnregisterHotKey(None, id);
                        }
                        let mut refused = Vec::new();
                        for (id, shortcut) in wanted {
                            if shortcut.register(id) {
                                registered.push(id);
                            } else {
                                refused.push(id);
                            }
                        }
                        let _ = reply.send(refused);
                    }
                }
            }
        });
        let thread = started
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|_| "The shortcut thread did not start.".to_string())?;
        Ok(Self { requests, thread })
    }

    /// Replaces all registrations with `wanted` and returns the ids that Windows refused.
    pub fn register(&self, wanted: Vec<(i32, Shortcut)>) -> Vec<i32> {
        let all: Vec<i32> = wanted.iter().map(|(id, _)| *id).collect();
        let (reply, answer) = mpsc::channel();
        if self.requests.send((wanted, reply)).is_err() {
            return all;
        }
        // SAFETY: wakes the thread, which reads the request from the channel.
        if unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) }.is_err() {
            return all;
        }
        answer.recv_timeout(REPLY_TIMEOUT).unwrap_or(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combinations_are_read_and_written_in_one_order() {
        let shortcut = Shortcut::parse("Alt+Ctrl+Digit1").unwrap();
        assert_eq!(shortcut.to_string(), "Ctrl+Alt+Digit1");
        assert_eq!(shortcut.label(), "Ctrl+Alt+1");
        assert_eq!(shortcut, Shortcut::parse("Ctrl+Alt+Digit1").unwrap());
        assert_ne!(shortcut, Shortcut::parse("Ctrl+Alt+Numpad1").unwrap());
        for (text, label) in [
            ("Win+Shift+KeyQ", "Shift+Win+Q"),
            ("Ctrl+Numpad7", "Ctrl+Num 7"),
            ("PrintScreen", "Print Screen"),
            ("Alt+ArrowUp", "Alt+Up"),
        ] {
            assert_eq!(Shortcut::parse(text).unwrap().label(), label);
        }
    }

    #[test]
    fn function_keys_and_print_screen_work_alone() {
        for text in ["F1", "F11", "F13", "F24", "Shift+F5", "PrintScreen"] {
            assert!(Shortcut::parse(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn other_keys_need_ctrl_alt_or_win() {
        for text in ["KeyA", "Shift+KeyA", "Digit1", "Space", "Numpad1"] {
            let error = Shortcut::parse(text).unwrap_err();
            assert!(error.contains("Ctrl, Alt or Win"), "{text}: {error}");
        }
        for text in ["Ctrl+KeyA", "Alt+Space", "Win+Digit1"] {
            assert!(Shortcut::parse(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn f12_and_unknown_text_are_refused() {
        for text in ["F12", "Ctrl+Alt+F12"] {
            assert!(Shortcut::parse(text).unwrap_err().contains("F12"));
        }
        for text in [
            "",
            "Ctrl",
            "Ctrl+",
            "Ctrl+Alt",
            "Ctrl+a",
            "Ctrl+Keya",
            "Ctrl+KeyAB",
            "Ctrl+Digit10",
            "Ctrl+Digit01",
            "Ctrl+F0",
            "Ctrl+F25",
            "Ctrl+Ctrl+KeyA",
            "Hyper+KeyA",
            "KeyA+Ctrl",
            "Ctrl+ControlLeft",
        ] {
            assert!(Shortcut::parse(text).is_err(), "{text}");
        }
    }
}
