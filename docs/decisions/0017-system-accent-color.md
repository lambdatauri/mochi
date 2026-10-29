# ADR 0017: System accent color and read-only tags in the detail panel

Status: accepted.

## Context

The owner asked for the interface to use the system's colors and to see an image's tags when it is selected. The System theme already followed the OS light/dark preference; the accent was a fixed amber, and the detail panel showed no annotations.

## Decision

- `mochi-platform` reads the Windows accent palette from `HKCU\...\Explorer\Accent\AccentPalette` (seven shades, lightest to darkest), falling back to `DWM\AccentColor` with derived shades. It uses `winreg`, keeping the crate free of `unsafe`. Other platforms report none.
- `mochi-core::theme` picks, per theme, the shade closest to the user's accent that reaches 4.5:1 against `--bg`, `--surface`, and `--surface-2`, plus black or white text at 4.5:1 on it. If none qualifies, that theme keeps the built-in accent.
- `get_system_accent` returns the choice; the UI sets `--sys-accent-*` on the root element and the theme tokens use them with the built-in values as fallback. It applies to System, Light, and Dark, and is read once per launch.
- `get_asset` now includes the effective description, tags with their origins, and categories, projected from the stored layers so the panel never lags a dirty projection. The detail panel shows them read-only; editing in place (plan §7.3) remains future work.

## Consequences

- Changing the Windows accent takes effect on the next launch.
- macOS and Linux keep the built-in accent until a reader is added there.
