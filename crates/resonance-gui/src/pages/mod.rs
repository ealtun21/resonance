//! The pages the rail switches between.
//!
//! One file (or folder) per page. A page is a view with the constructor
//! `new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>)` that implements
//! `Focusable`; the shell creates each page once and keeps it for the life of the window.

pub(crate) mod effects;
pub(crate) mod equalize;
pub(crate) mod levels;
pub(crate) mod mixer;
pub(crate) mod presets;
pub(crate) mod setup;

use gpui::{
    AnyElement, App, Div, IntoElement, ParentElement, Pixels, RenderOnce, Size, Styled, Window, div,
};

use crate::kit::SectionHead;
use crate::theme::{ActiveTheme, Tokens};

/// How many card columns fit the page area: as many as keep each card at its narrowest width.
pub(crate) fn card_columns(window: &Window, cx: &App) -> u16 {
    let t = cx.theme();
    let page = window.viewport_size().width - t.height.rail - t.space.page * 2.0;
    let fit = (page + t.space.card_gap) / (t.size.column_min_w + t.space.card_gap);
    fit.max(1.0) as u16
}

/// How wide the window is, by what can stand beside each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WidthClass {
    /// Below 1160: one column, and the narrower page margin.
    Compact,
    /// 1160 to 1439: two columns; the graph beside its panel.
    Regular,
    /// From 1440: a page with three groups of content may show three columns.
    Wide,
}

/// How high the window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HeightClass {
    /// Below 560: only what must be seen stays.
    Low,
    /// 560 to 899.
    Regular,
    /// From 900.
    Tall,
}

/// The class of a window. Every breakpoint of a page comes from here, and all of them
/// follow the interface size: at 125 % a window of 2560 behaves like one of 2048.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowClass {
    pub(crate) width: WidthClass,
    pub(crate) height: HeightClass,
}

impl WindowClass {
    /// The class of `window` right now.
    pub(crate) fn of(window: &Window, cx: &App) -> Self {
        Self::of_size(window.viewport_size(), cx.theme())
    }

    /// The class of a window of `size`, measured with the (scaled) lengths of `t`.
    pub(crate) fn of_size(size: Size<Pixels>, t: &Tokens) -> Self {
        let width = if size.width < t.size.window_regular_w {
            WidthClass::Compact
        } else if size.width < t.size.window_wide_w {
            WidthClass::Regular
        } else {
            WidthClass::Wide
        };
        let height = if size.height < t.size.dialog_tall_h {
            HeightClass::Low
        } else if size.height < t.size.window_tall_h {
            HeightClass::Regular
        } else {
            HeightClass::Tall
        };
        Self { width, height }
    }

    /// The margin of a page, the same on all four sides.
    pub(crate) const fn margin(self, t: &Tokens) -> Pixels {
        match self.width {
            WidthClass::Compact => t.space.page_compact,
            WidthClass::Regular | WidthClass::Wide => t.space.page,
        }
    }
}

/// The frame of a page: the whole page area with the page margin inside it.
pub(crate) fn page_frame(window: &Window, cx: &App) -> Div {
    div()
        .size_full()
        .p(WindowClass::of(window, cx).margin(cx.theme()))
}

/// How many columns of at least `size.column_min_w` the page area holds, up to `most`.
/// Pages whose rows carry a slider take their count from [`WidthClass`] instead.
pub(crate) fn columns_that_fit(window: &Window, cx: &App, most: usize) -> usize {
    let t = cx.theme();
    let margin = WindowClass::of(window, cx).margin(t);
    let content = window.viewport_size().width - t.height.rail - margin * 2.0;
    let between = Columns::between(t);
    let fit = (content + between) / (t.size.column_min_w + between);
    (fit.max(1.0) as usize).min(most.max(1))
}

/// A section of a column: its heading and, 12 px under it, what is added as children.
/// Sections stand `space.section` apart.
pub(crate) fn section(head: SectionHead, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(cx.theme().space.s12)
        .child(head)
}

/// The block of equal columns of a page.
///
/// It is as wide as its parent up to `size.page_max_w` (one column: `size.row_max_w`) and
/// centred in what is left. Between two columns are 24 px, a line and 24 px more. The
/// block is as high as its parent, so that a column can scroll on its own.
#[derive(IntoElement, Default)]
pub(crate) struct Columns {
    columns: Vec<AnyElement>,
}

impl Columns {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds a column; all columns get the same width.
    #[must_use]
    pub(crate) fn column(mut self, content: impl IntoElement) -> Self {
        self.columns.push(content.into_any_element());
        self
    }

    /// What lies between the content of two columns.
    fn between(t: &Tokens) -> Pixels {
        t.space.gutter + t.size.border + t.space.s24
    }
}

