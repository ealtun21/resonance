//! The Levels and A/B block: what goes in and comes out, whether the sound can clip, and
//! the two slots to compare. Equalize and Effects show the same block, and the status bar
//! says the same about clipping.

use gpui::{App, ClickEvent, Context, FocusHandle, IntoElement, Render, Window, div, prelude::*};
use resonance_ipc::AbSlot;

use super::section;
use crate::app::{AppHandle, Meters};
use crate::dialogs::confirm;
use crate::icons::{Icon, icon};
use crate::kit::{Button, Meter, SectionHead, Segmented};
use crate::model::event::Changes;
use crate::model::library::{other_slot, slot_name};
use crate::model::session::{ClipRisk, Session};
use crate::model::{SlotContent, format};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

/// The quiet end of the level bars.
const METER_FLOOR_DB: f32 = -60.0;
/// A bar moves in steps of this share of its length: a smaller change is not drawn.
const BAR_STEPS: f32 = 256.0;
const CLIP_HINT_HELP: &str = "The loudest tone the equalizer and the Bass and Surround effects \
    can make of music at full level";

/// What the clip warning says, here and in the status bar.
pub(crate) fn clip_text(risk: ClipRisk) -> String {
    format!("Can clip by {:.1} dB", risk.over_db)
}

/// The way out the clip warning offers, here and in the status bar: a text button as high
/// as a line.
pub(crate) fn fit_button(app: &AppHandle, risk: ClipRisk) -> Button {
    let app = app.clone();
    Button::new(
        "fit-preamp",
        format!("Set preamp to {}", format::gain(risk.preamp_db)),
    )
    .text()
    .size(ControlSize::H28)
    .tooltip(CLIP_HINT_HELP)
    .on_click(move |_, _, cx| app.update(cx, Session::fit_preamp))
}

/// The A | B switch, what the slots hold, and the button that fills the other one. This
/// block and the Presets and Effects pages show the same.
pub(super) struct SlotControls {
    pub(super) switch: Segmented,
    pub(super) hint: String,
    pub(super) store: Button,
}

/// `focus` gets the keyboard after a click, so that Space is for the page again and not for
/// the control.
pub(super) fn slot_controls(
    app: &AppHandle,
    focus: Option<&FocusHandle>,
    cx: &App,
) -> SlotControls {
    let model = app.model(cx);
    let edited = model.edited_slot();
    let spare = other_slot(edited);
    let (here, there) = (slot_name(edited), slot_name(spare));
    let hint = match model.slot_content(spare) {
        SlotContent::Stored => format!("{here} = current edits · {there} = stored sound"),
        SlotContent::Unknown => {
            format!("{here} = current edits · {there} may hold a sound from before")
        }
        SlotContent::Empty => {
            format!("{there} is empty · store the current sound there to compare")
        }
    };
    let switch = {
        let (app, focus) = (app.clone(), focus.cloned());
        Segmented::new("slots", slot_index(model.playing_slot()))
            .size(ControlSize::H32)
            .label("Slot that plays")
            .option("A")
            .option("B")
            .on_change(move |index: &usize, window, cx| {
                let to = if *index == 0 { AbSlot::A } else { AbSlot::B };
                let action = app.update(cx, |session| session.model.switch_slot(to));
                confirm::resolve(&app, action, window, cx);
                if let Some(focus) = &focus {
                    window.focus(focus, cx);
                }
            })
    };
    let store = {
        let (app, focus) = (app.clone(), focus.cloned());
        Button::new("store", format!("Store in {there}"))
            .tooltip(format!("Keep the current sound in {there}"))
            .on_click(move |event: &ClickEvent, window, cx| {
                if let Some(focus) = focus.as_ref().filter(|_| !event.is_keyboard()) {
                    window.focus(focus, cx);
                }
                let action = app.update(cx, |session| session.model.store_in_other_slot());
                confirm::resolve(&app, action, window, cx);
            })
    };
    SlotControls {
        switch,
        hint,
        store,
    }
}

const fn slot_index(slot: AbSlot) -> usize {
    match slot {
        AbSlot::A => 0,
        AbSlot::B => 1,
    }
}

/// How much of a level bar is lit.
fn lit(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    (1.0 - 20.0 * peak.log10() / METER_FLOOR_DB).clamp(0.0, 1.0)
}

/// What the block shows of the meters. It draws from this copy and never reads the meters
/// while drawing, and it is drawn again only when the copy changes: the meters come 30
/// times a second, and every draw of this view is a draw of the page around it.
#[derive(Debug, PartialEq, Default)]
struct Shown {
    /// In and out: the lit steps of the bar, and the level as written.
    bars: [(u16, String); 2],
    clipping: bool,
}

impl Shown {
    fn of(meters: &Meters) -> Self {
        let frame = &meters.frame.meters;
        let bar = |peak: f32| ((lit(peak) * BAR_STEPS) as u16, format::level(peak));
        Self {
            bars: [bar(frame.in_peak), bar(frame.out_peak)],
            clipping: meters.clipping,
        }
    }
}

/// The Levels and A/B block, 198 high. A view of its own: it follows the meters.
pub(crate) struct Levels {
    app: AppHandle,
    /// Gets the keyboard back after a click on the A/B controls.
    focus: Option<FocusHandle>,
    shown: Shown,
    #[cfg(test)]
    draws: usize,
}

