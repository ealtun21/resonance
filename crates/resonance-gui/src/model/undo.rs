//! Undo and redo history of the editable chain.

use super::profiles::{IrRef, Phase};
use super::tone::ToneSlot;
use resonance_ipc::{AbSlot, BandState, EffectsState, FxEffectId};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Edits of the same dial closer together than this are one step.
const COALESCE: Duration = Duration::from_millis(400);
const DEPTH: usize = 100;

/// Which profile a sound belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Origin {
    /// Numbers the loads: only a step that leads across one changes the profile.
    pub(crate) load: u64,
    /// See [`Model::current`](super::Model).
    pub(crate) profile: Option<String>,
    pub(crate) dirty: bool,
    pub(crate) measurement_changed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) preamp_db: f64,
    pub(crate) enabled: bool,
    pub(crate) bands: Vec<BandState>,
    pub(crate) effects: EffectsState,
    pub(crate) dither_bits: Option<u32>,
    pub(crate) phase: Phase,
    pub(crate) convolution: Option<IrRef>,
    /// The A/B slot these edits belong to.
    pub(crate) slot: AbSlot,
    pub(crate) origin: Origin,
}

/// A value that is set by degrees. Bands are counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dial {
    Preamp,
    BandFreq(usize),
    BandGain(usize),
    BandQ(usize),
    /// Frequency and gain at once, in the graph.
    BandNode(usize),
    /// One of the four numbers of its dynamics: threshold, range, attack, release.
    BandDynamics {
        band: usize,
        number: usize,
    },
    Effect(FxEffectId),
    Tone(ToneSlot),
}

/// What the user calls a step: "Undone: band 3 gain".
pub(crate) type Label = Cow<'static, str>;

/// What an edit changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Edit {
    Dial(Dial),
    /// A switch, a choice, a load, something added or removed.
    Whole(Label),
}

impl Edit {
    /// `part` of a band that is chosen, not dialled.
    pub(super) fn band(index: usize, part: &str) -> Self {
        Self::Whole(format!("band {} {part}", index + 1).into())
    }

    /// The name of the step this edit made between two sounds.
    fn label(&self, from: &Snapshot, to: &Snapshot) -> Label {
        let of_band = |band: usize, part: &str| format!("band {} {part}", band + 1).into();
        match self {
            Self::Dial(Dial::Preamp) => "preamp".into(),
            Self::Dial(Dial::BandFreq(band)) => of_band(*band, "frequency"),
            Self::Dial(Dial::BandGain(band)) => of_band(*band, "gain"),
            Self::Dial(Dial::BandQ(band)) => of_band(*band, "Q"),
            Self::Dial(Dial::BandNode(band)) => {
                let moved = |value: fn(&BandState) -> f64| {
                    let at = |sound: &Snapshot| sound.bands.get(*band).map(|b| value(b).to_bits());
                    at(from) != at(to)
                };
                match (moved(|b| b.freq), moved(|b| b.gain_db)) {
                    (true, false) => of_band(*band, "frequency"),
                    (false, true) => of_band(*band, "gain"),
                    (true, true) | (false, false) => format!("band {}", band + 1).into(),
                }
            }
            Self::Dial(Dial::BandDynamics { band, number }) => {
                let names = ["threshold", "range", "attack", "release"];
                of_band(*band, names.get(*number).unwrap_or(&"dynamics"))
            }
            Self::Dial(Dial::Effect(effect)) => format!("{} effect", effect.label()).into(),
            Self::Dial(Dial::Tone(slot)) => format!("{} tone", slot.label()).into(),
            Self::Whole(label) => label.clone(),
        }
    }
}

/// A sound to go back to, or forward again, and the edit in between.
#[derive(Debug)]
struct Entry {
    edit: Edit,
    target: Snapshot,
}

/// The way back over one step, or forward again.
#[derive(Debug, PartialEq)]
pub(crate) struct Step {
    pub(crate) label: Label,
    pub(crate) target: Snapshot,
}

#[derive(Debug, Clone, Copy)]
enum Grouping {
    /// No gesture: quick repeats on one dial group.
    Timed { last_edit: Option<(Instant, Dial)> },
    /// A gesture started but has not changed anything yet.
    GestureOpen,
    /// The gesture already has its undo step.
    GestureRecorded,
}

