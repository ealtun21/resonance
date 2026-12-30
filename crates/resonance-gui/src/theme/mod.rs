//! Themes and design tokens.
//!
//! A [`Theme`] names a look; [`Tokens`] is that look resolved into everything widgets and
//! pages read. The active tokens live in a gpui global: read them with `cx.theme()`
//! ([`ActiveTheme`]) and switch with [`set_theme`], which redraws every window.
//! Pages never write a literal colour, size or font: a missing role is added to
//! [`tokens`] instead.

mod color;
mod fonts;
mod matugen;
mod native;
mod palette;
mod tokens;

use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use gpui::{App, Global, Hsla, Task, WindowAppearance};

pub(crate) use color::{
    GAIN_LIMIT_DB, Oklab, Oklch, Srgb, contrast_color, freq_color, gain_color, lerp_color,
};
pub(crate) use palette::{Palette, Ramp, Scheme};
pub(crate) use tokens::{
    ControlSize, Family, Heights, Motion, Radii, Sizes, Space, TextRole, TextSpec, TextStyleExt,
    Tint, Tokens,
};

/// A selectable look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum Theme {
    /// The mockup's own look; what a fresh install starts with.
    #[default]
    Nocturne,
    /// Desktop accent, following the desktop's light / dark setting live.
    NativeAuto,
    NativeDark,
    NativeLight,
    BreezeDark,
    Gruvbox,
    Nord,
    Matrix,
    Light,
    /// Colours from a matugen / pywal file, reloaded when it changes.
    MatugenAuto,
}

impl Theme {
    /// Every theme, in menu order.
    pub(crate) const ALL: [Self; 10] = [
        Self::Nocturne,
        Self::NativeAuto,
        Self::NativeDark,
        Self::NativeLight,
        Self::BreezeDark,
        Self::Gruvbox,
        Self::Nord,
        Self::Matrix,
        Self::Light,
        Self::MatugenAuto,
    ];

    /// The name shown in Setup and stored in settings (the old GUI's labels, unchanged).
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Nocturne => "Nocturne",
            Self::NativeAuto => "Native (auto)",
            Self::NativeDark => "Native Dark",
            Self::NativeLight => "Native Light",
            Self::BreezeDark => "Breeze Dark",
            Self::Gruvbox => "Gruvbox",
            Self::Nord => "Nord",
            Self::Matrix => "Matrix",
            Self::Light => "Light",
            Self::MatugenAuto => "Matugen (auto)",
        }
    }

    /// The theme stored as `label`, if it is one of ours.
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.label() == label)
    }

    /// The dot shown next to the theme's name in the picker.
    pub(crate) fn swatch(self) -> Hsla {
        match self {
            Self::Nocturne => palette::NOCTURNE.accent,
            Self::NativeAuto => palette::NOCTURNE.neutral.s500,
            Self::NativeDark | Self::NativeLight => Srgb::hex(0x000a_6eeb),
            Self::BreezeDark => palette::BREEZE_DARK.accent,
            Self::Gruvbox => palette::GRUVBOX.accent,
            Self::Nord => palette::NORD.accent,
            Self::Matrix => palette::MATRIX.accent,
            Self::Light => palette::LIGHT.accent,
            Self::MatugenAuto => Srgb::hex(0x00c9_a15c),
        }
        .into()
    }

    /// Whether the look depends on something outside the program that can change.
    const fn is_live(self) -> bool {
        match self {
            Self::NativeAuto | Self::MatugenAuto => true,
            Self::Nocturne
            | Self::NativeDark
            | Self::NativeLight
            | Self::BreezeDark
            | Self::Gruvbox
            | Self::Nord
            | Self::Matrix
            | Self::Light => false,
        }
    }

    fn palette(self, cx: &App) -> Palette {
        match self {
            Self::Nocturne => palette::NOCTURNE,
            Self::NativeAuto => Palette::native(native::scheme(cx), native::accent()),
            Self::NativeDark => Palette::native(Scheme::Dark, native::accent()),
            Self::NativeLight => Palette::native(Scheme::Light, native::accent()),
            Self::BreezeDark => palette::BREEZE_DARK,
            Self::Gruvbox => palette::GRUVBOX,
            Self::Nord => palette::NORD,
            Self::Matrix => palette::MATRIX,
            Self::Light => palette::LIGHT,
            // No colour file: look like Native (auto), as before.
            Self::MatugenAuto => matugen::load().unwrap_or_else(|| Self::NativeAuto.palette(cx)),
        }
    }

    /// The tokens of this theme right now, for an interface `scale` times as large.
    pub(crate) fn resolve(self, scale: f32, cx: &App) -> Tokens {
        Tokens::resolve(&self.palette(cx)).at_scale(scale)
    }
}

