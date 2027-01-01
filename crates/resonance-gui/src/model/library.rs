//! Profiles, preset files, A/B slots, file dialogs and the quit prompt.

use super::browser::{Choice, ExportSource, FileDialog, FsEvent, Purpose};
use super::labels::{MODIFIER, next_copy_name, plural_s};
use super::profiles::{
    Change, NameError, ProfileName, ProfileSummary, SavedProfile, diff, with_causes,
};
use super::undo::{Origin, Snapshot};
use super::worker::{AfterSave, CommandError, Op, OpOutput, SlotStep};
use super::{Changes, Connection, Hold, Model, SeenPreset, SlotContent};
use resonance_ipc::{AbSlot, Command, DaemonState};
use std::mem::discriminant;
use std::path::{Path, PathBuf};

/// What happened to a user action.
#[derive(Debug, PartialEq)]
#[must_use]
pub(crate) enum Action {
    /// Under way; the outcome comes as an event.
    Started,
    /// Ask the user, then call [`Model::confirm`] on yes.
    Confirm(Confirm),
    /// Not done. The status line says why if there is something to say.
    Refused,
}

/// How the main button of a file dialog was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accept {
    /// Clicked. Over an existing file it reads "Overwrite", so that was the question.
    Button,
    /// Enter elsewhere in the dialog.
    Key,
}

/// The other slot, heard only while a key is held.
#[derive(Debug)]
pub(super) struct Peek {
    pub(super) slot: AbSlot,
    /// The chain to go back to if the daemon loses the slots meanwhile.
    pub(super) before: Snapshot,
    /// [`Model::recent_changes`] as it was, so the list holds still.
    changes: Option<Vec<Change>>,
}

/// A question for the user.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Confirm {
    OverwriteProfile {
        name: ProfileName,
        then: AfterSave,
    },
    DeleteProfile {
        name: String,
        /// Devices mapped to it.
        mapped: Vec<String>,
    },
    OverwriteFile {
        source: ExportSource,
        path: PathBuf,
    },
}

impl Confirm {
    pub(crate) const fn title(&self) -> &'static str {
        match self {
            Self::OverwriteProfile { .. } => "Overwrite profile",
            Self::DeleteProfile { .. } => "Delete profile",
            Self::OverwriteFile { .. } => "Overwrite file",
        }
    }

    pub(crate) fn body(&self) -> String {
        match self {
            Self::OverwriteProfile { name, .. } => {
                format!(
                    "Profile \u{201c}{name}\u{201d} already exists.\nOverwrite it with the current settings?"
                )
            }
            Self::DeleteProfile { name, mapped } => {
                let question = format!(
                    "Really delete profile \u{201c}{name}\u{201d}?\nThis cannot be undone."
                );
                match mapped.len() {
                    0 => question,
                    n => format!(
                        "{question}\n\nIt's mapped to {n} output device{}; that mapping will be \
                         removed too.",
                        plural_s(n)
                    ),
                }
            }
            Self::OverwriteFile { path, .. } => {
                format!(
                    "\u{201c}{}\u{201d} already exists.\nReplace it?",
                    path.display()
                )
            }
        }
    }

    pub(crate) const fn action_label(&self) -> &'static str {
        match self {
            Self::OverwriteProfile { .. } | Self::OverwriteFile { .. } => "Overwrite",
            Self::DeleteProfile { .. } => "Delete",
        }
    }
}