#[derive(Debug)]
pub(crate) struct History {
    undo: VecDeque<Entry>,
    redo: Vec<Entry>,
    grouping: Grouping,
    /// When the last gesture ran and on what, if it made a single edit: a wheel notch, a key
    /// press.
    single_edit: Option<(Instant, Dial)>,
    /// What the operation being finished will call its step.
    announced: Option<Label>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            grouping: Grouping::Timed { last_edit: None },
            single_edit: None,
            announced: None,
        }
    }
}

impl History {
    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) const fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(crate) const fn begin_gesture(&mut self) {
        self.grouping = Grouping::GestureOpen;
    }

    /// The next edit always starts a new step. `shown` is the state the gesture led to:
    /// when that is where its step began, the step is dropped.
    pub(crate) fn end_gesture(&mut self, shown: Option<&Snapshot>) {
        if matches!(self.grouping, Grouping::GestureRecorded)
            && shown.is_some()
            && self.undo.back().map(|step| &step.target) == shown
        {
            self.undo.pop_back();
            self.single_edit = None;
        }
        self.grouping = Grouping::Timed { last_edit: None };
    }

    /// What the gesture under way started from, once it changed something.
    pub(crate) fn gesture_start(&self) -> Option<&Snapshot> {
        matches!(self.grouping, Grouping::GestureRecorded)
            .then(|| self.undo.back().map(|step| &step.target))
            .flatten()
    }

    /// Note an edit about to happen; `before` is the state it changes. A run of quick edits
    /// or single-edit gestures on one dial, such as wheel notches, is one step.
    pub(crate) fn record(&mut self, now: Instant, edit: Edit, before: impl FnOnce() -> Snapshot) {
        let turn = match edit {
            Edit::Dial(dial) => Some((now, dial)),
            Edit::Whole(_) => None,
        };
        let repeats = |last: Option<(Instant, Dial)>| {
            last.zip(turn).is_some_and(|((then, last), (now, dial))| {
                last == dial && now.saturating_duration_since(then) < COALESCE
            })
        };
        let previous = self.single_edit.take();
        let new_step = match &mut self.grouping {
            Grouping::Timed { last_edit } => !repeats(std::mem::replace(last_edit, turn)),
            Grouping::GestureOpen => {
                self.grouping = Grouping::GestureRecorded;
                self.single_edit = turn;
                !repeats(previous)
            }
            Grouping::GestureRecorded => false,
        };
        if new_step {
            self.push(edit, before());
        }
    }

    /// Name the step [`Self::record_alone`] may make next; `None` takes the name back.
    pub(crate) fn announce(&mut self, label: Option<Label>) {
        self.announced = label;
    }

    /// Record a step that never merges with its neighbours, under the announced name.
    pub(crate) fn record_alone(&mut self, before: Snapshot) {
        let label = self.announced.take().unwrap_or_else(|| "sound".into());
        self.push(Edit::Whole(label), before);
        self.break_step();
    }

    pub(crate) fn undo(&mut self, current: Snapshot) -> Option<Step> {
        let Entry { edit, target } = self.undo.pop_back()?;
        let label = edit.label(&target, &current);
        self.redo.push(Entry {
            edit,
            target: current,
        });
        self.break_step();
        Some(Step { label, target })
    }

    pub(crate) fn redo(&mut self, current: Snapshot) -> Option<Step> {
        let Entry { edit, target } = self.redo.pop()?;
        let label = edit.label(&current, &target);
        self.push_undo(Entry {
            edit,
            target: current,
        });
        self.break_step();
        Some(Step { label, target })
    }

    /// Where the sounds of all steps came from.
    pub(crate) fn origins(&mut self) -> impl Iterator<Item = &mut Origin> {
        let steps = self.undo.iter_mut().chain(&mut self.redo);
        steps.map(|step| &mut step.target.origin)
    }

    const fn break_step(&mut self) {
        self.single_edit = None;
        self.grouping = match self.grouping {
            Grouping::Timed { .. } => Grouping::Timed { last_edit: None },
            Grouping::GestureOpen | Grouping::GestureRecorded => Grouping::GestureOpen,
        };
    }

    fn push(&mut self, edit: Edit, before: Snapshot) {
        self.push_undo(Entry {
            edit,
            target: before,
        });
        self.redo.clear();
    }

    fn push_undo(&mut self, step: Entry) {
        if self.undo.len() >= DEPTH {
            self.undo.pop_front();
        }
        self.undo.push_back(step);
    }
}

