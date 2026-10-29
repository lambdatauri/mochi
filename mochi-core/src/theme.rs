//! Operating-system accent colors, chosen so the interface keeps WCAG AA
//! contrast in both themes (plan §7.3, ADR 0017).

/// An sRGB color.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `#rrggbb`.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// WCAG 2.x relative luminance.
    #[must_use]
    pub fn relative_luminance(self) -> f64 {
        let channel = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// Linear blend toward `other` by `amount` in `0.0..=1.0`.
    #[must_use]
    fn mix(self, other: Self, amount: f64) -> Self {
        let blend = |from: u8, to: u8| {
            let value = f64::from(from) + (f64::from(to) - f64::from(from)) * amount;
            // Clamped to the u8 range before the cast.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let value = value.round().clamp(0.0, 255.0) as u8;
            value
        };
        Self::new(
            blend(self.r, other.r),
            blend(self.g, other.g),
            blend(self.b, other.b),
        )
    }
}

/// WCAG 2.x contrast ratio, from 1.0 to 21.0.
#[must_use]
pub fn contrast_ratio(first: Rgb, second: Rgb) -> f64 {
    let (a, b) = (first.relative_luminance(), second.relative_luminance());
    let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
    (lighter + 0.05) / (darker + 0.05)
}

/// WCAG AA for normal text.
pub const MIN_CONTRAST: f64 = 4.5;

const BLACK: Rgb = Rgb::new(0, 0, 0);
const WHITE: Rgb = Rgb::new(255, 255, 255);

/// Accent shades from lightest to darkest; the middle one is the accent the
/// user picked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccentPalette {
    pub shades: [Rgb; 7],
}

impl AccentPalette {
    pub const BASE: usize = 3;

    /// Derive lighter and darker shades when the system reports one color.
    #[must_use]
    pub fn from_base(base: Rgb) -> Self {
        let mut shades = [base; 7];
        for (step, amount) in [(1, 0.25), (2, 0.5), (3, 0.75)] {
            shades[Self::BASE - step] = base.mix(WHITE, amount);
            shades[Self::BASE + step] = base.mix(BLACK, amount);
        }
        Self { shades }
    }
}

/// Accent and the text color drawn on it, for one theme.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeAccent {
    pub accent: Rgb,
    pub contrast_text: Rgb,
}

/// Backgrounds the accent is drawn on; they mirror `--bg`, `--surface`, and
/// `--surface-2` in `ui/src/styles.css`.
pub const DARK_BACKGROUNDS: [Rgb; 3] = [
    Rgb::new(0x12, 0x13, 0x15),
    Rgb::new(0x1a, 0x1c, 0x1f),
    Rgb::new(0x28, 0x2b, 0x30),
];
pub const LIGHT_BACKGROUNDS: [Rgb; 3] = [
    Rgb::new(0xf4, 0xf2, 0xee),
    Rgb::new(0xff, 0xfe, 0xfa),
    Rgb::new(0xec, 0xe9, 0xe2),
];

/// The shade closest to the user's accent that reaches AA contrast on every
/// background, moving lighter on dark themes and darker on light ones.
/// `None` means no shade qualifies and the built-in accent should stay.
#[must_use]
pub fn pick_accent(palette: &AccentPalette, backgrounds: &[Rgb]) -> Option<ThemeAccent> {
    let dark = backgrounds
        .iter()
        .all(|background| background.relative_luminance() < 0.5);
    let order: Vec<usize> = if dark {
        (0..=AccentPalette::BASE).rev().collect()
    } else {
        (AccentPalette::BASE..palette.shades.len()).collect()
    };
    order.into_iter().find_map(|index| {
        let accent = palette.shades[index];
        let readable = backgrounds
            .iter()
            .all(|background| contrast_ratio(accent, *background) >= MIN_CONTRAST);
        let contrast_text = [BLACK, WHITE]
            .into_iter()
            .max_by(|a, b| contrast_ratio(accent, *a).total_cmp(&contrast_ratio(accent, *b)))?;
        (readable && contrast_ratio(accent, contrast_text) >= MIN_CONTRAST).then_some(ThemeAccent {
            accent,
            contrast_text,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{
        AccentPalette, DARK_BACKGROUNDS, LIGHT_BACKGROUNDS, MIN_CONTRAST, Rgb, contrast_ratio,
        pick_accent,
    };

    #[test]
    fn contrast_matches_wcag_reference_values() {
        let ratio = contrast_ratio(Rgb::new(0, 0, 0), Rgb::new(255, 255, 255));
        assert!((ratio - 21.0).abs() < 1e-9);
        assert!((contrast_ratio(Rgb::new(1, 2, 3), Rgb::new(1, 2, 3)) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn windows_blue_gets_a_readable_shade_in_both_themes() {
        let blue = Rgb::new(0x00, 0x78, 0xd4);
        let palette = AccentPalette::from_base(blue);
        let light = pick_accent(&palette, &LIGHT_BACKGROUNDS).unwrap();
        assert_eq!(light.contrast_text, Rgb::new(255, 255, 255));
        let dark = pick_accent(&palette, &DARK_BACKGROUNDS).unwrap();
        assert!(dark.accent.relative_luminance() > blue.relative_luminance());
        for (accent, backgrounds) in [(light, LIGHT_BACKGROUNDS), (dark, DARK_BACKGROUNDS)] {
            for background in backgrounds {
                assert!(contrast_ratio(accent.accent, background) >= MIN_CONTRAST);
            }
            assert!(contrast_ratio(accent.accent, accent.contrast_text) >= MIN_CONTRAST);
        }
    }

    #[test]
    fn a_shade_that_already_passes_is_used_unchanged() {
        let navy = Rgb::new(0x1f, 0x3a, 0x70);
        let light = pick_accent(&AccentPalette::from_base(navy), &LIGHT_BACKGROUNDS).unwrap();
        assert_eq!(light.accent, navy);
    }

    #[test]
    fn yellow_is_darkened_on_light_backgrounds() {
        let palette = AccentPalette::from_base(Rgb::new(0xff, 0xd7, 0x00));
        let light = pick_accent(&palette, &LIGHT_BACKGROUNDS).unwrap();
        assert!(
            light.accent.relative_luminance() < Rgb::new(0xff, 0xd7, 0x00).relative_luminance()
        );
        for background in LIGHT_BACKGROUNDS {
            assert!(contrast_ratio(light.accent, background) >= MIN_CONTRAST);
        }
        assert!(contrast_ratio(light.accent, light.contrast_text) >= MIN_CONTRAST);
    }

    #[test]
    fn unusable_palette_keeps_the_built_in_accent() {
        let grey = Rgb::new(0x80, 0x80, 0x80);
        let palette = AccentPalette { shades: [grey; 7] };
        assert_eq!(pick_accent(&palette, &LIGHT_BACKGROUNDS), None);
        assert_eq!(pick_accent(&palette, &DARK_BACKGROUNDS), None);
    }

    #[test]
    fn hex_is_lowercase_rrggbb() {
        assert_eq!(Rgb::new(0x0a, 0xbc, 0xff).to_hex(), "#0abcff");
    }
}