/// What a live theme depends on; a change means "resolve again".
#[derive(Debug, Clone, Copy, PartialEq)]
struct Watched {
    colour_file: Option<SystemTime>,
    desktop_file: Option<SystemTime>,
    appearance: WindowAppearance,
}

impl Watched {
    fn now(cx: &App) -> Self {
        Self {
            colour_file: matugen::source_mtime(),
            desktop_file: native::source_mtime(),
            appearance: cx.window_appearance(),
        }
    }
}

struct State {
    theme: Theme,
    tokens: Tokens,
    watched: Watched,
    /// Dropping it stops the polling.
    _watcher: Option<Task<()>>,
}

impl Global for State {}

/// How often a live theme checks its sources (the old GUI's matugen interval).
const POLL_INTERVAL: Duration = Duration::from_millis(250);

static FALLBACK: LazyLock<Tokens> = LazyLock::new(Tokens::default);

/// `cx.theme()`: the active design tokens.
pub(crate) trait ActiveTheme {
    fn theme(&self) -> &Tokens;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Tokens {
        self.try_global::<State>()
            .map_or(&*FALLBACK, |state| &state.tokens)
    }
}

/// Registers the embedded fonts and activates `theme`. Call once at startup.
pub(crate) fn init(theme: Theme, cx: &mut App) -> gpui::Result<()> {
    let fonts = fonts::register(cx);
    set_theme(theme, cx);
    fonts
}

/// The theme the user picked.
pub(crate) fn current(cx: &App) -> Theme {
    cx.try_global::<State>()
        .map_or_else(Theme::default, |state| state.theme)
}

/// Switches the theme, at the same zoom, and redraws every window.
pub(crate) fn set_theme(theme: Theme, cx: &mut App) {
    let state = State {
        theme,
        tokens: theme.resolve(cx.theme().scale, cx),
        watched: Watched::now(cx),
        _watcher: theme.is_live().then(|| watch(cx)),
    };
    cx.set_global(state);
    cx.refresh_windows();
}

/// Zooms the interface to `scale` (1.0 is 100 %) and redraws every window.
pub(crate) fn set_scale(scale: f32, cx: &mut App) {
    let tokens = current(cx).resolve(scale, cx);
    if cx.has_global::<State>() {
        cx.global_mut::<State>().tokens = tokens;
        cx.refresh_windows();
    }
}

fn watch(cx: &App) -> Task<()> {
    cx.spawn(async |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            cx.update(reload_if_changed);
        }
    })
}

fn reload_if_changed(cx: &mut App) {
    let now = Watched::now(cx);
    let Some(state) = cx.try_global::<State>() else {
        return;
    };
    if state.watched == now {
        return;
    }
    let tokens = state.theme.resolve(state.tokens.scale, cx);
    let state = cx.global_mut::<State>();
    state.watched = now;
    state.tokens = tokens;
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_round_trip() {
        for theme in Theme::ALL {
            assert_eq!(Theme::from_label(theme.label()), Some(theme));
        }
    }

    #[test]
    fn old_saved_labels_still_import() {
        for (label, theme) in [
            ("Native (auto)", Theme::NativeAuto),
            ("Native Dark", Theme::NativeDark),
            ("Native Light", Theme::NativeLight),
            ("Breeze Dark", Theme::BreezeDark),
            ("Gruvbox", Theme::Gruvbox),
            ("Nord", Theme::Nord),
            ("Matrix", Theme::Matrix),
            ("Light", Theme::Light),
            ("Matugen (auto)", Theme::MatugenAuto),
        ] {
            assert_eq!(Theme::from_label(label), Some(theme));
        }
        assert_eq!(Theme::from_label("Solarized"), None);
        assert_eq!(Theme::from_label("nord"), None);
        assert_eq!(Theme::default(), Theme::Nocturne);
    }

    #[test]
    fn only_the_auto_themes_poll() {
        let live: Vec<_> = Theme::ALL.into_iter().filter(|t| t.is_live()).collect();
        assert_eq!(live, [Theme::NativeAuto, Theme::MatugenAuto]);
    }
}
