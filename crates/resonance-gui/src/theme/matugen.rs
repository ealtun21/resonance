//! Matugen / pywal colour file: where it lives, how it is read and how its slots map.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::color::Srgb;
use super::palette::{Palette, Scheme, Seeds};

/// Candidate files, first existing wins: ours next to the config, then pywal's cache.
fn files() -> Vec<PathBuf> {
    let mut candidates = vec![resonance_ipc::paths::config_dir().join("colors.json")];
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".cache/wal/colors.json"));
    }
    candidates
}

fn source() -> Option<PathBuf> {
    files().into_iter().find(|path| path.is_file())
}

/// Why there are no colours to take, for the user; `None` when there are.
pub(crate) fn problem() -> Option<String> {
    load()
        .is_none()
        .then(|| problem_with(&files(), std::env::var_os("HOME").as_ref().map(Path::new)))
}

fn problem_with(files: &[PathBuf], home: Option<&Path>) -> String {
    let name = |path: &PathBuf| match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    };
    files.iter().find(|path| path.is_file()).map_or_else(
        || {
            let names: Vec<_> = files.iter().map(name).collect();
            format!(
                "No colors file yet: Matugen (auto) looks for {}. Until there is one, it looks \
                 like Native (auto).",
                names.join(" or ")
            )
        },
        |path| {
            format!(
                "No colors found in {}. Until there are some, Matugen (auto) looks like \
                 Native (auto).",
                name(path)
            )
        },
    )
}

/// Modification time of the active colour file; a change means "reload".
pub(crate) fn source_mtime() -> Option<SystemTime> {
    std::fs::metadata(source()?).ok()?.modified().ok()
}

/// The quoted key before the nearest `:` in `before`.
fn preceding_key(before: &str) -> Option<&str> {
    let (head, _) = before.rsplit_once(':')?;
    let (head, _) = head.rsplit_once('"')?;
    head.rsplit_once('"').map(|(_, key)| key)
}

/// Collects `"key": "#rrggbb"` pairs. Not a JSON parser on purpose: templates differ too
/// much, so every `#` followed by six hex digits counts and the first use of a key wins.
fn parse_color_map(text: &str) -> HashMap<&str, Srgb> {
    let mut map = HashMap::new();
    for (at, _) in text.match_indices('#') {
        let Some(color) = text.get(at..at + 7).and_then(Srgb::parse_hex) else {
            continue;
        };
        if let Some(key) = text.get(..at).and_then(preceding_key) {
            map.entry(key).or_insert(color);
        }
    }
    map
}

/// The six colours a file contributes, after walking the slot fallbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slots {
    bg: Srgb,
    /// Without one the palette derives a text colour that suits the background.
    fg: Option<Srgb>,
    accent: Srgb,
    highlight: Srgb,
    boost: Srgb,
    cut: Srgb,
}

impl Slots {
    /// Files vary widely (sparse pywal, material tokens), so each slot tries a chain of keys.
    fn from_map(map: &HashMap<&str, Srgb>) -> Self {
        let find = |keys: &[&str]| keys.iter().find_map(|key| map.get(key).copied());
        let pick = |keys: &[&str], fallback: Srgb| find(keys).unwrap_or(fallback);
        let bg = pick(&["background", "color0", "surface"], Srgb::hex(0x0014_161a));
        let fg = find(&[
            "foreground",
            "color15",
            "color7",
            "onSurface",
            "onBackground",
        ]);
        let accent = pick(
            &[
                "color4", "color12", "color6", "color14", "primary", "color10", "color13", "color5",
            ],
            fg.unwrap_or(Srgb::hex(0x00dc_dce6)),
        );
        Self {
            bg,
            fg,
            accent,
            highlight: pick(
                &["color3", "color11", "color5", "color10", "secondary"],
                accent,
            ),
            boost: pick(&["color2", "color10"], Srgb::hex(0x0046_c85a)),
            cut: pick(&["color1", "color9"], Srgb::hex(0x00e1_5050)),
        }
    }

    fn palette(self) -> Palette {
        let scheme = if self.bg.mean() > 140 {
            Scheme::Light
        } else {
            Scheme::Dark
        };
        let tint = self.bg.to_oklch();
        Palette::derive(&Seeds {
            scheme,
            accent: self.accent,
            // A grey background has no usable hue; borrow the accent's.
            tint_hue: if tint.c > 0.004 {
                tint.h
            } else {
                self.accent.to_oklch().h
            },
            boost: self.boost,
            cut: self.cut,
            highlight: self.highlight,
            bg: Some(self.bg),
            text: self.fg,
        })
    }
}

fn palette_from_text(text: &str) -> Option<Palette> {
    let map = parse_color_map(text);
    (!map.is_empty()).then(|| Slots::from_map(&map).palette())
}