/// Where in `after` the only band is that was edited, added or removed. After a removal it is
/// the one that took the place.
pub(super) fn changed_band(before: &[BandState], after: &[BandState]) -> Option<usize> {
    let same = |pair: &(&BandState, &BandState)| pair.0 == pair.1;
    let start = before.iter().zip(after).take_while(same).count();
    let ends = before.iter().skip(start).rev();
    let end = ends.zip(after.iter().skip(start).rev()).take_while(same);
    let changed = before.len().max(after.len()) - start - end.count();
    let last = after.len().checked_sub(1)?;
    (changed == 1).then_some(start.min(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREAMP: Edit = Edit::Dial(Dial::Preamp);

    fn snap(preamp_db: f64) -> Snapshot {
        Snapshot {
            preamp_db,
            enabled: true,
            bands: Vec::new(),
            effects: EffectsState::default(),
            dither_bits: None,
            phase: Phase::Minimum,
            convolution: None,
            slot: AbSlot::A,
            origin: Origin::default(),
        }
    }

    fn undo_all(history: &mut History) -> Vec<f64> {
        std::iter::from_fn(|| history.undo(snap(99.0)).map(|s| s.target.preamp_db)).collect()
    }

    #[test]
    fn quick_edits_merge_and_the_window_slides() {
        let t0 = Instant::now();
        let mut h = History::default();
        for (i, ms) in [0, 300, 600, 1000].into_iter().enumerate() {
            h.record(t0 + Duration::from_millis(ms), PREAMP, || snap(i as f64));
        }
        // 300 and 600 merge into the first; 1000 is exactly 400 ms after 600.
        assert_eq!(undo_all(&mut h), [3.0, 0.0]);
    }

    #[test]
    fn a_gesture_is_one_step_however_long_it_takes() {
        let t0 = Instant::now();
        let mut h = History::default();
        h.record(t0, PREAMP, || snap(0.0));
        h.begin_gesture();
        for i in 1..5 {
            h.record(t0 + Duration::from_secs(i), PREAMP, || snap(i as f64));
        }
        h.end_gesture(None);
        h.record(t0 + Duration::from_secs(4), PREAMP, || snap(5.0));
        assert_eq!(undo_all(&mut h), [5.0, 1.0, 0.0]);
    }

    #[test]
    fn quick_wheel_notches_are_one_step_and_drags_stay_apart() {
        let t0 = Instant::now();
        let mut h = History::default();
        let mut gesture = |edits: &[(u64, f64)]| {
            h.begin_gesture();
            for (ms, before) in edits {
                h.record(t0 + Duration::from_millis(*ms), PREAMP, || snap(*before));
            }
            h.end_gesture(None);
        };
        for notch in [(0, 0.0), (100, 1.0), (450, 2.0), (900, 3.0)] {
            gesture(&[notch]);
        }
        gesture(&[(2000, 4.0), (2010, 5.0)]);
        gesture(&[(2100, 6.0), (2110, 7.0)]);
        assert_eq!(undo_all(&mut h), [6.0, 4.0, 3.0, 0.0]);
    }

    #[test]
    fn a_gesture_without_edits_leaves_no_step() {
        let mut h = History::default();
        h.begin_gesture();
        h.end_gesture(None);
        assert!(!h.can_undo());
    }

    #[test]
    fn undo_then_redo_walks_back_and_forth_and_an_edit_clears_redo() {
        let t0 = Instant::now();
        let mut h = History::default();
        h.record(t0, PREAMP, || snap(1.0));
        assert_eq!(h.undo(snap(2.0)).map(|s| s.target), Some(snap(1.0)));
        assert_eq!(h.redo(snap(1.0)).map(|s| s.target), Some(snap(2.0)));
        assert_eq!(h.undo(snap(2.0)).map(|s| s.target), Some(snap(1.0)));
        assert!(h.can_redo());
        h.record(t0, PREAMP, || snap(1.0));
        assert!(!h.can_redo());
        assert_eq!(h.redo(snap(0.0)), None);
    }

    #[test]
    fn undo_inside_a_gesture_starts_a_fresh_step() {
        let t0 = Instant::now();
        let mut h = History::default();
        h.begin_gesture();
        h.record(t0, PREAMP, || snap(1.0));
        h.undo(snap(2.0));
        h.record(t0, PREAMP, || snap(3.0));
        assert_eq!(undo_all(&mut h), [3.0]);
    }

    #[test]
    fn depth_is_capped_dropping_the_oldest() {
        let mut h = History::default();
        for i in 0..105 {
            h.record_alone(snap(f64::from(i)));
        }
        let all = undo_all(&mut h);
        assert_eq!(all.len(), 100);
        assert_eq!(all.last(), Some(&5.0));
    }
}