/// A profile change the daemon has confirmed, for data stored alongside profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileEvent {
    Saved {
        name: String,
    },
    Renamed {
        from: String,
        to: String,
    },
    Duplicated {
        from: String,
        to: String,
    },
    Deleted {
        name: String,
    },
    /// Now loaded: a profile name, or the path of a preset file.
    Activated {
        name: String,
        load: u64,
    },
    /// Undo or redo went back to the sound of an earlier load.
    Returned {
        profile: Option<String>,
        load: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QuitDecision {
    Close,
    /// Unsaved edits: offer save, discard, cancel.
    Ask {
        suggested_name: String,
        /// The other A/B slot holds unsaved edits as well, which that save leaves out.
        other_slot: Option<AbSlot>,
    },
    /// Only the other A/B slot holds unsaved edits: offer to go there, discard, cancel.
    AskSlot(AbSlot),
}

impl Model {
    // ── Read access ──────────────────────────────────────────────────────────

    pub(crate) fn profiles(&self) -> &[String] {
        &self.profiles
    }

    pub(crate) fn saved_profile(&self, name: &str) -> Option<&SavedProfile> {
        self.saved.get(name)
    }

    pub(crate) fn devices_mapped_to(&self, profile: &str) -> Vec<String> {
        self.mappings
            .iter()
            .filter(|(_, p)| p == profile)
            .map(|(node, _)| node.clone())
            .collect()
    }

    /// The saved profile the chain came from.
    pub(crate) fn current_profile(&self) -> Option<&str> {
        self.current
            .as_deref()
            .filter(|name| self.profiles.iter().any(|p| p == name))
    }

    /// Differences from the current profile's file; `None` if there is none to compare.
    /// During a peek it stays as it was.
    pub(crate) fn recent_changes(&self) -> Option<Vec<Change>> {
        if let Hold::Peek(peek) = &self.hold {
            return peek.changes.clone();
        }
        match self.saved.get(self.current_profile()?)? {
            SavedProfile::Ready(saved) => Some(diff(saved, self.state()?, self.prefs.ui_mode)),
            SavedProfile::Unreadable { .. } => None,
        }
    }

    /// What to say when [`Self::recent_changes`] has nothing to list.
    pub(crate) const fn no_changes_text(&self) -> &'static str {
        if self.dirty {
            "Only tiny changes since last save."
        } else {
            "No changes since last save."
        }
    }

    /// Confirmed profile changes since the last call.
    pub(crate) fn take_profile_events(&mut self) -> Vec<ProfileEvent> {
        std::mem::take(&mut self.profile_events)
    }

    // ── Profiles ─────────────────────────────────────────────────────────────

    pub(crate) fn save_profile(&mut self, name: &str) -> Action {
        self.save_then(name, AfterSave::Stay)
    }

    fn save_then(&mut self, name: &str, then: AfterSave) -> Action {
        let Some(name) = self.parse_name(name) else {
            return Action::Refused;
        };
        if self.name_taken(&name) {
            Action::Confirm(Confirm::OverwriteProfile { name, then })
        } else {
            self.save_op(name, then)
        }
    }

    fn save_op(&mut self, name: ProfileName, then: AfterSave) -> Action {
        let load = self.load;
        self.run_op(Op::Save { name, then, load })
    }

    /// Do what the user agreed to.
    pub(crate) fn confirm(&mut self, confirm: Confirm) -> Action {
        match confirm {
            Confirm::OverwriteProfile { name, then } => self.save_op(name, then),
            Confirm::DeleteProfile { name, mapped } => self.run_op(Op::Delete { name, mapped }),
            Confirm::OverwriteFile { source, path } => self.export_to(source, path),
        }
    }

    pub(crate) fn load_profile(&mut self, name: &str) -> Action {
        match self.chain_snapshot() {
            Some(before) => self.run_op(Op::Load {
                name: name.to_owned(),
                before,
            }),
            None => Action::Refused,
        }
    }

    pub(crate) fn rename_profile(&mut self, from: &str, to: &str) -> Action {
        let Some(to) = self.parse_name(to) else {
            return Action::Refused;
        };
        if to.as_str() == from {
            return Action::Refused;
        }
        self.run_op(Op::Rename {
            from: from.to_owned(),
            to,
        })
    }

    /// Copy a profile as `X copy`, `X copy 2`, ...
    pub(crate) fn duplicate_profile(&mut self, from: &str) -> Action {
        let Some(to) = self.parse_name(&self.copy_name(from)) else {
            return Action::Refused;
        };
        self.run_op(Op::Duplicate {
            from: from.to_owned(),
            to,
        })
    }

    pub(crate) fn delete_profile(&self, name: &str) -> Action {
        Action::Confirm(Confirm::DeleteProfile {
            name: name.to_owned(),
            mapped: self.devices_mapped_to(name),
        })
    }

    /// Store a preset file as a profile and load it. It gets the file's name, or a free one
    /// like it: the daemon would replace a profile of the same name.
    pub(crate) fn import_preset(&mut self, path: PathBuf) -> Action {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        let name = match ProfileName::parse(stem.as_deref().unwrap_or_default()) {
            Ok(name) if self.name_taken(&name) => {
                ProfileName::parse(&self.copy_name(name.as_str()))
            }
            name => name,
        };
        if name == Err(NameError::TooLong) {
            self.say_error(NameError::TooLong.to_string());
            return Action::Refused;
        }
        let name = name.ok().map(|name| name.to_string());
        let Some(path) = self.utf8_path(path) else {
            return Action::Refused;
        };
        match self.chain_snapshot() {
            Some(before) => self.run_op(Op::Import { path, name, before }),
            None => Action::Refused,
        }
    }

    fn parse_name(&mut self, raw: &str) -> Option<ProfileName> {
        ProfileName::parse(raw)
            .map_err(|e| self.say_error(e.to_string()))
            .ok()
    }

    /// The first free one of `X copy`, `X copy 2`, ...
    fn copy_name(&self, base: &str) -> String {
        next_copy_name(base, |name| {
            ProfileName::parse(name).is_ok_and(|n| self.name_taken(&n))
        })
    }

    fn name_taken(&self, name: &ProfileName) -> bool {
        self.profiles.iter().any(|p| name.same_file(p))
    }

    // ── A/B slots ────────────────────────────────────────────────────────────
    // The edits belong to one slot; the other one keeps a sound to compare with.

    /// Keep the current sound in the slot that is not being edited.
    pub(crate) fn store_in_other_slot(&mut self) -> Action {
        self.store(other_slot(self.edited_slot()), SlotStep::Store)
    }

    fn store(&mut self, slot: AbSlot, step: SlotStep) -> Action {
        let action = self.run_op(Op::StoreSlot { slot, step });
        if action == Action::Started {
            let sound = self.shown().map(ProfileSummary::from);
            self.slots.set_origin(slot, self.origin(), sound);
        }
        action
    }

    /// Go on in slot `to`, keeping the current sound in the slot it belongs to. An empty
    /// `to` starts as a copy.
    pub(crate) fn switch_slot(&mut self, to: AbSlot) -> Action {
        let from = self.edited_slot();
        if from == to || !self.check_editable() {
            return Action::Refused;
        }
        let step = SlotStep::Switch;
        let action = match self.store(from, step) {
            Action::Started => match self.slot_content(to) {
                SlotContent::Empty => self.store(to, step),
                SlotContent::Stored | SlotContent::Unknown => self.recall(to, step),
            },
            refused @ (Action::Refused | Action::Confirm(_)) => refused,
        };
        if action == Action::Started {
            self.hold = Hold::Switch;
        }
        action
    }

    /// Hear the other slot until [`Self::end_peek`]. Neither step can be undone or counts
    /// as an edit.
    pub(crate) fn start_peek(&mut self) -> Action {
        if !self.check_editable() {
            return Action::Refused;
        }
        let from = self.edited_slot();
        let slot = other_slot(from);
        if self.slot_content(slot) == SlotContent::Empty {
            self.say_empty(slot);
            return Action::Refused;
        }
        let Some(before) = self.shown() else {
            return Action::Refused;
        };
        let changes = self.recent_changes();
        let step = SlotStep::Hear;
        let action = match self.store(from, step) {
            Action::Started => self.recall(slot, step),
            refused @ (Action::Refused | Action::Confirm(_)) => refused,
        };
        if action == Action::Started {
            self.hold = Hold::Peek(Box::new(Peek {
                slot,
                before,
                changes,
            }));
        }
        action
    }

    pub(crate) fn end_peek(&mut self) -> Action {
        // While reconnecting it stays: the new connection ends it.
        match &self.hold {
            Hold::Peek(peek) if self.connection.is_connected() => {
                let op = Op::RecallSlot {
                    slot: self.edited_slot(),
                    step: SlotStep::Return,
                    before: peek.before.clone(),
                };
                self.run_op(op)
            }
            Hold::Peek(_) | Hold::Free | Hold::Test | Hold::Load | Hold::Switch => Action::Refused,
        }
    }

    fn recall(&mut self, slot: AbSlot, step: SlotStep) -> Action {
        match self.chain_snapshot() {
            Some(before) => self.run_op(Op::RecallSlot { slot, step, before }),
            None => Action::Refused,
        }
    }

    fn say_empty(&mut self, slot: AbSlot) {
        let slot = slot_name(slot);
        self.say(format!("{slot} is empty: store a sound in it first"));
    }

    fn slot_stored(&mut self, slot: AbSlot, step: SlotStep) {
        self.slots.set(slot, SlotContent::Stored);
        self.changes |= Changes::STATE;
        match step {
            SlotStep::Store => self.say(format!("Stored in {}", slot_name(slot))),
            // Only the second store of a switch is for the other slot.
            SlotStep::Switch if slot != self.edited_slot() => {
                let from = slot_name(self.edited_slot());
                self.hold = Hold::Free;
                self.edit_in(slot);
                self.say(format!("{} starts as a copy of {from}", slot_name(slot)));
            }
            SlotStep::Switch | SlotStep::Hear | SlotStep::Return => {}
        }
    }

    fn slot_recalled(&mut self, slot: AbSlot, step: SlotStep, before: Snapshot) {
        self.slots.set(slot, SlotContent::Stored);
        self.overlay.clear_chain();
        self.changes |= Changes::STATE;
        match step {
            SlotStep::Hear => self.say(format!("Playing {}", slot_name(slot))),
            SlotStep::Return => {
                self.hold = Hold::Free;
                self.say(format!("Playing {}", slot_name(slot)));
            }
            SlotStep::Switch | SlotStep::Store => {
                self.hold = Hold::Free;
                self.history.record_alone(before);
                self.touch();
                if let Some(origin) = self.slots.origin(slot).cloned() {
                    self.return_to(&origin);
                    self.name_due = true;
                } else {
                    // Whoever stored it, it may be the sound of any profile.
                    self.loads += 1;
                    self.load = self.loads;
                    self.doubtful.push(self.load);
                }
                self.edit_in(slot);
                self.say(format!("Switched to {}", slot_name(slot)));
            }
        }
    }

    /// The daemon refuses a recall only when the slot is empty.
    fn slot_was_empty(&mut self, slot: AbSlot, step: SlotStep, before: Snapshot) {
        self.slots.set(slot, SlotContent::Empty);
        self.changes |= Changes::STATE;
        match step {
            SlotStep::Hear => {
                self.hold = Hold::Free;
                self.say_empty(slot);
            }
            SlotStep::Return => {
                self.hold = Hold::Free;
                self.play(before);
            }
            SlotStep::Switch | SlotStep::Store => {
                let step = SlotStep::Switch;
                if self.store(slot, step) != Action::Started {
                    self.hold = Hold::Free;
                }
            }
        }
    }

    // ── File dialogs ─────────────────────────────────────────────────────────

    /// Open a file dialog. Exports suggest the current profile's name.
    pub(crate) fn open_dialog(&mut self, purpose: Purpose) {
        let filename = match &purpose {
            Purpose::Export(ExportSource::Saved(name)) => name.clone(),
            Purpose::Export(ExportSource::Live) => {
                self.current_profile().unwrap_or("resonance").to_owned()
            }
            Purpose::LoadPreset
            | Purpose::LoadProfile
            | Purpose::LoadIr
            | Purpose::LoadMeasurement
            | Purpose::ImportTarget => String::new(),
        };
        let folder = self.folder_for(&purpose);
        let jobs = self.file_jobs.clone();
        self.dialog = Some(FileDialog::open(jobs, purpose, filename, folder));
        self.changes |= Changes::FILES;
    }

    /// Where a dialog starts, if not in its usual folder.
    fn folder_for(&self, purpose: &Purpose) -> Option<PathBuf> {
        let loaded = self.shown().and_then(|chain| chain.convolution);
        loaded
            .filter(|_| *purpose == Purpose::LoadIr)
            .and_then(|ir| Some(Path::new(&ir.path).parent()?.to_owned()))
            .or_else(|| self.folders.get(&discriminant(purpose)).cloned())
    }

    pub(crate) const fn dialog(&self) -> Option<&FileDialog> {
        self.dialog.as_ref()
    }

    /// For navigation, search and the name field.
    pub(crate) const fn dialog_mut(&mut self) -> Option<&mut FileDialog> {
        self.dialog.as_mut()
    }

    pub(crate) fn close_dialog(&mut self) {
        if let Some(dialog) = self.dialog.take() {
            let folder = dialog.browser.cwd().to_owned();
            self.folders.insert(discriminant(dialog.purpose()), folder);
        }
        self.changes |= Changes::FILES;
    }

    /// Do what the dialog's main button says.
    pub(crate) fn accept_dialog(&mut self, accept: Accept) -> Action {
        let Some(dialog) = &mut self.dialog else {
            return Action::Refused;
        };
        match (dialog.choice(), dialog.purpose().clone()) {
            (Choice::Load(_), purpose) => match dialog.pick() {
                Some(path) => self.load_picked(purpose, path),
                None => Action::Refused,
            },
            (Choice::Save(path), Purpose::Export(source)) => self.export_to(source, path),
            (Choice::Overwrite(path), Purpose::Export(source)) if accept == Accept::Button => {
                self.export_to(source, path)
            }
            // The dialog stays open, so "no" lets the user pick another name.
            (Choice::Overwrite(path), Purpose::Export(source)) => {
                Action::Confirm(Confirm::OverwriteFile { source, path })
            }
            (Choice::Nothing | Choice::Save(_) | Choice::Overwrite(_), _) => Action::Refused,
        }
    }

    /// Double click or Enter on a row: open the folder, or load the file.
    pub(crate) fn activate_dialog_row(&mut self, index: usize) -> Action {
        let Some(dialog) = &mut self.dialog else {
            return Action::Refused;
        };
        let purpose = dialog.purpose().clone();
        if purpose.is_save() {
            dialog.select(index);
        }
        match dialog.browser.activate(index) {
            Some(path) if !purpose.is_save() => self.load_picked(purpose, path),
            _ => Action::Refused,
        }
    }

    /// A measurement or target file the user chose, for the reference module.
    pub(crate) const fn take_picked_file(&mut self) -> Option<(Purpose, PathBuf)> {
        self.picked.take()
    }

    pub(super) fn on_files(&mut self, event: FsEvent) {
        self.changes |= Changes::FILES;
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if let Some(path) = dialog.apply(event) {
            let purpose = dialog.purpose().clone();
            // The status line already reports a refusal.
            let _shown = self.load_picked(purpose, path);
        }
    }

    fn load_picked(&mut self, purpose: Purpose, path: PathBuf) -> Action {
        self.close_dialog();
        match purpose {
            Purpose::LoadPreset | Purpose::LoadProfile => self.import_preset(path),
            Purpose::LoadIr => {
                self.load_convolution(path);
                Action::Started
            }
            Purpose::LoadMeasurement | Purpose::ImportTarget => {
                self.picked = Some((purpose, path));
                Action::Started
            }
            Purpose::Export(_) => Action::Refused,
        }
    }

    fn export_to(&mut self, source: ExportSource, path: PathBuf) -> Action {
        let Some(path) = self.utf8_path(path) else {
            return Action::Refused;
        };
        self.close_dialog();
        self.run_op(match source {
            ExportSource::Live => Op::ExportLive { path },
            ExportSource::Saved(name) => Op::ExportSaved { name, path },
        })
    }

    // ── Quit ─────────────────────────────────────────────────────────────────

    /// Ask before closing the window. Closing never stops the daemon or the tray.
    pub(crate) fn request_quit(&self) -> QuitDecision {
        match (self.dirty, self.unsaved_slot()) {
            (true, other_slot) => QuitDecision::Ask {
                suggested_name: self.current_profile().unwrap_or_default().to_owned(),
                other_slot,
            },
            (false, Some(slot)) => QuitDecision::AskSlot(slot),
            (false, None) => QuitDecision::Close,
        }
    }

    /// The other A/B slot, if the edits left there are in no profile. The daemon keeps a
    /// slot only while it runs, and a later run of the GUI no longer knows what is in it.
    fn unsaved_slot(&self) -> Option<AbSlot> {
        let slot = other_slot(self.edited_slot());
        let origin = self.slots.origin(slot).filter(|origin| origin.dirty)?;
        let sound = self.slots.sound(slot)?;
        let saved = origin
            .profile
            .as_ref()
            .and_then(|name| self.saved.get(name));
        // A copy of it may have been saved from the slot in use since.
        let in_file = matches!(saved, Some(SavedProfile::Ready(saved)) if saved == sound);
        (!in_file && self.slot_content(slot) == SlotContent::Stored).then_some(slot)
    }

    /// Save, then report [`Changes::QUIT`]. A failed save keeps the window open.
    pub(crate) fn save_and_quit(&mut self, name: &str) -> Action {
        self.save_then(name, AfterSave::Quit)
    }

    // ── Outcomes ─────────────────────────────────────────────────────────────

    pub(super) fn on_op_done(
        &mut self,
        op: Op,
        revision: u64,
        result: Result<OpOutput, CommandError>,
    ) {
        if op.loads_profile() && matches!(self.hold, Hold::Load) {
            self.hold = Hold::Free;
        }
        match result {
            Ok(output) => self.op_succeeded(op, revision, output),
            Err(error) => {
                if let (Op::RecallSlot { slot, step, before }, CommandError::Daemon(_)) =
                    (&op, &error)
                {
                    return self.slot_was_empty(*slot, *step, before.clone());
                }
                // A peek stays until the new connection ends it.
                if matches!(self.hold, Hold::Switch) {
                    self.hold = Hold::Free;
                }
                self.say_error(failure_text(&op, &error));
            }
        }
    }

    fn op_succeeded(&mut self, op: Op, revision: u64, output: OpOutput) {
        match op {
            Op::Save { name, then, load } => {
                let name = name.to_string();
                self.mark_saved(revision);
                // The files are read again only after the next snapshot.
                match self.shown().filter(|_| self.revision == revision) {
                    Some(shown) => {
                        let saved = SavedProfile::Ready(shown.into());
                        self.saved.insert(name.clone(), saved);
                    }
                    None => {
                        self.saved.remove(&name);
                    }
                }
                self.doubtful.retain(|doubtful| *doubtful != load);
                for step in self.origins() {
                    if step.load == load {
                        step.profile = Some(name.clone());
                    } else if step.profile.as_ref() == Some(&name) {
                        // The file no longer holds the sound of that load.
                        step.dirty = true;
                    }
                }
                self.say(format!("Saved \u{201c}{name}\u{201d}"));
                // Undo may have led to another profile since.
                if load == self.load {
                    self.current = Some(name.clone());
                }
                self.just_named = Some(name.clone());
                self.emit(ProfileEvent::Saved { name });
                if then == AfterSave::Quit {
                    self.changes |= Changes::QUIT;
                }
            }
            Op::Load { name, before } => {
                self.say_loaded(format!("Loaded \u{201c}{name}\u{201d}"));
                self.activated(name, before, revision);
            }
            Op::MapDevice {
                node,
                profile,
                before,
            } => {
                // The daemon loads it at once for the device in use, and an older one goes on
                // reporting the profile from before.
                let active = self.state().and_then(|s| s.active_output.as_deref());
                if active == Some(node.as_str()) {
                    self.say_loaded(format!("Loaded \u{201c}{profile}\u{201d} for this device"));
                    self.activated(profile, before, revision);
                }
            }
            Op::Import { path, before, .. } => {
                let name = match output {
                    OpOutput::Imported(name) => name,
                    OpOutput::Done => path,
                };
                self.say_loaded(format!("Imported \u{201c}{}\u{201d}", file_name(&name)));
                self.activated(name, before, revision);
            }
            Op::Rename { from, to } => {
                let to = to.to_string();
                let untouched = self.current.as_ref() == Some(&from)
                    && matches!(self.hold, Hold::Free)
                    && !self.dirty
                    && self
                        .recent_changes()
                        .is_some_and(|changes| changes.is_empty());
                self.replace_name(&from, Some(&to));
                // The daemon learns the new name only by loading it. Over an edited sound that
                // waits for the file to be read under its new name.
                if untouched {
                    self.send(Command::LoadProfile { name: to.clone() });
                } else {
                    self.name_due |= self.current.as_ref() == Some(&to);
                }
                self.say(format!("Renamed to \u{201c}{to}\u{201d}"));
                self.emit(ProfileEvent::Renamed { from, to });
            }
            Op::Duplicate { from, to } => {
                let to = to.to_string();
                self.say(format!("Created \u{201c}{to}\u{201d}"));
                self.emit(ProfileEvent::Duplicated { from, to });
            }
            Op::Delete { name, .. } => {
                self.replace_name(&name, None);
                self.say(format!("Deleted \u{201c}{name}\u{201d}"));
                self.emit(ProfileEvent::Deleted { name });
            }
            Op::ExportSaved { name, path } => {
                self.say(format!(
                    "Exported \u{201c}{name}\u{201d} to {}",
                    file_name(&path)
                ));
            }
            Op::ExportLive { path } => {
                let path = file_name(&path);
                let text = match self.current_profile() {
                    Some(name) => format!("Exported \u{201c}{name}\u{201d} to {path}"),
                    None => format!("Exported to {path}"),
                };
                self.say(text);
            }
            Op::StoreSlot { slot, step } => self.slot_stored(slot, step),
            Op::RecallSlot { slot, step, before } => self.slot_recalled(slot, step, before),
        }
    }

    /// The chain was replaced by `name`; undo leads back to `before`.
    fn activated(&mut self, name: String, before: Snapshot, revision: u64) {
        // A save or a rename may have finished since the load was asked for.
        let origin = self.origin();
        self.history.record_alone(Snapshot { origin, ..before });
        self.overlay.clear_chain();
        self.mark_saved(revision);
        self.just_named = Some(name.clone());
        self.now_playing(name);
    }

    /// Say what is about to take over, and that unsaved edits are not lost with it.
    fn say_loaded(&mut self, text: String) {
        if self.dirty {
            self.say(format!(
                "{text} over unsaved changes: {MODIFIER}+Z brings them back"
            ));
        } else {
            self.say(text);
        }
    }

    fn now_playing(&mut self, name: String) {
        self.loads += 1;
        self.load = self.loads;
        self.unsure = false;
        self.current = Some(name.clone());
        let load = self.load;
        self.emit(ProfileEvent::Activated { name, load });
    }

    /// Undo or redo is about to bring back a sound of `origin`.
    pub(super) fn return_to(&mut self, origin: &Origin) {
        // Within one load the profile can only have got another name since.
        if origin.load == self.load {
            return;
        }
        let profile = origin.profile.clone();
        (self.load, self.dirty) = (origin.load, origin.dirty);
        self.current.clone_from(&profile);
        let load = self.load;
        self.emit(ProfileEvent::Returned { profile, load });
    }

    /// The saved profile `from` has another name now, or is gone.
    fn replace_name(&mut self, from: &str, to: Option<&str>) {
        let origins = self.history.origins().chain(self.slots.origins());
        let names = origins.map(|origin| &mut origin.profile);
        for name in names.chain([&mut self.current]) {
            if name.as_deref() == Some(from) {
                *name = to.map(str::to_owned);
            }
        }
    }

    /// Edits made after the request are still unsaved.
    fn mark_saved(&mut self, revision: u64) {
        if self.revision == revision {
            self.dirty = false;
        }
        self.changes |= Changes::PROFILES | Changes::STATE;
    }

    fn emit(&mut self, event: ProfileEvent) {
        self.profile_events.push(event);
        self.changes |= Changes::PROFILE_EVENTS | Changes::PROFILES;
    }

    /// Notice loads made by another client or by a device switch in a new snapshot.
    pub(super) fn follow_daemon(&mut self, raw: &DaemonState) {
        let just_named = self.just_named.take();
        if let Some(name) = self.loaded_again(raw) {
            self.loaded_elsewhere(name);
        } else {
            self.follow_preset(raw.current_preset.clone(), just_named.as_deref());
        }
    }

    /// The profile the daemon has loaded although it named it before too. The names say
    /// nothing then: undo can lead to another profile without the daemon knowing.
    fn loaded_again(&self, raw: &DaemonState) -> Option<String> {
        let name = raw.current_preset.clone()?;
        if self.seen_preset != SeenPreset::Seen(Some(name.clone())) {
            return None;
        }
        let loaded = match &self.connection {
            Connection::Connected(live) => {
                raw.active_output != live.raw.active_output
                    && raw.mapped_profile.as_ref() == Some(&name)
            }
            Connection::Reconnecting(_) | Connection::Disconnected | Connection::Connecting => {
                self.starts_anew(raw) && self.is_other_profile(&name)
            }
        };
        loaded.then_some(name)
    }

    /// Whether this first snapshot of a connection is not where the last one ended.
    pub(super) fn starts_anew(&self, raw: &DaemonState) -> bool {
        match &self.connection {
            Connection::Connected(_) => false,
            // A stall changes nothing, a restart does. The last edit may have been lost.
            Connection::Reconnecting(live) => [&live.raw, &live.view]
                .into_iter()
                .all(|had| ProfileSummary::from(had) != ProfileSummary::from(raw)),
            Connection::Disconnected | Connection::Connecting => true,
        }
    }

    /// The sound is unsaved exactly when it differs from the profile's file, whoever changed
    /// it. Without a file to compare with, every edit counts.
    pub(super) fn compare_with_saved(&mut self) {
        // A listening test and the other slot are not what a save would write.
        if !matches!(self.hold, Hold::Free) {
            return;
        }
        let Some(differs) = self.differs_from_saved() else {
            return;
        };
        // Load 0 is what played before the GUI started.
        if std::mem::take(&mut self.unsure) && differs && self.load == 0 {
            self.doubtful.push(self.load);
        }
        if self.dirty != differs {
            self.dirty = differs;
            self.changes |= Changes::STATE;
        }
    }

    /// Exact, unlike [`Self::recent_changes`], which lists what can be read.
    fn differs_from_saved(&self) -> Option<bool> {
        match self.saved.get(self.current_profile()?)? {
            SavedProfile::Ready(saved) => Some(*saved != ProfileSummary::from(self.shown()?)),
            SavedProfile::Unreadable { .. } => None,
        }
    }

    /// Not so after a rename: the daemon goes on using the old name.
    fn is_other_profile(&self, name: &str) -> bool {
        self.current.as_deref() != Some(name) && self.profiles.iter().any(|p| p == name)
    }

    fn follow_preset(&mut self, preset: Option<String>, just_named: Option<&str>) {
        let seen = SeenPreset::Seen(preset.clone());
        if self.seen_preset == seen {
            return;
        }
        let first = self.seen_preset == SeenPreset::NotYet;
        self.seen_preset = seen;
        // A load that was only to make the daemon name the sound is no news. Whatever was
        // asked before it is done by then too, and another name means that nothing is left.
        let now = self.now();
        let asked = self
            .asked
            .iter()
            .position(|(name, until)| now < *until && Some(name) == preset.as_ref());
        self.asked
            .drain(..asked.map_or(self.asked.len(), |at| at + 1));
        if self.current == preset
            || asked.is_some()
            || (preset.is_some() && just_named == preset.as_deref())
        {
            return;
        }
        self.changes |= Changes::PROFILES;
        match preset {
            // The first snapshot only tells what was loaded before the GUI started.
            Some(name) if !first => self.loaded_elsewhere(name),
            preset => self.current = preset,
        }
    }

    fn loaded_elsewhere(&mut self, name: String) {
        if let Some(before) = self.shown() {
            self.history.record_alone(before);
        }
        // Nobody asked for it here, so it is news only when edits are at stake.
        if self.dirty {
            // A preset file goes by its whole path.
            self.say_loaded(format!("Loaded \u{201c}{}\u{201d}", file_name(&name)));
        }
        self.overlay.clear_chain();
        self.dirty = false;
        // Whatever a peek or a switch would go back to is no longer what plays.
        self.hold = Hold::Free;
        self.changes |= Changes::STATE;
        self.now_playing(name);
    }
}