/// The palette from the active colour file, if there is a usable one.
pub(crate) fn load() -> Option<Palette> {
    palette_from_text(&std::fs::read_to_string(source()?).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYWAL: &str = r##"{
        "wallpaper": "/home/u/pic#1.png",
        "alpha": "100",
        "special": { "background": "#1a1b26", "foreground": "#c0caf5", "cursor": "#c0caf5" },
        "colors": {
            "color0": "#15161e", "color1": "#f7768e", "color2": "#9ece6a", "color3": "#e0af68",
            "color4": "#7aa2f7", "color5": "#bb9af7", "color6": "#7dcfff", "color7": "#a9b1d6",
            "color8": "#414868", "color15": "#c0caf5"
        }
    }"##;

    #[test]
    fn the_user_is_told_which_file_is_missing_or_empty() {
        let home = tempfile::tempdir().unwrap();
        let files = [".config/colors.json", ".cache/colors.json"].map(|f| home.path().join(f));
        let missing = problem_with(&files, Some(home.path()));
        assert!(missing.contains("looks for ~/.config/colors.json or ~/.cache/colors.json."));
        std::fs::create_dir(home.path().join(".cache")).unwrap();
        std::fs::write(&files[1], "{}").unwrap();
        let empty = problem_with(&files, Some(home.path()));
        assert!(empty.starts_with("No colors found in ~/.cache/colors.json."));
    }

    #[test]
    fn preceding_key_finds_the_nearest_quoted_name() {
        assert_eq!(preceding_key(r##"{"a": "#"##), Some("a"));
        assert_eq!(preceding_key(r#"{"a": "x", "color4" : ""#), Some("color4"));
        assert_eq!(preceding_key("no key here"), None);
        assert_eq!(preceding_key("bare: "), None);
    }

    #[test]
    fn parses_pywal_pairs_and_skips_non_colours() {
        let map = parse_color_map(PYWAL);
        assert_eq!(map.get("background"), Some(&Srgb::hex(0x001a_1b26)));
        assert_eq!(map.get("color4"), Some(&Srgb::hex(0x007a_a2f7)));
        assert_eq!(map.get("color15"), Some(&Srgb::hex(0x00c0_caf5)));
        assert!(!map.contains_key("wallpaper"), "#1.png is not a colour");
        assert_eq!(map.len(), 13);
    }

    #[test]
    fn first_occurrence_of_a_key_wins_and_alpha_digits_are_ignored() {
        let map = parse_color_map(r##"{"primary": "#112233ff", "primary": "#445566"}"##);
        assert_eq!(map.get("primary"), Some(&Srgb::hex(0x0011_2233)));
        assert!(parse_color_map(r##"{"short": "#123"}"##).is_empty());
        assert!(parse_color_map("").is_empty());
    }

    #[test]
    fn slot_mapping_follows_the_fallback_chains() {
        let slots = Slots::from_map(&parse_color_map(PYWAL));
        assert_eq!(slots.bg, Srgb::hex(0x001a_1b26));
        assert_eq!(slots.fg, Some(Srgb::hex(0x00c0_caf5)));
        assert_eq!(slots.accent, Srgb::hex(0x007a_a2f7));
        assert_eq!(slots.highlight, Srgb::hex(0x00e0_af68));
        assert_eq!(slots.boost, Srgb::hex(0x009e_ce6a));
        assert_eq!(slots.cut, Srgb::hex(0x00f7_768e));
    }

    #[test]
    fn sparse_and_material_files_still_resolve() {
        let material = r##"{"surface": "#141318", "onSurface": "#e6e1e9", "primary": "#cbbeff",
            "secondary": "#cac3dc"}"##;
        let slots = Slots::from_map(&parse_color_map(material));
        assert_eq!(slots.bg, Srgb::hex(0x0014_1318));
        assert_eq!(slots.fg, Some(Srgb::hex(0x00e6_e1e9)));
        assert_eq!(slots.accent, Srgb::hex(0x00cb_beff));
        assert_eq!(slots.highlight, Srgb::hex(0x00ca_c3dc));
        assert_eq!(slots.boost, Srgb::hex(0x0046_c85a));
        assert_eq!(slots.cut, Srgb::hex(0x00e1_5050));

        let only_fg = Slots::from_map(&parse_color_map(r##"{"foreground": "#eeeeee"}"##));
        assert_eq!(only_fg.accent, Srgb::hex(0x00ee_eeee));
        assert_eq!(only_fg.highlight, only_fg.accent);
        assert_eq!(only_fg.bg, Srgb::hex(0x0014_161a));
    }

    #[test]
    fn scheme_follows_the_background_brightness() {
        let dark = palette_from_text(PYWAL).unwrap();
        assert_eq!(dark.scheme, Scheme::Dark);
        assert_eq!(dark.bg, Srgb::hex(0x001a_1b26));
        assert_eq!(dark.text, Srgb::hex(0x00c0_caf5));
        assert_eq!(dark.accent, Srgb::hex(0x007a_a2f7));

        let light =
            palette_from_text(r##"{"background": "#f5f5f5", "foreground": "#202020"}"##).unwrap();
        assert_eq!(light.scheme, Scheme::Light);
        assert!(light.neutral.s100.luminance() < light.neutral.s900.luminance());
        assert!(palette_from_text("{}").is_none());
    }

    #[test]
    fn text_is_readable_when_the_file_names_no_foreground() {
        for background in ["#f5f5f5", "#101014"] {
            let file = format!(r##"{{"background": "{background}", "color4": "#3060c0"}}"##);
            let palette = palette_from_text(&file).unwrap();
            let ratio = palette.text.contrast(palette.bg);
            assert!(ratio > 7.0, "{background}: {ratio:.2}");
        }
    }
}
