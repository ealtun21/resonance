//! The strip of band chips under the graph card: every band at a glance.

use gpui::{
    App, Context, FocusHandle, IntoElement, KeyBinding, Pixels, Render, ScrollEvent, ScrollHandle,
    Window, actions, canvas, div, point, prelude::*,
};
use resonance_ipc::BandState;

use super::band_editor::{audition_icon, edit_frequency, uses_gain};
use super::graph::in_gesture;
use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Chip, IconButton, ScrollArea};
use crate::model::Model;
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::MODIFIER;
use crate::theme::ActiveTheme;

actions!(
    band_strip,
    [
        SelectPrevious,
        SelectNext,
        SelectFirst,
        SelectLast,
        RemoveSelected,
        EditFrequency
    ]
);

const CONTEXT: &str = "BandStrip";

/// A flat EQ, as one undo step.
fn remove_all_bands(model: &mut Model) {
    if let Some(mut chain) = model.chain_snapshot() {
        chain.bands.clear();
        if model.restore("removed all bands".into(), chain) {
            model.say(format!("Removed all bands: {MODIFIER}+Z brings them back"));
        }
    }
}

/// `PK 285Hz`
fn chip_label(band: &BandState) -> String {
    format!(
        "{} {}",
        band.band_type.abbrev(),
        format::freq_compact(band.freq)
    )
}

pub(crate) struct BandStrip {
    app: AppHandle,
    /// One per chip. Only the selected chip is a tab stop; the arrows move between them.
    chips: Vec<FocusHandle>,
    scroll: ScrollHandle,
    /// The selection and band count the strip last scrolled to.
    revealed: Option<(usize, usize)>,
}

impl BandStrip {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE, cx);
        let context = Some(CONTEXT);
        cx.bind_keys([
            KeyBinding::new("left", SelectPrevious, context),
            KeyBinding::new("up", SelectPrevious, context),
            KeyBinding::new("right", SelectNext, context),
            KeyBinding::new("down", SelectNext, context),
            KeyBinding::new("home", SelectFirst, context),
            KeyBinding::new("end", SelectLast, context),
            KeyBinding::new("delete", RemoveSelected, context),
            KeyBinding::new("enter", EditFrequency, context),
            KeyBinding::new("f2", EditFrequency, context),
        ]);
        Self {
            app,
            chips: Vec::new(),
            scroll: ScrollHandle::new(),
            revealed: None,
        }
    }

    /// Changes the selection from its index, and keeps the keyboard on the selected chip.
    fn act(
        &self,
        change: impl FnOnce(&mut Model, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((index, _)) = self.app.model(cx).selected_band() else {
            return;
        };
        self.app
            .update(cx, |session| change(&mut session.model, index));
        let selected = self.app.model(cx).selected_band().map(|(index, _)| index);
        if let Some(chip) = selected.and_then(|index| self.chips.get(index)).cloned() {
            window.focus(&chip, cx);
        }
    }

    /// The strip only runs sideways, so the plain wheel does too.
    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let turn = event.delta.pixel_delta(window.line_height());
        if event.modifiers.shift || turn.y.abs() <= turn.x.abs() {
            return;
        }
        let at = self.scroll.offset();
        let x = (at.x + turn.y).clamp(-self.scroll.max_offset().x, Pixels::ZERO);
        self.scroll.set_offset(point(x, at.y));
        cx.stop_propagation();
        cx.notify();
    }

    fn chip(&self, index: usize, band: &BandState, cx: &App) -> Chip {
        let model = self.app.model(cx);
        let selected = model
            .selected_band()
            .is_some_and(|(selected, _)| selected == index);
        let audition = model.audition().filter(|heard| heard.band == index);
        let app = self.app.clone();
        Chip::new(("band", index), chip_label(band))
            .index(index + 1)
            .when(uses_gain(band.band_type), |chip| {
                chip.value(
                    format::signed(band.gain_db, 1),
                    cx.theme().sign_color(band.gain_db),
                )
            })
            .when_some(audition, |chip, heard| chip.icon(audition_icon(heard.mode)))
            .when(selected, Chip::selected)
            .when_some(self.chips.get(index), Chip::focus)
            .on_click(move |_, _, cx| app.update(cx, |session| session.model.select_band(index)))
    }
}

