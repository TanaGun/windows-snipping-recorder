//! What SnipRecord reads and writes in the registry: its entry that starts it with Windows,
//! and, only read, whether Windows gives Print Screen to Snipping Tool.

use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER,
            REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
        },
    },
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Windows notes that the user turned an entry off in Task Manager or Settings.
const APPROVED: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// The product name, which the uninstaller removes from the Run key.
const NAME: PCWSTR = w!("SnipRecord");
/// Given to the program that Windows starts, so that it stays in the tray.
pub const TRAY_ARGUMENT: &str = "--tray";

/// `Ok(None)` if there is no such value.
fn read(key: PCWSTR, name: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Result<Option<Vec<u8>>, String> {
    let mut data = vec![0u8; 4096];
    let mut size = data.len() as u32;
    // SAFETY: `size` says how large `data` is.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    match result {
        ERROR_SUCCESS => {
            data.truncate(size as usize);
            Ok(Some(data))
        }
        ERROR_FILE_NOT_FOUND => Ok(None),
        error => Err(describe(error)),
    }
}

fn describe(error: WIN32_ERROR) -> String {
    windows::core::Error::from(error).message()
}

fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(format!("\"{}\" {TRAY_ARGUMENT}", exe.display()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Autostart {
    Off,
    On,
    /// There is an entry, but Windows will not start this program; the text says why.
    Blocked(String),
}

fn state(entry: Option<&str>, expected: &str, approved: Option<&[u8]>) -> Autostart {
    let Some(entry) = entry else {
        return Autostart::Off;
    };
    if !entry.eq_ignore_ascii_case(expected) {
        return Autostart::Blocked(format!("Windows starts another copy instead: {entry}"));
    }
    // An odd first byte means turned off.
    if approved.is_some_and(|bytes| bytes.first().is_some_and(|first| first & 1 == 1)) {
        return Autostart::Blocked("It is turned off in the Startup apps list of Windows.".into());
    }
    Autostart::On
}

/// The real state, as Windows will see it at the next sign-in.
pub fn autostart() -> Result<Autostart, String> {
    let entry = read(RUN, NAME, RRF_RT_REG_SZ)?.map(|bytes| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|&unit| unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    });
    let approved = read(APPROVED, NAME, RRF_RT_REG_BINARY)?;
    Ok(state(entry.as_deref(), &command()?, approved.as_deref()))
}

fn delete(key: PCWSTR) -> Result<(), String> {
    // SAFETY: constant, terminated strings.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        error => Err(describe(error)),
    }
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    // Also forgets that it was turned off in Windows, or that it was.
    delete(APPROVED)?;
    if !on {
        return delete(RUN);
    }
    let value = HSTRING::from(command()?);
    // SAFETY: the size includes the terminator that `HSTRING` has.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() as u32 + 1) * 2,
        )
    };
    match result {
        ERROR_SUCCESS => Ok(()),
        error => Err(describe(error)),
    }
}

/// Whether Snipping Tool may get Print Screen: the Windows setting is not known to be off.
/// Without the value, the default of Windows applies, which is on for Windows 11.
pub fn print_screen_opens_snipping_tool() -> bool {
    let value = read(
        w!(r"Control Panel\Keyboard"),
        w!("PrintScreenKeyForSnippingEnabled"),
        RRF_RT_REG_DWORD,
    );
    snipping_tool_may_open(value)
}

fn snipping_tool_may_open(value: Result<Option<Vec<u8>>, String>) -> bool {
    !matches!(value, Ok(Some(bytes)) if bytes == [0, 0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_setting_that_is_off_keeps_snipping_tool_away() {
        assert!(!snipping_tool_may_open(Ok(Some(vec![0; 4]))));
        assert!(snipping_tool_may_open(Ok(Some(vec![1, 0, 0, 0]))));
        assert!(snipping_tool_may_open(Ok(None)));
        assert!(snipping_tool_may_open(Err("unreadable".into())));
    }

    #[test]
    fn autostart_shows_what_windows_will_do() {
        let ours = "\"C:\\a\\app.exe\" --tray";
        assert_eq!(state(None, ours, None), Autostart::Off);
        assert_eq!(state(Some(ours), ours, None), Autostart::On);
        assert_eq!(state(Some(ours), ours, Some(&[2, 0])), Autostart::On);
        assert!(matches!(
            state(Some(ours), ours, Some(&[3, 0])),
            Autostart::Blocked(_)
        ));
        assert!(matches!(
            state(Some("\"D:\\old.exe\""), ours, None),
            Autostart::Blocked(_)
        ));
    }
}