impl Levels {
    /// `focus` is the page's own: it gets the keyboard back after a click on the A/B
    /// controls, so that Space is for the page again.
    pub(crate) fn new(app: AppHandle, focus: Option<FocusHandle>, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE | Changes::CONNECTION, cx);
        cx.observe(app.meters(), |this, meters, cx| {
            let shown = Shown::of(meters.read(cx));
            if this.shown != shown {
                this.shown = shown;
                cx.notify();
            }
        })
        .detach();
        let shown = Shown::of(app.meters().read(cx));
        Self {
            app,
            focus,
            shown,
            #[cfg(test)]
            draws: 0,
        }
    }
}

impl Render for Levels {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let t = cx.theme();
        let bar = |name: &'static str, (steps, level): &(u16, String)| {
            div()
                .flex()
                .items_center()
                .gap(t.space.s12)
                .h(t.space.s24)
                .child(
                    div()
                        .flex_none()
                        .w(t.space.s32)
                        .text_spec(t.role(TextRole::Caption))
                        .child(name),
                )
                .child(Meter::new(f32::from(*steps) / BAR_STEPS).flex_1())
                .child(
                    div()
                        .flex_none()
                        .w(t.size.value_w)
                        .text_right()
                        .whitespace_nowrap()
                        .text_spec(t.role(TextRole::MonoSmall))
                        .child(level.clone()),
                )
        };
        let [input, output] = &self.shown.bars;
        // What the settings allow comes before what was measured: it has a way out.
        let risk = self.app.read(cx).clip_risk();
        let (glyph, tone, text, text_tone) = match risk {
            Some(risk) => (Icon::Warning, t.warn, clip_text(risk), t.text),
            None if self.shown.clipping => (Icon::Warning, t.cut, "Clipping".to_owned(), t.text),
            None => (
                Icon::CheckCircle,
                t.boost,
                "No clipping".to_owned(),
                t.text_secondary,
            ),
        };
        let clip = div()
            .debug_selector(|| "levels-clip".into())
            .flex()
            .items_center()
            .gap(t.space.s8)
            .h(t.height.row_compact)
            .text_spec(t.role(TextRole::Caption))
            .child(icon(glyph).size(t.size.icon_sm).color(tone))
            .child(div().min_w_0().truncate().text_color(text_tone).child(text))
            .children(risk.map(|risk| {
                div()
                    .flex_none()
                    .debug_selector(|| "levels-fit".into())
                    .child(fit_button(&self.app, risk))
            }));
        let slots = slot_controls(&self.app, self.focus.as_ref(), cx);
        let compare = div()
            .flex()
            .flex_col()
            .child(
                SectionHead::new("A/B compare").action(
                    div()
                        .flex()
                        .items_center()
                        .gap(t.space.s8)
                        .child(slots.switch)
                        .child(slots.store),
                ),
            )
            .child(
                div()
                    .truncate()
                    .text_spec(t.role(TextRole::Caption))
                    .child(slots.hint),
            );
        div()
            .debug_selector(|| "levels-block".into())
            .flex()
            .flex_col()
            .flex_none()
            .gap(t.space.s24)
            .child(
                section(
                    SectionHead::new("Levels").note("before and after Resonance"),
                    cx,
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(bar("In", input))
                        .child(bar("Out", output))
                        .child(clip),
                ),
            )
            .child(compare)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext, px};

    use super::*;
    use crate::model::demo;
    use crate::model::event::AppEvent;
    use crate::model::worker::DaemonEvent;
    use crate::testing::{self, bounds, click, shown};

    fn open(cx: &mut TestAppContext) -> (AppHandle, gpui::Entity<Levels>, &mut VisualTestContext) {
        testing::open(cx, Session::sample(), |app, _, cx| {
            Levels::new(app, None, cx)
        })
    }

    #[gpui::test]
    fn the_block_is_198_high_and_its_clip_line_is_always_there(cx: &mut TestAppContext) {
        let (app, _levels, cx) = open(cx);
        assert_eq!(bounds(cx, "levels-block").size.height, px(198.0));
        assert!(shown(cx, "levels-clip") && !shown(cx, "levels-fit"));
        // A sound that can clip gets the warning and the way out, as in the status bar.
        cx.update(|_, cx| app.update(cx, |session| session.model.set_preamp(6.0)));
        cx.run_until_parked();
        let risk = cx.read(|cx| app.read(cx).clip_risk()).expect("a risk");
        assert!(clip_text(risk).starts_with("Can clip by "));
        assert_eq!(bounds(cx, "levels-block").size.height, px(198.0));
        click(cx, "levels-fit");
        assert!(!shown(cx, "levels-fit"));
        assert!(cx.read(|cx| app.model(cx).state().expect("connected").preamp_db) < 0.0);
        assert!(cx.read(|cx| app.read(cx).clip_risk()).is_none());
    }

    #[gpui::test]
    fn the_block_is_drawn_again_only_when_a_level_looks_different(cx: &mut TestAppContext) {
        let (app, levels, cx) = open(cx);
        // Feeds a meter frame and says how often the block has been drawn so far.
        let level = |cx: &mut VisualTestContext, in_peak: f32| {
            let mut state = demo::state();
            state.meters.in_peak = in_peak;
            let event = AppEvent::Daemon(DaemonEvent::State(Box::new(state)));
            cx.update(|_, cx| app.update(cx, |session| session.apply_event(event)));
            cx.run_until_parked();
            levels.read_with(cx, |levels, _| levels.draws)
        };
        let first = level(cx, 0.1);
        assert_eq!(level(cx, 0.1), first);
        assert!(level(cx, 0.5) > first);
    }
}
