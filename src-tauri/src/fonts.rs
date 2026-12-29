//! The font families installed in Windows, for text in the editor. Read with DirectWrite,
//! whose family names are nearly always those the WebView draws with; the page leaves out the
//! others (`components/editor/fonts.ts`). Nothing is downloaded.

use serde::Serialize;
use windows::{
    core::{w, Result},
    Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteFontFamily, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    },
};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Family {
    name: String,
    /// It has Thai letters of its own.
    thai: bool,
}

/// Whether a family is of use for text: not a symbol or icon font, and not a variant for
/// vertical writing.
fn listed(name: &str, symbol: bool, latin: bool, thai: bool) -> bool {
    !name.is_empty() && !name.starts_with('@') && !symbol && (latin || thai)
}

/// The family, or `None` if it is not listed.
fn family(found: &IDWriteFontFamily) -> Result<Option<Family>> {
    // SAFETY: the buffer is as long as the name it is given for, with its end.
    unsafe {
        let font = found.GetFirstMatchingFont(
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        )?;
        let names = found.GetFamilyNames()?;
        let (mut index, mut exists) = (0, Default::default());
        names.FindLocaleName(w!("en-us"), &mut index, &mut exists)?;
        if !exists.as_bool() {
            index = 0;
        }
        let mut name = vec![0; names.GetStringLength(index)? as usize + 1];
        names.GetString(index, &mut name)?;
        name.pop();
        let name = String::from_utf16_lossy(&name);
        let has = |letter: char| {
            font.HasCharacter(u32::from(letter))
                .map(|has| has.as_bool())
        };
        let thai = has('ก')?;
        Ok(
            listed(&name, font.IsSymbolFont().as_bool(), has('a')?, thai)
                .then_some(Family { name, thai }),
        )
    }
}

fn installed() -> Result<Vec<Family>> {
    // SAFETY: the factory and the collection are released when dropped.
    let collection = unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        // Also fonts installed since the app started.
        factory.GetSystemFontCollection(&mut collection, true)?;
        collection
    };
    let Some(collection) = collection else {
        return Ok(Vec::new());
    };
    // SAFETY: the indexes are within the count.
    let mut families: Vec<Family> = (0..unsafe { collection.GetFontFamilyCount() })
        // A font that cannot be read is left out, not the whole list.
        .filter_map(|index| family(&unsafe { collection.GetFontFamily(index) }.ok()?).ok()?)
        .collect();
    families.sort_by_key(|family| family.name.to_lowercase());
    families.dedup_by(|a, b| a.name == b.name);
    Ok(families)
}

#[tauri::command(async)]
pub fn list_fonts() -> std::result::Result<Vec<Family>, String> {
    installed().map_err(|error| format!("The fonts could not be read: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_icon_and_vertical_fonts_are_not_listed() {
        assert!(listed("Segoe UI", false, true, false));
        assert!(listed("Only Thai", false, false, true));
        assert!(!listed("Wingdings", true, true, false));
        assert!(!listed("Icons", false, false, false));
        assert!(!listed("@MS Gothic", false, true, false));
        assert!(!listed("", false, true, true));
    }

    #[test]
    fn the_installed_families_are_read_in_order_and_thai_ones_are_marked() {
        let families = installed().unwrap();
        let find = |name: &str| families.iter().find(|family| family.name == name);
        assert!(!find("Consolas").unwrap().thai);
        assert!(find("Tahoma").unwrap().thai);
        assert!(find("Wingdings").is_none() && find("Webdings").is_none());
        assert!(families
            .windows(2)
            .all(|pair| pair[0].name.to_lowercase() <= pair[1].name.to_lowercase()));
    }
}