impl RenderOnce for Columns {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let widest = if self.columns.len() > 1 {
            t.size.page_max_w
        } else {
            t.size.row_max_w
        };
        let parts = self
            .columns
            .into_iter()
            .enumerate()
            .flat_map(|(index, column)| {
                // The line is a part of its own: borders and margins would make the columns unequal.
                let line = (index > 0).then(|| {
                    div()
                        .flex_none()
                        .w(Self::between(t))
                        .pl(t.space.gutter)
                        .pr(t.space.s24)
                        .child(div().size_full().bg(t.border))
                        .into_any_element()
                });
                let column = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(column)
                    .into_any_element();
                line.into_iter().chain([column])
            });
        div()
            .size_full()
            .flex()
            .justify_center()
            .child(div().flex().w_full().h_full().max_w(widest).children(parts))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, px, size};

    use super::*;
    use crate::model::session::Session;
    use crate::testing;

    #[test]
    fn the_reference_windows_have_their_classes() {
        use HeightClass as H;
        use WidthClass as W;
        let t = Tokens::default();
        let class = |width: f32, height: f32, t: &Tokens| {
            let class = WindowClass::of_size(size(px(width), px(height)), t);
            (class.width, class.height)
        };
        for (width, height, expected) in [
            (720.0, 480.0, (W::Compact, H::Low)),
            (900.0, 600.0, (W::Compact, H::Regular)),
            (1240.0, 760.0, (W::Regular, H::Regular)),
            (1600.0, 1000.0, (W::Wide, H::Tall)),
            (1920.0, 1040.0, (W::Wide, H::Tall)),
            (1159.0, 559.0, (W::Compact, H::Low)),
            (1160.0, 560.0, (W::Regular, H::Regular)),
            (1439.0, 899.0, (W::Regular, H::Regular)),
            (1440.0, 900.0, (W::Wide, H::Tall)),
        ] {
            assert_eq!(class(width, height, &t), expected, "{width} x {height}");
        }
        // A larger interface makes the window smaller in its own measure.
        let margin = |width: f32| WindowClass::of_size(size(px(width), px(760.0)), &t).margin(&t);
        assert_eq!((margin(900.0), margin(1240.0)), (px(16.0), px(24.0)));
        let larger = Tokens::default().at_scale(1.25);
        assert_eq!(class(2560.0, 1400.0, &larger), (W::Wide, H::Tall));
        assert_eq!(class(1600.0, 1000.0, &larger), (W::Regular, H::Regular));
        let largest = Tokens::default().at_scale(1.5);
        assert_eq!(class(1240.0, 760.0, &largest), (W::Compact, H::Low));
    }

    /// A page of `columns` marked columns and nothing else.
    struct Page {
        columns: usize,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let columns = (0..self.columns).fold(Columns::new(), |columns, index| {
                columns.column(gpui::InteractiveElement::debug_selector(
                    div().h(px(100.0)),
                    move || format!("column-{index}"),
                ))
            });
            page_frame(window, cx).child(columns)
        }
    }

    #[gpui::test]
    fn columns_are_equal_divided_by_a_line_and_centred(cx: &mut TestAppContext) {
        let (_app, page, cx) = testing::open(cx, Session::sample(), |_, _, _| Page { columns: 2 });
        let column = |cx: &mut gpui::VisualTestContext, index: usize| {
            testing::bounds(cx, ["column-0", "column-1", "column-2"][index])
        };
        // Regular: the block fills the page area inside its margin of 24.
        cx.simulate_resize(size(px(1240.0), px(760.0)));
        cx.run_until_parked();
        let (left, right) = (column(cx, 0), column(cx, 1));
        assert_eq!(left.left(), px(24.0));
        assert_eq!(right.right(), px(1240.0 - 24.0));
        assert_eq!(left.size.width, right.size.width);
        assert_eq!(right.left() - left.right(), px(24.0 + 1.0 + 24.0));
        // Wider than the block may get: equal free strips at both sides.
        cx.simulate_resize(size(px(1920.0), px(1040.0)));
        cx.run_until_parked();
        let (left, right) = (column(cx, 0), column(cx, 1));
        assert_eq!(right.right() - left.left(), px(1568.0));
        assert_eq!(left.left(), px(1920.0) - right.right());
        assert_eq!(left.size.width, right.size.width);
        // Three columns are equal too.
        page.update(cx, |page, cx| {
            page.columns = 3;
            cx.notify();
        });
        cx.run_until_parked();
        let widths = [0, 1, 2].map(|index| column(cx, index).size.width);
        assert!(
            widths
                .iter()
                .all(|width| (*width - widths[0]).abs() < px(0.01)),
            "{widths:?}"
        );
        // One column stops at the longest a row may be, in the middle, inside the margin of 16.
        page.update(cx, |page, cx| {
            page.columns = 1;
            cx.notify();
        });
        cx.simulate_resize(size(px(900.0), px(600.0)));
        cx.run_until_parked();
        let only = column(cx, 0);
        assert_eq!(only.size.width, px(760.0));
        assert_eq!(only.left(), px(900.0) - only.right());
        cx.simulate_resize(size(px(720.0), px(480.0)));
        cx.run_until_parked();
        let only = column(cx, 0);
        assert_eq!((only.left(), only.right()), (px(16.0), px(720.0 - 16.0)));
    }

    #[gpui::test]
    fn two_columns_of_the_narrowest_width_fit_from_865(cx: &mut TestAppContext) {
        let (_app, _page, cx) = testing::open(cx, Session::sample(), |_, _, _| Page { columns: 1 });
        for (width, most, expected) in [
            (720.0, 3, 1),
            (864.0, 3, 1),
            (865.0, 3, 2),
            (1240.0, 3, 2),
            (1240.0, 1, 1),
            (1600.0, 3, 3),
            (1600.0, 2, 2),
        ] {
            cx.simulate_resize(size(px(width), px(760.0)));
            cx.run_until_parked();
            let fit = cx.update(|window, cx| columns_that_fit(window, cx, most));
            assert_eq!(fit, expected, "{width} wide, at most {most}");
        }
    }
}