pub(crate) const fn other_slot(slot: AbSlot) -> AbSlot {
    match slot {
        AbSlot::A => AbSlot::B,
        AbSlot::B => AbSlot::A,
    }
}

pub(crate) const fn slot_name(slot: AbSlot) -> &'static str {
    match slot {
        AbSlot::A => "A",
        AbSlot::B => "B",
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The reason comes first: a long line loses its end. The daemon puts the whole path there.
pub(super) fn file_failure(path: &str, doing: &str, error: &CommandError) -> String {
    let text = with_causes(error);
    let reason = text
        .split_once(&format!("'{path}': "))
        .map_or(text.as_str(), |(_, reason)| reason);
    format!("{reason} · could not {doing} {}", file_name(path))
}

fn failure_text(op: &Op, error: &CommandError) -> String {
    let what = match op {
        Op::Save { name, .. } => format!("Could not save \u{201c}{name}\u{201d}"),
        Op::Load { name, .. } => format!("Could not load \u{201c}{name}\u{201d}"),
        Op::Rename { from, .. } => format!("Could not rename \u{201c}{from}\u{201d}"),
        Op::Duplicate { from, .. } => format!("Could not duplicate \u{201c}{from}\u{201d}"),
        Op::Delete { name, .. } => format!("Could not delete \u{201c}{name}\u{201d}"),
        Op::Import { path, .. } => return file_failure(path, "import", error),
        Op::ExportLive { path } | Op::ExportSaved { path, .. } => {
            return file_failure(path, "export", error);
        }
        Op::StoreSlot { slot, .. } => format!("Could not store {}", slot_name(*slot)),
        Op::RecallSlot { slot, .. } => format!("Could not recall {}", slot_name(*slot)),
        Op::MapDevice { profile, .. } => {
            format!("Could not set \u{201c}{profile}\u{201d} for this device")
        }
    };
    format!("{what}: {}", with_causes(error))
}
