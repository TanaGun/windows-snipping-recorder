//! The names of saved files. A name never replaces a file that is already there.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NameFormat {
    #[default]
    Named,
    DateTime,
    Compact,
    /// The names of earlier versions.
    Number,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Recording,
}

/// The local date and time.
#[derive(Debug, Clone, Copy)]
pub struct Time {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl Time {
    pub fn now() -> Self {
        // SAFETY: only returns a value.
        let now = unsafe { GetLocalTime() };
        Self {
            year: now.wYear,
            month: now.wMonth,
            day: now.wDay,
            hour: now.wHour,
            minute: now.wMinute,
            second: now.wSecond,
        }
    }
}

impl NameFormat {
    pub const ALL: [Self; 4] = [Self::Named, Self::DateTime, Self::Compact, Self::Number];

    /// The name without its extension. `number` is the time in milliseconds since 1970.
    pub fn stem(self, kind: Kind, time: Time, number: &str) -> String {
        let Time {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = time;
        let date = format!("{year:04}-{month:02}-{day:02}");
        match self {
            Self::Named => format!("SnipRecord {date} {hour:02}.{minute:02}.{second:02}"),
            Self::DateTime => format!("{date} {hour:02}-{minute:02}-{second:02}"),
            Self::Compact => {
                format!("SnipRecord_{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
            }
            Self::Number => match kind {
                Kind::Picture => format!("snip-{number}"),
                Kind::Recording => format!("recording-{number}"),
            },
        }
    }
}

/// `name`, then `name (2)`, `name (3)` and so on, keeping the extension.
pub fn numbered(name: &str, attempt: u32) -> String {
    if attempt <= 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) => format!("{stem} ({attempt}).{extension}"),
        None => format!("{name} ({attempt})"),
    }
}

/// A path for a new recording: neither it nor a file made from it while recording exists.
pub fn unused_recording(folder: &Path, stem: &str) -> PathBuf {
    let mut attempt = 1;
    loop {
        let path = folder.join(numbered(&format!("{stem}.mp4"), attempt));
        let taken = ["mp4", "video.mp4", "mux.mp4", "m4a", "parts.txt"]
            .iter()
            .any(|extension| path.with_extension(extension).exists());
        if !taken {
            return path;
        }
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: Time = Time {
        year: 2026,
        month: 3,
        day: 5,
        hour: 9,
        minute: 4,
        second: 7,
    };

    #[test]
    fn every_format_gives_a_name_that_windows_allows() {
        let names: Vec<String> = NameFormat::ALL
            .into_iter()
            .map(|format| format.stem(Kind::Picture, TIME, "123"))
            .collect();
        assert_eq!(
            names,
            [
                "SnipRecord 2026-03-05 09.04.07",
                "2026-03-05 09-04-07",
                "SnipRecord_20260305_090407",
                "snip-123"
            ]
        );
        assert_eq!(
            NameFormat::Number.stem(Kind::Recording, TIME, "123"),
            "recording-123"
        );
        for name in names {
            assert!(!name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*', '\'']));
            assert!(!name.ends_with(['.', ' ']));
        }
    }

    #[test]
    fn a_taken_name_gets_a_number_before_the_extension() {
        assert_eq!(numbered("a 09.04.07.png", 1), "a 09.04.07.png");
        assert_eq!(numbered("a 09.04.07.png", 2), "a 09.04.07 (2).png");
        assert_eq!(numbered("c", 3), "c (3)");
    }

    #[test]
    fn a_recording_does_not_take_the_name_of_another_or_of_its_parts() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-names-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let stem = "SnipRecord 2026-03-05 09.04.07";
        let first = unused_recording(&folder, stem);
        assert_eq!(first, folder.join(format!("{stem}.mp4")));
        // The time of the day has dots, which must not be taken for the extension.
        assert_eq!(
            first.with_extension("video.mp4"),
            folder.join(format!("{stem}.video.mp4"))
        );
        std::fs::write(first.with_extension("video.mp4"), b"x").unwrap();
        let second = unused_recording(&folder, stem);
        assert_eq!(second, folder.join(format!("{stem} (2).mp4")));
        std::fs::write(&second, b"x").unwrap();
        assert_eq!(
            unused_recording(&folder, stem),
            folder.join(format!("{stem} (3).mp4"))
        );
        std::fs::remove_dir_all(folder).unwrap();
    }
}
