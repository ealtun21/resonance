//! The desktop's accent colour and light/dark preference, for the Native themes.

use gpui::{App, WindowAppearance};

use super::color::Srgb;
use super::palette::Scheme;

/// Breeze blue: used when the desktop reports no accent, or an unusable one.
const FALLBACK_ACCENT: Srgb = Srgb::new(61, 174, 233);

/// Some Windows setups report a near-black accent that would hide every fill on a dark base.
fn usable_accent(accent: Srgb) -> bool {
    accent.r.max(accent.g).max(accent.b) >= 48
}

/// The accent the Native themes are built around.
pub(crate) fn accent() -> Srgb {
    system_accent()
        .filter(|accent| usable_accent(*accent))
        .unwrap_or(FALLBACK_ACCENT)
}

/// The desktop's scheme. KDE's colour scheme file wins when present; otherwise the
/// toolkit's own notion (desktop portal on Linux, native on macOS and Windows).
pub(crate) fn scheme(cx: &App) -> Scheme {
    if let Some(dark) = desktop_is_dark() {
        return if dark { Scheme::Dark } else { Scheme::Light };
    }
    match cx.window_appearance() {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Scheme::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Scheme::Light,
    }
}

/// Modification time of the desktop's colour scheme file; a change means "look again".
#[cfg(target_os = "linux")]
pub(crate) fn source_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(kde::path()?).ok()?.modified().ok()
}

/// Only KDE has a colour scheme file to watch.
#[cfg(not(target_os = "linux"))]
pub(crate) const fn source_mtime() -> Option<std::time::SystemTime> {
    None
}

#[cfg(target_os = "linux")]
fn system_accent() -> Option<Srgb> {
    let globals = kde::globals()?;
    // Plasma 5.23+ stores a user accent; otherwise the scheme's selection colour is it.
    kde::color(&globals, "General", "AccentColor")
        .or_else(|| kde::color(&globals, "Colors:Selection", "BackgroundNormal"))
}

#[cfg(target_os = "linux")]
fn desktop_is_dark() -> Option<bool> {
    let globals = kde::globals()?;
    kde::color(&globals, "Colors:Window", "BackgroundNormal").map(|bg| bg.mean() < 128)
}

#[cfg(target_os = "linux")]
mod kde {
    use super::Srgb;
    use std::path::PathBuf;

    pub(super) fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("kdeglobals"))
    }

    pub(super) fn globals() -> Option<String> {
        std::fs::read_to_string(path()?).ok()
    }

    /// `key=R,G,B` inside the INI `[section]`.
    pub(super) fn color(text: &str, section: &str, key: &str) -> Option<Srgb> {
        let header = format!("[{section}]");
        text.lines()
            .skip_while(|line| line.trim() != header)
            .skip(1)
            .take_while(|line| !line.trim_start().starts_with('['))
            .find_map(|line| {
                let value = line.trim().strip_prefix(key)?.strip_prefix('=')?;
                let mut channels = value.split(',').map(|part| part.trim().parse::<u8>());
                Some(Srgb::new(
                    channels.next()?.ok()?,
                    channels.next()?.ok()?,
                    channels.next()?.ok()?,
                ))
            })
    }
}

/// A `HKCU` value through `reg query` (no console window), as its last whitespace field.
#[cfg(target_os = "windows")]
fn reg_query(path: &str, value: &str) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("reg")
        .args(["query", path, "/v", value])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = text
        .lines()
        .find(|line| line.contains(value))?
        .split_whitespace()
        .last()?;
    u32::from_str_radix(field.trim_start_matches("0x"), 16).ok()
}

#[cfg(target_os = "windows")]
fn system_accent() -> Option<Srgb> {
    // DWM AccentColor is 0xAABBGGRR.
    let abgr = reg_query(r"HKCU\Software\Microsoft\Windows\DWM", "AccentColor")?;
    let [r, g, b, _] = abgr.to_le_bytes();
    Some(Srgb::new(r, g, b))
}

#[cfg(target_os = "macos")]
#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the other platforms, where the lookup can fail"
)]
fn system_accent() -> Option<Srgb> {
    // AppleAccentColor: -1 graphite, 0 red .. 6 pink; absent means the default blue.
    let index = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleAccentColor"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<i32>()
                .ok()
        });
    Some(match index {
        Some(-1) => Srgb::new(140, 140, 148),
        Some(0) => Srgb::new(255, 82, 89),
        Some(1) => Srgb::new(247, 143, 42),
        Some(2) => Srgb::new(245, 200, 50),
        Some(3) => Srgb::new(98, 189, 62),
        Some(5) => Srgb::new(150, 90, 225),
        Some(6) => Srgb::new(245, 100, 170),
        _ => Srgb::new(10, 110, 235),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn system_accent() -> Option<Srgb> {
    None
}

/// Only KDE keeps its own answer; elsewhere the toolkit's appearance is authoritative.
#[cfg(not(target_os = "linux"))]
const fn desktop_is_dark() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_usability_rejects_near_black() {
        assert!(!usable_accent(Srgb::new(0, 0, 0)));
        assert!(!usable_accent(Srgb::new(20, 18, 24)));
        assert!(usable_accent(Srgb::new(61, 174, 233)));
        assert!(usable_accent(Srgb::new(48, 0, 0)));
        assert!(usable_accent(Srgb::new(200, 200, 200)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kde_colours_are_read_from_their_section_only() {
        let text = "[Colors:Selection]\nBackgroundNormal=61,174,233\n\n[General]\n\
                    AccentColor = 1,2,3\nAccentColor=146,110,228\n[Colors:Window]\n\
                    BackgroundNormal=32,35,38\nForegroundNormal=252,252,252\n";
        assert_eq!(
            kde::color(text, "General", "AccentColor"),
            Some(Srgb::new(146, 110, 228))
        );
        assert_eq!(
            kde::color(text, "Colors:Selection", "BackgroundNormal"),
            Some(Srgb::new(61, 174, 233))
        );
        assert_eq!(
            kde::color(text, "Colors:Window", "BackgroundNormal"),
            Some(Srgb::new(32, 35, 38))
        );
        assert_eq!(kde::color(text, "General", "BackgroundNormal"), None);
        assert_eq!(kde::color(text, "Missing", "AccentColor"), None);
        assert_eq!(
            kde::color("[General]\nAccentColor=1,2\n", "General", "AccentColor"),
            None
        );
    }
}
