//! The colour mode, as far as Windows and the start of a page need it: the background and the
//! title bar of each window, and the mode a page has before its first paint. The colours
//! themselves are in src/styles/theme.css.

use serde::{Deserialize, Serialize};
use tauri::{window::Color, AppHandle, Manager, Theme};

use crate::{menu, settings::SettingsState};

/// Anything that is not a mode, as from a later version or a hand edit, is Light. It must
/// not make the settings file count as damaged.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "serde_json::Value")]
pub enum Mode {
    #[default]
    Light,
    Grey,
    Dark,
}

impl From<serde_json::Value> for Mode {
    fn from(value: serde_json::Value) -> Self {
        match value.as_str() {
            Some("grey") => Self::Grey,
            Some("dark") => Self::Dark,
            _ => Self::Light,
        }
    }
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Grey => "grey",
            Self::Dark => "dark",
        }
    }

    /// --bg and --panel of the mode in styles/theme.css.
    const fn tones(self) -> (u32, u32) {
        match self {
            Self::Light => (0xf3f4f5, 0xffffff),
            Self::Grey => (0xb4b9bf, 0xd7dade),
            Self::Dark => (0x1f2123, 0x2b2e31),
        }
    }

    pub fn background(self) -> Color {
        color(self.tones().0)
    }

    pub fn panel(self) -> Color {
        color(self.tones().1)
    }

    /// Of the title bar and frame, whatever theme Windows has.
    pub fn window_theme(self) -> Theme {
        match self {
            Self::Dark => Theme::Dark,
            Self::Light | Self::Grey => Theme::Light,
        }
    }

    /// Runs before the page does; index.html puts it on the page before the first paint.
    pub fn script(self) -> String {
        format!("window.__SNIP_THEME__ = '{}'", self.name())
    }
}

fn color(rgb: u32) -> Color {
    let [_, red, green, blue] = rgb.to_be_bytes();
    Color(red, green, blue, 0xff)
}

/// The mode in use.
pub fn mode(app: &AppHandle) -> Mode {
    app.state::<SettingsState>().options().appearance
}

/// Gives every window that exists the mode in use, without loading its page again. A window
/// made later gets it from `script`.
pub fn apply(app: &AppHandle) {
    let mode = mode(app);
    // The session storage is for a page that is loaded again: its `script` is still the one
    // of the start.
    let page = format!(
        "sessionStorage.setItem('sniprecord.theme', '{0}'); \
         document.documentElement.dataset.theme = '{0}'",
        mode.name()
    );
    for (label, window) in app.webview_windows() {
        let _ = window.set_theme(Some(mode.window_theme()));
        let _ = window.set_background_color(Some(if label == menu::LABEL {
            mode.panel()
        } else {
            mode.background()
        }));
        let _ = window.eval(&page);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_names_are_modes() {
        for mode in [Mode::Light, Mode::Grey, Mode::Dark] {
            let text = serde_json::to_string(&mode).unwrap();
            assert_eq!(text, format!("\"{}\"", mode.name()));
            assert_eq!(serde_json::from_str::<Mode>(&text).unwrap(), mode);
        }
        for other in [
            r#""gray""#,
            r#""Dark""#,
            r#""auto""#,
            "5",
            "null",
            "{}",
            "[]",
        ] {
            assert_eq!(serde_json::from_str::<Mode>(other).unwrap(), Mode::Light);
        }
    }

    #[test]
    fn only_dark_has_a_dark_title_bar() {
        assert_eq!(Mode::Light.window_theme(), Theme::Light);
        assert_eq!(Mode::Grey.window_theme(), Theme::Light);
        assert_eq!(Mode::Dark.window_theme(), Theme::Dark);
        assert_eq!(Mode::Dark.background(), Color(0x1f, 0x21, 0x23, 0xff));
    }
}
