//! Profiles, preset files, A/B slots, file dialogs and the quit prompt.

use super::browser::{Choice, ExportSource, FileDialog, FsEvent, Purpose};
use super::labels::{next_copy_name, plural_s};
use super::profiles::{Change, ProfileName, SavedProfile, diff};
use super::worker::{AfterSave, CommandError, Op, OpOutput, Request};
use super::{Changes, Model, SeenPreset};
use resonance_ipc::AbSlot;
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

/// A slot heard only while a key is held: letting go leads back to `back`, with the
/// unsaved mark as it was.
#[derive(Debug)]
pub(super) struct Peek {
    back: AbSlot,
    dirty: bool,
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
                format!("Profile '{name}' already exists.\nOverwrite it with the current settings?")
            }
            Self::DeleteProfile { name, mapped } => {
                let question = format!("Really delete profile '{name}'?\nThis cannot be undone.");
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
                format!("'{}' already exists.\nReplace it?", path.display())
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
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QuitDecision {
    Close,
    /// Unsaved edits: offer save, discard, cancel.
    Ask {
        suggested_name: String,
    },
}

impl Model {
    // ── Read access ──────────────────────────────────────────────────────────

    pub(crate) fn profiles(&self) -> &[String] {
        &self.profiles
    }

    pub(crate) fn saved_profile(&self, name: &str) -> Option<&SavedProfile> {
        self.saved.get(name)
    }

    /// Preset files the daemon found.
    pub(crate) fn presets(&self) -> &[String] {
        &self.presets
    }

    pub(crate) fn mappings(&self) -> &[(String, String)] {
        &self.mappings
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
    pub(crate) fn recent_changes(&self) -> Option<Vec<Change>> {
        match self.saved.get(self.current_profile()?)? {
            SavedProfile::Ready(saved) => Some(diff(saved, self.state()?)),
            SavedProfile::Unreadable { .. } => None,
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
            self.run_op(Op::Save { name, then })
        }
    }

    /// Do what the user agreed to.
    pub(crate) fn confirm(&mut self, confirm: Confirm) -> Action {
        match confirm {
            Confirm::OverwriteProfile { name, then } => self.run_op(Op::Save { name, then }),
            Confirm::DeleteProfile { name, mapped } => self.run_op(Op::Delete { name, mapped }),
            Confirm::OverwriteFile { source, path } => self.export_to(source, path),
        }
    }

    pub(crate) fn load_profile(&mut self, name: &str) -> Action {
        self.run_op(Op::Load {
            name: name.to_owned(),
        })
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
        let to = next_copy_name(from, |name| {
            ProfileName::parse(name).is_ok_and(|n| self.name_taken(&n))
        });
        let Some(to) = self.parse_name(&to) else {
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

    /// Store a preset file as a profile and load it.
    pub(crate) fn import_preset(&mut self, path: PathBuf) -> Action {
        match self.utf8_path(path) {
            Some(path) => self.run_op(Op::Import { path }),
            None => Action::Refused,
        }
    }

    /// Apply a preset file without storing it as a profile.
    pub(crate) fn load_preset_file(&mut self, path: &str) -> Action {
        match self.chain_snapshot() {
            Some(before) => self.run_op(Op::LoadFile {
                path: path.to_owned(),
                before,
            }),
            None => Action::Refused,
        }
    }

    pub(crate) fn refresh_presets(&mut self) {
        self.request(Request::RefreshPresets);
    }

    fn parse_name(&mut self, raw: &str) -> Option<ProfileName> {
        let name = ProfileName::parse(raw).ok();
        if name.is_none() {
            self.say_error("Enter a profile name");
        }
        name
    }

    fn name_taken(&self, name: &ProfileName) -> bool {
        self.profiles.iter().any(|p| name.same_file(p))
    }

    // ── A/B slots ────────────────────────────────────────────────────────────

    pub(crate) fn store_slot(&mut self, slot: AbSlot) -> Action {
        self.run_op(Op::StoreSlot(slot))
    }

    pub(crate) fn recall_slot(&mut self, slot: AbSlot) -> Action {
        match self.chain_snapshot() {
            Some(before) => self.run_op(Op::RecallSlot { slot, before }),
            None => Action::Refused,
        }
    }

    /// Go on from `from` to `to`, keeping the sound of the first in its slot. An empty
    /// `to` starts as a copy.
    pub(crate) fn switch_slot(&mut self, from: AbSlot, to: AbSlot) -> Action {
        match self.store_slot(from) {
            Action::Started if self.has_slot(to) => self.recall_slot(to),
            Action::Started => self.store_slot(to),
            refused @ (Action::Refused | Action::Confirm(_)) => refused,
        }
    }

    /// Hear `to` until [`Self::end_peek`]. Neither step can be undone or counts as an edit.
    pub(crate) fn start_peek(&mut self, from: AbSlot, to: AbSlot) -> Action {
        if self.peek.is_some() {
            return Action::Refused;
        }
        if !self.has_slot(to) {
            let to = slot_name(to);
            self.say(format!("{to} is empty: store a sound in it first"));
            return Action::Refused;
        }
        match self.store_slot(from) {
            Action::Started => {
                self.peek = Some(Peek {
                    back: from,
                    dirty: self.dirty,
                });
                self.recall_slot(to)
            }
            refused @ (Action::Refused | Action::Confirm(_)) => refused,
        }
    }

    pub(crate) fn end_peek(&mut self) -> Action {
        match self.peek.as_ref().map(|peek| peek.back) {
            Some(back) => self.recall_slot(back),
            None => Action::Refused,
        }
    }

    /// A recall that belongs to a peek; `false` when it is an ordinary one.
    fn peeked(&mut self, slot: AbSlot) -> bool {
        let Some(peek) = &self.peek else {
            return false;
        };
        self.overlay.clear_chain();
        if peek.back == slot {
            self.dirty = peek.dirty;
            self.peek = None;
        }
        self.changes |= Changes::PROFILES | Changes::STATE;
        true
    }

    // ── File dialogs ─────────────────────────────────────────────────────────

    /// Open a file dialog. Exports suggest the current profile's name.
    pub(crate) fn open_dialog(&mut self, purpose: Purpose) {
        let filename = match &purpose {
            Purpose::Export(ExportSource::Saved(name)) => name.clone(),
            Purpose::Export(ExportSource::Live | ExportSource::Apo) => {
                self.current_profile().unwrap_or("resonance").to_owned()
            }
            Purpose::LoadPreset
            | Purpose::LoadIr
            | Purpose::LoadMeasurement
            | Purpose::ImportTarget => String::new(),
        };
        self.dialog = Some(FileDialog::open(self.file_jobs.clone(), purpose, filename));
        self.changes |= Changes::FILES;
    }

    pub(crate) const fn dialog(&self) -> Option<&FileDialog> {
        self.dialog.as_ref()
    }

    /// For navigation, search and the name field.
    pub(crate) const fn dialog_mut(&mut self) -> Option<&mut FileDialog> {
        self.dialog.as_mut()
    }

    pub(crate) fn close_dialog(&mut self) {
        self.dialog = None;
        self.changes |= Changes::FILES;
    }

    /// Do what the dialog's main button says.
    pub(crate) fn accept_dialog(&mut self, accept: Accept) -> Action {
        let Some(dialog) = &self.dialog else {
            return Action::Refused;
        };
        match (dialog.choice(), dialog.purpose().clone()) {
            (Choice::Load(path), purpose) => self.load_picked(purpose, path),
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
            Purpose::LoadPreset => self.import_preset(path),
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
            ExportSource::Apo => Op::ExportApo { path },
        })
    }

    // ── Quit ─────────────────────────────────────────────────────────────────

    /// Ask before closing the window. Closing never stops the daemon or the tray.
    pub(crate) fn request_quit(&self) -> QuitDecision {
        if self.dirty {
            QuitDecision::Ask {
                suggested_name: self.current_profile().unwrap_or_default().to_owned(),
            }
        } else {
            QuitDecision::Close
        }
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
        match result {
            Ok(output) => self.op_succeeded(op, revision, output),
            Err(error) => {
                if matches!(op, Op::StoreSlot(_) | Op::RecallSlot { .. }) {
                    self.peek = None;
                }
                self.fail(&failure_text(&op), &error);
            }
        }
    }

    fn op_succeeded(&mut self, op: Op, revision: u64, output: OpOutput) {
        match op {
            Op::Save { name, then } => {
                let name = name.to_string();
                self.mark_saved(revision);
                self.say(format!("Saved '{name}'"));
                self.current = Some(name.clone());
                self.emit(ProfileEvent::Saved { name });
                if then == AfterSave::Quit {
                    self.changes |= Changes::QUIT;
                }
            }
            Op::Load { name } => {
                self.say(format!("Loaded '{name}'"));
                self.activated(name, revision);
            }
            Op::Import { path } => {
                let name = match output {
                    OpOutput::Imported(name) => name,
                    OpOutput::Done => path,
                };
                self.say(format!("Imported '{name}'"));
                self.activated(name, revision);
            }
            Op::LoadFile { path, before } => {
                self.say(format!("Loaded {}", file_name(&path)));
                self.history.record_alone(before);
                self.activated(path, revision);
            }
            Op::Rename { from, to } => {
                let to = to.to_string();
                if self.current.as_ref() == Some(&from) {
                    self.current = Some(to.clone());
                }
                self.say(format!("Renamed to '{to}'"));
                self.emit(ProfileEvent::Renamed { from, to });
            }
            Op::Duplicate { from, to } => {
                let to = to.to_string();
                self.say(format!("Created '{to}'"));
                self.emit(ProfileEvent::Duplicated { from, to });
            }
            Op::Delete { name, .. } => {
                if self.current.as_ref() == Some(&name) {
                    self.current = None;
                }
                self.say(format!("Deleted '{name}'"));
                self.emit(ProfileEvent::Deleted { name });
            }
            Op::ExportSaved { name, path } => self.say(format!("Exported '{name}' to {path}")),
            Op::ExportLive { path } | Op::ExportApo { path } => {
                let text = match self.current_profile() {
                    Some(name) => format!("Exported '{name}' to {path}"),
                    None => format!("Exported to {path}"),
                };
                self.say(text);
            }
            Op::StoreSlot(slot) => {
                match slot {
                    AbSlot::A => self.slots.a = true,
                    AbSlot::B => self.slots.b = true,
                }
                self.slots.last = Some((slot, revision));
                if self.peek.is_none() {
                    self.say(format!("Stored in {}", slot_name(slot)));
                }
                self.changes |= Changes::STATE;
            }
            Op::RecallSlot { slot, before } => {
                if self.peeked(slot) {
                    self.say(format!("Playing {}", slot_name(slot)));
                    return;
                }
                self.history.record_alone(before);
                self.overlay.clear_chain();
                self.touch();
                self.slots.last = Some((slot, self.revision));
                self.say(format!("Recalled {}", slot_name(slot)));
            }
        }
    }

    /// The chain was replaced by `name`.
    fn activated(&mut self, name: String, revision: u64) {
        self.overlay.clear_chain();
        self.slots.last = None;
        self.mark_saved(revision);
        self.current = Some(name.clone());
        self.emit(ProfileEvent::Activated { name });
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

    /// Notice loads made by another client or by a device switch.
    pub(super) fn follow_preset(&mut self, preset: Option<String>) {
        let seen = SeenPreset::Seen(preset.clone());
        if self.seen_preset == seen {
            return;
        }
        let first = self.seen_preset == SeenPreset::NotYet;
        self.seen_preset = seen;
        if self.current == preset {
            return;
        }
        self.current.clone_from(&preset);
        self.slots.last = None;
        self.changes |= Changes::PROFILES;
        // The first snapshot only tells what was loaded before the GUI started.
        if let Some(name) = preset.filter(|_| !first) {
            self.emit(ProfileEvent::Activated { name });
        }
    }
}

const fn slot_name(slot: AbSlot) -> &'static str {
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

fn failure_text(op: &Op) -> String {
    match op {
        Op::Save { name, .. } => format!("Could not save '{name}'"),
        Op::Load { name } => format!("Could not load '{name}'"),
        Op::Rename { from, .. } => format!("Could not rename '{from}'"),
        Op::Duplicate { from, .. } => format!("Could not duplicate '{from}'"),
        Op::Delete { name, .. } => format!("Could not delete '{name}'"),
        Op::Import { path } => format!("Could not import {}", file_name(path)),
        Op::LoadFile { path, .. } => format!("Could not load {}", file_name(path)),
        Op::ExportLive { path } | Op::ExportSaved { path, .. } | Op::ExportApo { path } => {
            format!("Could not export {}", file_name(path))
        }
        Op::StoreSlot(slot) => format!("Could not store {}", slot_name(*slot)),
        Op::RecallSlot { slot, .. } => format!("Could not recall {}", slot_name(*slot)),
    }
}
