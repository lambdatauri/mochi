//! The accent color the user picked in the operating system (ADR 0017).

use loupe_core::theme::{AccentPalette, Rgb};

/// The system accent palette, or `None` where the platform does not expose
/// one or it cannot be read.
#[must_use]
pub fn system_accent_palette() -> Option<AccentPalette> {
    read()
}

/// `Explorer\Accent\AccentPalette`: eight RGBA entries from lightest to
/// darkest; the first seven are the accent shades.
#[must_use]
pub fn parse_accent_palette(bytes: &[u8]) -> Option<AccentPalette> {
    if bytes.len() < 28 {
        return None;
    }
    let mut shades = [Rgb::new(0, 0, 0); 7];
    for (shade, entry) in shades.iter_mut().zip(bytes.chunks_exact(4)) {
        *shade = Rgb::new(entry[0], entry[1], entry[2]);
    }
    Some(AccentPalette { shades })
}

/// `DWM\AccentColor`: `0xAABBGGRR`.
#[must_use]
pub fn parse_accent_dword(value: u32) -> AccentPalette {
    let [r, g, b, _] = value.to_le_bytes();
    AccentPalette::from_base(Rgb::new(r, g, b))
}

#[cfg(windows)]
fn read() -> Option<AccentPalette> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let user = RegKey::predef(HKEY_CURRENT_USER);
    user.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent")
        .and_then(|key| key.get_raw_value("AccentPalette"))
        .ok()
        .and_then(|value| parse_accent_palette(&value.bytes))
        .or_else(|| {
            user.open_subkey(r"Software\Microsoft\Windows\DWM")
                .and_then(|key| key.get_value::<u32, _>("AccentColor"))
                .ok()
                .map(parse_accent_dword)
        })
}

#[cfg(not(windows))]
const fn read() -> Option<AccentPalette> {
    None
}

#[cfg(test)]
mod tests {
    use loupe_core::theme::{AccentPalette, Rgb};

    use super::{parse_accent_dword, parse_accent_palette};

    #[test]
    fn palette_bytes_are_rgba_from_lightest_to_darkest() {
        let bytes: Vec<u8> = (0u8..8)
            .flat_map(|index| [index, 10 + index, 20 + index, 0xff])
            .collect();
        let palette = parse_accent_palette(&bytes).unwrap();
        assert_eq!(palette.shades[0], Rgb::new(0, 10, 20));
        assert_eq!(palette.shades[AccentPalette::BASE], Rgb::new(3, 13, 23));
        assert_eq!(palette.shades[6], Rgb::new(6, 16, 26));
        assert_eq!(parse_accent_palette(&bytes[..27]), None);
    }

    #[test]
    fn dword_is_abgr() {
        let palette = parse_accent_dword(0xffd4_7800);
        assert_eq!(
            palette.shades[AccentPalette::BASE],
            Rgb::new(0x00, 0x78, 0xd4)
        );
    }
}