impl Render for BandStrip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.app.model(cx);
        let selected = model.selected_band().map(|(index, _)| index);
        let bands = model.state().map_or_default(|state| state.bands.clone());
        self.chips.resize_with(bands.len(), || cx.focus_handle());
        self.chips = std::mem::take(&mut self.chips)
            .into_iter()
            .enumerate()
            .map(|(index, chip)| chip.tab_stop(Some(index) == selected))
            .collect();
        let wanted = selected.map(|index| (index, bands.len()));
        let reveal = std::mem::replace(&mut self.revealed, wanted) != wanted;
        // The keyboard does not stay behind on a chip that is no longer the selected one.
        if reveal
            && self.chips.iter().any(|chip| chip.is_focused(window))
            && let Some(chip) = selected.and_then(|index| self.chips.get(index)).cloned()
        {
            window.defer(cx, move |window, cx| window.focus(&chip, cx));
        }

        let t = cx.theme();
        let chips = bands.iter().enumerate().map(|(index, band)| {
            div()
                .debug_selector(move || format!("band-chip-{index}"))
                .relative()
                .flex_none()
                .when(!band.enabled, |chip| chip.opacity(t.disabled_opacity))
                .child(self.chip(index, band, cx))
                .when(reveal && Some(index) == selected, |chip| {
                    chip.child(
                        canvas(
                            |bounds, window, _| window.request_autoscroll(bounds),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                })
        });
        // The scroll area clips: it reaches into the margins around it so that focus rings
        // and the scrollbar have room, and the chips still line up with the card.
        let (room, below) = (t.space.s5, t.space.s10);
        let clear = (!bands.is_empty()).then(|| {
            let app = self.app.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .debug_selector(|| "bands-remove-all".into())
                .child(
                    IconButton::new("bands-remove-all", Icon::Trash, "Remove all bands")
                        .bordered()
                        .danger()
                        .on_click(move |_, _, cx| {
                            if !in_gesture(cx) {
                                app.update(cx, |session| remove_all_bands(&mut session.model));
                            }
                        }),
                )
        });
        div()
            .debug_selector(|| "equalize-band-strip".into())
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.act(
                    |model, index| model.select_band(index.saturating_sub(1)),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.act(|model, index| model.select_band(index + 1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectFirst, window, cx| {
                this.act(|model, _| model.select_band(0), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLast, window, cx| {
                this.act(
                    |model, _| {
                        let count = model.state().map_or(0, |state| state.bands.len());
                        model.select_band(count.saturating_sub(1));
                    },
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &RemoveSelected, window, cx| {
                if !in_gesture(cx) {
                    this.act(Model::remove_band, window, cx);
                }
            }))
            .on_action(|_: &EditFrequency, window, cx| edit_frequency(window, cx))
            .on_scroll(cx.listener(Self::wheel))
            .h(t.height.input)
            .flex()
            .gap(t.space.s8)
            .child(
                ScrollArea::new("band-chips")
                    .horizontal()
                    .flex_1()
                    .min_w_0()
                    .track(&self.scroll)
                    .mt(-room)
                    .ml(-room)
                    .mb(-below)
                    .child(
                        div()
                            .flex()
                            .gap(t.space.s8)
                            .p(room)
                            .pb(below)
                            .children(chips),
                    ),
            )
            .children(clear)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use resonance_ipc::BandType;

    use super::super::band_editor::BandEditor;
    use super::*;
    use crate::model::demo;
    use crate::model::session::Session;
    use crate::testing::{self, bounds, click, press, shown};

    fn selected(app: &AppHandle, cx: &mut VisualTestContext) -> Option<usize> {
        cx.read(|cx| app.model(cx).selected_band().map(|(index, _)| index))
    }

    fn count(app: &AppHandle, cx: &mut VisualTestContext) -> usize {
        cx.read(|cx| app.model(cx).state().map_or(0, |state| state.bands.len()))
    }

    #[test]
    fn chips_name_type_and_frequency() {
        let mut band = demo::state().bands.remove(1);
        band.freq = 285.0;
        assert_eq!(chip_label(&band), "PK 285Hz");
        band.freq = 14_216.0;
        band.band_type = BandType::HighShelf;
        assert_eq!(chip_label(&band), "HS 14.2kHz");
    }

    #[gpui::test]
    fn a_click_selects_and_the_keys_move_and_remove(cx: &mut TestAppContext) {
        let (app, _strip, cx) = testing::open(cx, Session::sample(), BandStrip::new);
        let bands = count(&app, cx);
        click(cx, "band-chip-2");
        cx.run_until_parked();
        assert_eq!(selected(&app, cx), Some(2));

        for (key, now) in [
            ("right", 3),
            ("left", 2),
            ("up", 1),
            ("end", bands - 1),
            ("home", 0),
            ("down", 1),
            ("right", 2),
        ] {
            press(cx, key);
            cx.run_until_parked();
            assert_eq!(selected(&app, cx), Some(now), "{key}");
        }
        press(cx, "delete");
        cx.run_until_parked();
        assert_eq!((count(&app, cx), selected(&app, cx)), (bands - 1, Some(2)));

        // Delete at the end selects the new last band, down to none.
        for left in (0..bands - 1).rev() {
            press(cx, "delete");
            cx.run_until_parked();
            assert_eq!(count(&app, cx), left);
        }
        assert_eq!(selected(&app, cx), None);
    }

    #[gpui::test]
    fn all_bands_go_in_one_step_with_a_name_of_its_own(cx: &mut TestAppContext) {
        let (app, _strip, cx) = testing::open(cx, Session::sample(), BandStrip::new);
        let chain = |cx: &mut VisualTestContext| {
            cx.read(|cx| {
                let state = app.model(cx).state().expect("connected");
                (state.bands.clone(), state.preamp_db, state.effects.clone())
            })
        };
        let before = chain(cx);
        click(cx, "bands-remove-all");
        cx.run_until_parked();
        let after = chain(cx);
        assert!(after.0.is_empty());
        assert_eq!((after.1, &after.2), (before.1, &before.2));
        assert!(!shown(cx, "bands-remove-all"));
        let said = cx.read(|cx| app.model(cx).status().map(|s| s.text.clone()));
        let expected = format!("Removed all bands: {MODIFIER}+Z brings them back");
        assert_eq!(said, Some(expected));

        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        cx.run_until_parked();
        assert_eq!(chain(cx), before);
        let said = cx.read(|cx| app.model(cx).status().map(|s| s.text.clone()));
        assert_eq!(said.as_deref(), Some("Undone: removed all bands"));
        assert!(!cx.read(|cx| app.model(cx).can_undo()));
    }

    #[gpui::test]
    fn the_keyboard_follows_a_selection_made_elsewhere(cx: &mut TestAppContext) {
        let (app, strip, cx) = testing::open(cx, Session::sample(), BandStrip::new);
        let on_chip = |cx: &mut VisualTestContext, index: usize| {
            cx.update(|window, cx| strip.read(cx).chips[index].is_focused(window))
        };
        let select = |cx: &mut VisualTestContext, index| {
            cx.update(|_, cx| app.update(cx, |session| session.model.select_band(index)));
            cx.run_until_parked();
        };
        // Not when it is somewhere else.
        select(cx, 1);
        assert!(!on_chip(cx, 1));
        click(cx, "band-chip-2");
        select(cx, 4);
        assert!(on_chip(cx, 4));
    }

    #[gpui::test]
    fn the_strip_scrolls_to_a_band_selected_elsewhere(cx: &mut TestAppContext) {
        let (app, _strip, cx) = testing::open(cx, Session::sample(), BandStrip::new);
        cx.update(|_, cx| {
            app.update(cx, |session| {
                for _ in 0..20 {
                    session.model.add_default_band();
                }
            });
        });
        cx.run_until_parked();
        let width = cx.update(|window, _| window.viewport_size().width);
        assert!(bounds(cx, "band-chip-25").right() <= width);
        cx.update(|_, cx| app.update(cx, |session| session.model.select_band(0)));
        cx.run_until_parked();
        assert!(bounds(cx, "band-chip-0").left() >= Pixels::ZERO);
    }

    #[gpui::test]
    fn enter_and_f2_open_the_frequency_field_for_typing(cx: &mut TestAppContext) {
        struct Both(gpui::Entity<BandEditor>, gpui::Entity<BandStrip>);
        impl Render for Both {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().child(self.0.clone()).child(self.1.clone())
            }
        }
        let (app, _both, cx) = testing::open(cx, Session::sample(), |app, window, cx| {
            Both(
                cx.new(|cx| BandEditor::new(app.clone(), window, cx)),
                cx.new(|cx| BandStrip::new(app, window, cx)),
            )
        });
        for (key, typed, hz) in [("enter", "440", 440.0), ("f2", "1.5k", 1500.0)] {
            click(cx, "band-chip-1");
            press(cx, key);
            cx.run_until_parked();
            cx.simulate_input(typed);
            press(cx, "enter");
            cx.run_until_parked();
            let freq = cx.read(|cx| app.model(cx).state().expect("connected").bands[1].freq);
            assert!((freq - hz).abs() < 1e-9, "{key}: {freq}");
        }
    }
}
