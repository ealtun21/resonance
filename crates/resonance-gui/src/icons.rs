//! The embedded icon set: Phosphor 2.1.1 (MIT, see `assets/icons/LICENSE-phosphor.txt`)
//! plus the brand glyph. Icons are monochrome masks tinted at paint time.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Styled, Window, svg,
};

use crate::theme::ActiveTheme;

macro_rules! icons {
    ($($variant:ident => $file:literal,)+) => {
        /// One variant per embedded SVG, named after its file (`-fill` is the filled weight).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum Icon {
            $($variant,)+
        }

        impl Icon {
            /// Every icon, for the gallery and the table test.
            pub(crate) const ALL: &[Self] = &[$(Self::$variant,)+];

            /// The asset path the icon is served under.
            pub(crate) const fn path(self) -> &'static str {
                match self {
                    $(Self::$variant => concat!("icons/", $file, ".svg"),)+
                }
            }

            const fn data(self) -> &'static [u8] {
                match self {
                    $(Self::$variant => {
                        include_bytes!(concat!("../assets/icons/", $file, ".svg"))
                    })+
                }
            }
        }
    };
}

icons! {
    AppWindow => "app-window",
    ArrowClockwise => "arrow-clockwise",
    ArrowCounterClockwise => "arrow-counter-clockwise",
    ArrowDown => "arrow-down",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    ArrowSquareOut => "arrow-square-out",
    ArrowUp => "arrow-up",
    ArrowsClockwise => "arrows-clockwise",
    ArrowsLeftRight => "arrows-left-right",
    ArrowsOut => "arrows-out",
    Bluetooth => "bluetooth",
    BookmarkSimple => "bookmark-simple",
    BookmarkSimpleFill => "bookmark-simple-fill",
    Bookmarks => "bookmarks",
    BrandWave => "brand-wave",
    CaretDown => "caret-down",
    CaretLeft => "caret-left",
    CaretRight => "caret-right",
    CaretUp => "caret-up",
    ChartLine => "chart-line",
    ChatCircleText => "chat-circle-text",
    Check => "check",
    CheckCircle => "check-circle",
    CheckCircleFill => "check-circle-fill",
    CircleNotch => "circle-notch",
    CirclesThree => "circles-three",
    ClockCounterClockwise => "clock-counter-clockwise",
    Coffee => "coffee",
    Copy => "copy",
    CopySimple => "copy-simple",
    Crosshair => "crosshair",
    CubeTransparent => "cube-transparent",
    Diamond => "diamond",
    DotsNine => "dots-nine",
    DotsSixVertical => "dots-six-vertical",
    DotsThree => "dots-three",
    DownloadSimple => "download-simple",
    Ear => "ear",
    Export => "export",
    Eye => "eye",
    EyeFill => "eye-fill",
    EyeSlash => "eye-slash",
    Faders => "faders",
    File => "file",
    FileArrowDown => "file-arrow-down",
    FileArrowUp => "file-arrow-up",
    FloppyDisk => "floppy-disk",
    Folder => "folder",
    FolderOpen => "folder-open",
    Funnel => "funnel",
    Gear => "gear",
    Globe => "globe",
    GlobeHemisphereWest => "globe-hemisphere-west",
    HandGrabbing => "hand-grabbing",
    Headphones => "headphones",
    House => "house",
    Info => "info",
    Keyboard => "keyboard",
    Lightning => "lightning",
    Link => "link",
    List => "list",
    Lock => "lock",
    LockOpen => "lock-open",
    MagicWand => "magic-wand",
    MagnifyingGlass => "magnifying-glass",
    Microphone => "microphone",
    Minus => "minus",
    Monitor => "monitor",
    MusicNotes => "music-notes",
    Pencil => "pencil",
    Play => "play",
    PlayCircle => "play-circle",
    Plugs => "plugs",
    Plus => "plus",
    Power => "power",
    PushPin => "push-pin",
    Question => "question",
    Record => "record",
    SlidersHorizontal => "sliders-horizontal",
    SpeakerHifi => "speaker-hifi",
    SpeakerHigh => "speaker-high",
    SpeakerLow => "speaker-low",
    SpeakerNone => "speaker-none",
    SpeakerSlash => "speaker-slash",
    SpeakerSlashFill => "speaker-slash-fill",
    Square => "square",
    Stop => "stop",
    Swap => "swap",
    Target => "target",
    TerminalWindow => "terminal-window",
    Trash => "trash",
    UploadSimple => "upload-simple",
    Usb => "usb",
    Warning => "warning",
    WaveSine => "wave-sine",
    Waveform => "waveform",
    X => "x",
    XCircle => "x-circle",
}

/// Serves the embedded icons to gpui's `svg()` element. Pass to `Application::with_assets`.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Borrowed(icon.data())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .map(|icon| icon.path())
            .filter(|icon_path| icon_path.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

/// An icon element: `icon(Icon::Gear).size(t.size.icon_nav).color(t.accent)`.
/// Without a size it is 13 px; without a colour it takes the surrounding text colour.
pub(crate) const fn icon(icon: Icon) -> IconElement {
    IconElement {
        icon,
        size: None,
        color: None,
    }
}

#[derive(IntoElement)]
pub(crate) struct IconElement {
    icon: Icon,
    size: Option<Pixels>,
    color: Option<Hsla>,
}

impl IconElement {
    #[must_use]
    pub(crate) const fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub(crate) const fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for IconElement {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .path(self.icon.path())
            .size(self.size.unwrap_or(cx.theme().size.icon_sm))
            .flex_none()
            .text_color(self.color.unwrap_or_else(|| window.text_style().color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_resolves_to_svg_data() {
        for icon in Icon::ALL {
            let data = Assets.load(icon.path()).unwrap().unwrap();
            let text = std::str::from_utf8(&data).unwrap();
            assert!(text.starts_with("<svg"), "{icon:?}");
            assert!(text.contains("<path"), "{icon:?}");
        }
    }

    #[test]
    fn paths_are_unique_and_unknown_paths_miss() {
        let mut paths: Vec<_> = Icon::ALL.iter().map(|icon| icon.path()).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), Icon::ALL.len());
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert_eq!(Assets.list("icons/").unwrap().len(), Icon::ALL.len());
    }
}
