// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tags are changed in three steps. [`crate::tags::plan_write`] computes the changes
//! without touching the file, so they can be shown first. [`crate::tags::apply_plan`]
//! writes them and returns a [`crate::tags::TagBackup`] of the values it replaced.
//! [`crate::tags::undo`] puts those values back. [`crate::tags::WriteLog`] keeps the backups of a
//! write on disk, so the write can be undone later by another run.

mod base64;
mod edit;
mod flac;
mod history;
mod id3v2;
pub(crate) mod label;
mod mp4;
mod native;
mod ogg;
mod preset;
mod replace;
mod riff_info;
mod serato;
mod vorbis;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::analysis::TrackAnalysis;
use crate::confidence::Confidence;
use crate::detect::Analysis;
use crate::error::EuphoriaError;
use crate::key::Key;
pub use edit::{EditableTags, FieldEdit, TagField, TextChange, plan_edit, read_editable_tags};
pub use history::{
    LoggedWrite, LoggedWriteSummary, RewriteStage, UndoneWrite, WriteLog, WrittenValues,
    default_write_log_directory, undo_last_write, undo_last_write_with_observer, write_history,
};
use id3v2::COMMENT as ID3_COMMENT;
pub use label::LabelPlacement;
use mp4::TEMPO as MP4_TEMPO;
use native::{Purpose, TagFile};
pub use preset::DjSoftware;
pub use serato::{
    GridOutcome, PlacedCue, SERATO_CUE_COLOURS, SERATO_ENERGY_CUE_COLOURS, SERATO_HOT_CUES,
    SeratoCue, SeratoGrid, SeratoLoop, SeratoMarkers, SeratoReport, SeratoSkip, add_serato_markers,
    add_serato_markers_from, describe_serato_value, serato_field_name,
};

const BPM_MATCH_TOLERANCE: f64 = 0.005;

/// The kind of tag a file stores its metadata in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TagFormat {
    /// ID3v2 frames, used by MP3, WAV and AIFF files.
    Id3v2,
    /// MP4 atoms, used by M4A files.
    Mp4,
    /// Vorbis comments, used by FLAC files.
    VorbisComments,
}

impl TagFormat {
    /// The fields that hold the title, the first being the one written.
    pub fn title_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &["TIT2"],
            TagFormat::Mp4 => &["©nam"],
            TagFormat::VorbisComments => &["TITLE"],
        }
    }

    /// The fields that hold the artist, the first being the one written.
    pub fn artist_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &["TPE1"],
            TagFormat::Mp4 => &["©ART"],
            TagFormat::VorbisComments => &["ARTIST"],
        }
    }

    fn key_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &[preset::ID3_KEY],
            TagFormat::Mp4 => &[preset::MP4_INITIAL_KEY, preset::MP4_KEY],
            TagFormat::VorbisComments => &[preset::VORBIS_INITIAL_KEY, preset::VORBIS_KEY],
        }
    }

    fn bpm_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &[preset::ID3_BPM],
            TagFormat::Mp4 => &[preset::MP4_FREEFORM_BPM, MP4_TEMPO],
            TagFormat::VorbisComments => &[preset::VORBIS_BPM, preset::VORBIS_TEMPO],
        }
    }

    /// The fields that hold a comment, the first being the one written.
    pub fn comment_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &[ID3_COMMENT, riff_info::COMMENT],
            TagFormat::Mp4 => &["©cmt"],
            TagFormat::VorbisComments => &["COMMENT", "DESCRIPTION"],
        }
    }

    /// The fields that hold a grouping, the first being the one written.
    pub fn grouping_fields(self) -> &'static [&'static str] {
        match self {
            TagFormat::Id3v2 => &["TIT1", "GRP1"],
            TagFormat::Mp4 => &["©grp"],
            TagFormat::VorbisComments => &["GROUPING"],
        }
    }
}

/// The tag values of one file that matter to a DJ library. A field is
/// `None` when the file does not have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackTags {
    /// The kind of tag the values were read from.
    pub format: TagFormat,
    /// The track title.
    pub title: Option<String>,
    /// The track artist.
    pub artist: Option<String>,
    /// The key field, in whatever notation it was written.
    pub key: Option<String>,
    /// The tempo field as text.
    pub bpm: Option<String>,
    /// The comment.
    pub comment: Option<String>,
    /// The grouping.
    pub grouping: Option<String>,
}

/// Reads the title, artist, key, tempo, comment and grouping of a file.
pub fn read_tags(path: &Path) -> Result<TrackTags, EuphoriaError> {
    let file = TagFile::load(path, Purpose::Reading)?;
    let format = file.format();
    Ok(TrackTags {
        format,
        title: file.first_of(format.title_fields())?,
        artist: file.first_of(format.artist_fields())?,
        key: file.first_of(format.key_fields())?,
        bpm: file.first_of(format.bpm_fields())?,
        comment: file.first_of(format.comment_fields())?,
        grouping: file.first_of(format.grouping_fields())?,
    })
}

/// How a key is spelled in the key field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum KeyNotation {
    /// Camelot codes such as "8A".
    #[default]
    Camelot,
    /// Short musical names such as "Am".
    Musical,
    /// Open Key codes such as "1m", the notation Traktor uses for its own
    /// keys.
    OpenKey,
}

impl KeyNotation {
    /// The key written in this notation.
    pub fn spell(self, key: Key) -> String {
        match self {
            KeyNotation::Camelot => key.camelot(),
            KeyNotation::Musical => key.short_name(),
            KeyNotation::OpenKey => key.open_key(),
        }
    }
}

/// What an analysis found, as far as tags record it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TagValues {
    /// The detected key.
    pub key: Option<Key>,
    /// The detected tempo in beats per minute.
    pub bpm: Option<f32>,
    /// The energy rating, from 1 to 10.
    pub energy: Option<u8>,
    /// How far to trust the key. `None` means nothing rates it, as for a
    /// key the user set, and counts as trusted.
    pub key_confidence: Option<Confidence>,
    /// How far to trust the tempo. `None` means nothing rates it, as for a
    /// tempo the user set, and counts as trusted.
    pub bpm_confidence: Option<Confidence>,
}

impl TagValues {
    /// These values with the key and tempo `correction` confirmed as right
    /// counting as trusted, like a value the user set: "Looks right" is the
    /// user's decision, so a low rating no longer keeps it out of a write
    /// that skips low confidence.
    #[must_use]
    pub fn with_confirmations(self, correction: &crate::correction::Correction) -> Self {
        Self {
            key_confidence: if correction.key_confirmed {
                None
            } else {
                self.key_confidence
            },
            bpm_confidence: if correction.bpm_confirmed {
                None
            } else {
                self.bpm_confidence
            },
            ..self
        }
    }
}

impl From<&TrackAnalysis> for TagValues {
    fn from(analysis: &TrackAnalysis) -> Self {
        Self {
            key: analysis.key,
            bpm: analysis.bpm,
            energy: analysis.energy,
            key_confidence: analysis.key_confidence(),
            bpm_confidence: analysis.tempo_confidence(),
        }
    }
}

impl From<&Analysis> for TagValues {
    fn from(analysis: &Analysis) -> Self {
        Self {
            key: analysis.key,
            bpm: analysis.tempo,
            energy: None,
            key_confidence: None,
            bpm_confidence: None,
        }
    }
}
/// What a label says: which parts it names, each spelled the way the
/// matching field is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum LabelContent {
    /// The key and the energy, "8A - Energy 7".
    #[default]
    KeyAndEnergy,
    /// The key only, "8A".
    Key,
    /// The energy only, "Energy 7".
    Energy,
    /// The key, the tempo and the energy, "8A - 124 - Energy 7". The
    /// tempo is written as a whole number, like the tempo field.
    KeyTempoAndEnergy,
}

/// What [`plan_write`] writes and where.
///
/// The default writes the key as a Camelot code and the tempo to the fields
/// every common program reads, and puts a label such as "8A - Energy 7" in
/// front of the comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagWriteOptions {
    /// The notation of the key, in the key field and in the label.
    pub key_notation: KeyNotation,
    /// Whether the tempo is written.
    pub write_bpm: bool,
    /// Where the key and energy label goes. The energy rating has no tag
    /// field of its own that DJ programs read, so the label is the only
    /// place it is written.
    pub label: LabelPlacement,
    /// What the label says: the key, the energy, both, or both with the
    /// tempo between them.
    pub label_content: LabelContent,
    /// The notation used inside the label. `None` means the same as
    /// [`TagWriteOptions::key_notation`]; a DJ program can show its key
    /// field in one notation while the label uses another.
    pub label_notation: Option<KeyNotation>,
    /// Camelot and Open Key numbers 1 to 9 are written with a leading
    /// zero, "05A", in the key field and in the label, so that text
    /// sorting keeps them together.
    pub pad_camelot: bool,
    /// The DJ program whose fields are written.
    pub preset: DjSoftware,
    /// Leave a key or tempo the file already has, when it can be read, and
    /// say so in [`WritePlan::skipped`], unless Euphoria itself wrote that
    /// value in an earlier write that [`WrittenValues`] knows of. The
    /// default is `false`, which replaces what is there; the `tags write`
    /// command and the desktop app turn it on.
    pub keep_existing: bool,
    /// Leave out a key or tempo whose [`TagValues`] rate it
    /// [`Confidence::Low`], and say so in [`WritePlan::skipped`]. The
    /// default is `false`; the `tags write` command and the desktop app
    /// turn it on.
    pub skip_low_confidence: bool,
}

impl Default for TagWriteOptions {
    fn default() -> Self {
        Self {
            key_notation: KeyNotation::default(),
            write_bpm: true,
            label: LabelPlacement::default(),
            label_content: LabelContent::default(),
            label_notation: None,
            pad_camelot: false,
            preset: DjSoftware::default(),
            keep_existing: false,
            skip_low_confidence: false,
        }
    }
}

/// The value a [`SkippedValue`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkippedKind {
    /// The key.
    Key,
    /// The tempo.
    Tempo,
}

impl SkippedKind {
    /// The word for the value, "key" or "tempo".
    pub fn name(self) -> &'static str {
        match self {
            SkippedKind::Key => "key",
            SkippedKind::Tempo => "tempo",
        }
    }
}

/// Why a value was left out of a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The file already has a readable value, shown as it is in the file,
    /// and it was not written by Euphoria's own analysis.
    AlreadyTagged(String),
    /// The detected value is rated this, which is low.
    LowConfidence(Confidence),
}

/// A key or tempo that a write leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedValue {
    /// Which value.
    pub kind: SkippedKind,
    /// Why.
    pub reason: SkipReason,
}

impl SkippedValue {
    /// The line the preview shows, such as "key kept (already tagged 8A)"
    /// or "tempo not written (rated low confidence)".
    pub fn describe(&self) -> String {
        match &self.reason {
            SkipReason::AlreadyTagged(existing) => {
                format!("{} kept (already tagged {existing})", self.kind.name())
            }
            SkipReason::LowConfidence(confidence) => format!(
                "{} not written (rated {confidence} confidence)",
                self.kind.name()
            ),
        }
    }
}

/// One tag field and the value it holds before and after a write. `None`
/// means the field is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    /// The field's name in the file's tag format, such as `TKEY`,
    /// `----:com.apple.iTunes:initialkey` or `INITIALKEY`.
    pub field: String,
    /// The value in the file when the plan was made.
    pub current: Option<String>,
    /// The value the plan writes.
    pub new: Option<String>,
}

/// The changes one write would make to one file. Made by [`plan_write`],
/// shown to the user, then handed to [`apply_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePlan {
    path: PathBuf,
    format: TagFormat,
    changes: Vec<FieldChange>,
    /// For each change, the bytes the field's item has in the file now.
    current_items: Vec<Option<Vec<u8>>>,
    tag_length: u64,
    file_length: u64,
    skipped: Vec<SkippedValue>,
    by_analysis: bool,
}

impl WritePlan {
    /// The key and tempo this plan leaves out, and why.
    pub fn skipped(&self) -> &[SkippedValue] {
        &self.skipped
    }

    /// The file the plan is for.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The kind of tag the file has.
    pub fn format(&self) -> TagFormat {
        self.format
    }

    /// The fields that would change. Fields that already hold the wanted
    /// value are not listed.
    pub fn changes(&self) -> &[FieldChange] {
        &self.changes
    }

    /// True when the file already matches and would be left alone.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// The record that undoes this plan once it is applied. It is the same
    /// record [`apply_plan`] returns, available beforehand so it can be
    /// stored before the file changes.
    pub fn backup(&self) -> TagBackup {
        TagBackup {
            path: self.path.clone(),
            original_tag_length: Some(self.tag_length),
            original_file_length: Some(self.file_length),
            by_analysis: self.by_analysis,
            fields: self
                .changes
                .iter()
                .zip(&self.current_items)
                .map(|(change, item)| BackupField {
                    field: change.field.clone(),
                    original: change.current.clone(),
                    original_item: item.clone(),
                    written: change.new.clone(),
                })
                .collect(),
        }
    }
}

/// One field touched by a write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupField {
    /// The field's name in the file's tag format.
    pub field: String,
    /// The value before the write, `None` when the field did not exist.
    pub original: Option<String>,
    /// The field's whole item before the write, as the bytes the file
    /// held: an ID3v2 frame, an MP4 item or a Vorbis comment. [`undo`] puts
    /// these bytes back, so the restored field is identical to the
    /// original and not merely equal in value. When this is `None` and
    /// `original` is not, undo writes `original` as a new value instead.
    pub original_item: Option<Vec<u8>>,
    /// The value the write left, `None` when it removed the field.
    pub written: Option<String>,
}

/// What a write replaced in one file, kept by the caller so [`undo`] can
/// restore it. All of it is plain text and bytes, so it can be stored in
/// any form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagBackup {
    /// The file that was written.
    pub path: PathBuf,
    /// The length in bytes of the area the tag occupied before the write:
    /// the ID3v2 tag, the MP4 `moov` atom, or all FLAC metadata blocks.
    /// [`undo`] gives the area this length again when padding allows,
    /// which makes the file identical to the original down to its padding.
    /// Without it, undo still restores every field.
    pub original_tag_length: Option<u64>,
    /// The length of the file in bytes before the write, used like
    /// `original_tag_length`.
    pub original_file_length: Option<u64>,
    /// True when the write put values from an analysis in the file, as
    /// `tags write` does, and false for values typed by hand. Logs from
    /// before this was recorded read as false.
    #[serde(default)]
    pub by_analysis: bool,
    /// The touched fields.
    pub fields: Vec<BackupField>,
}

/// Computes the tag changes that record `values` in the file at `path`.
/// The file is only read.
///
/// `values` is a [`TagValues`], or a reference to a
/// [`TrackAnalysis`] or to a detector's
/// [`Analysis`].
pub fn plan_write(
    path: &Path,
    values: impl Into<TagValues>,
    options: &TagWriteOptions,
) -> Result<WritePlan, EuphoriaError> {
    plan_write_with_history(path, values, options, &WrittenValues::default())
}

/// Like [`plan_write`], telling [`TagWriteOptions::keep_existing`] which
/// values in the file Euphoria wrote itself, so that they are updated
/// rather than kept.
pub fn plan_write_with_history(
    path: &Path,
    values: impl Into<TagValues>,
    options: &TagWriteOptions,
    history: &WrittenValues,
) -> Result<WritePlan, EuphoriaError> {
    let values = values.into();
    check_values(path, &values)?;
    let file = TagFile::load(path, Purpose::Rewriting)?;
    plan_from_file(path, &file, values, options, history)
}

/// The tags of one file, read once, so that writes can be planned for it
/// again and again without reading the file again. They describe the file
/// as it was when they were read: read them again after the file changed.
pub struct LoadedTags {
    path: PathBuf,
    file: TagFile,
}

impl LoadedTags {
    /// Reads the tags of the file at `path`.
    ///
    /// # Errors
    ///
    /// Returns the errors of reading the file's tag.
    pub fn load(path: &Path) -> Result<Self, EuphoriaError> {
        Ok(Self {
            path: path.to_path_buf(),
            file: TagFile::load(path, Purpose::Rewriting)?,
        })
    }

    /// The file these tags were read from.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Like [`plan_write_with_history`], from tags that were read earlier.
pub fn plan_write_with_history_from(
    loaded: &LoadedTags,
    values: impl Into<TagValues>,
    options: &TagWriteOptions,
    history: &WrittenValues,
) -> Result<WritePlan, EuphoriaError> {
    let values = values.into();
    check_values(&loaded.path, &values)?;
    plan_from_file(&loaded.path, &loaded.file, values, options, history)
}

fn check_values(path: &Path, values: &TagValues) -> Result<(), EuphoriaError> {
    if let Some(energy) = values.energy.filter(|energy| !(1..=10).contains(energy)) {
        return Err(EuphoriaError::TagWrite {
            path: path.to_path_buf(),
            source: format!("an energy rating of {energy} cannot be written").into(),
        });
    }
    Ok(())
}

fn plan_from_file(
    path: &Path,
    file: &TagFile,
    values: TagValues,
    options: &TagWriteOptions,
    history: &WrittenValues,
) -> Result<WritePlan, EuphoriaError> {
    let refuse = |reason: String| EuphoriaError::TagWrite {
        path: path.to_path_buf(),
        source: reason.into(),
    };
    let format = file.format();
    let preset = options.preset;
    // Each field to write, its value, and whether the value is a tempo.
    let mut wanted: Vec<(&str, String, bool)> = Vec::new();
    let mut skipped = Vec::new();
    let mut label_key = values.key;
    let mut key_left_out = false;

    let key_guard = match values.key {
        Some(key) => guard(
            options,
            values.key_confidence,
            Existing {
                file,
                history,
                path,
                fields: format.key_fields(),
                is_readable: &|text| Key::parse_file_key(text).is_some(),
                is_same: &|text| Key::parse_file_key(text) == Some(key),
            },
        )?,
        None => Guard::Write,
    };
    let write_key = matches!(key_guard, Guard::Write);
    if let Guard::Skip(Some(reason)) = key_guard {
        skipped.push(SkippedValue {
            kind: SkippedKind::Key,
            reason,
        });
        label_key = None;
        key_left_out = true;
    }

    if let (true, Some(key)) = (write_key, values.key) {
        let text = match options.pad_camelot {
            true => options.key_notation.spell_padded(key),
            false => options.key_notation.spell(key),
        };
        for field in preset.key_fields(format) {
            wanted.push((field, text.clone(), false));
        }
        for field in preset.key_fields_if_present(format) {
            if file.get(field)?.is_some() {
                wanted.push((field, text.clone(), false));
            }
        }
    }

    if let (true, Some(tempo)) = (options.write_bpm, values.bpm) {
        if !tempo.is_finite() || tempo <= 0.0 {
            return Err(refuse(format!("a tempo of {tempo} cannot be written")));
        }
        let text = |field: &str| {
            let fractional = preset.writes_fractional_bpm() && field != MP4_TEMPO;
            format_bpm(tempo, fractional)
        };
        let tempo_guard = guard(
            options,
            values.bpm_confidence,
            Existing {
                file,
                history,
                path,
                fields: format.bpm_fields(),
                is_readable: &|existing| parse_tempo(existing).is_some(),
                is_same: &|existing| {
                    same_bpm(existing, &format_bpm(tempo, preset.writes_fractional_bpm()))
                },
            },
        )?;
        match tempo_guard {
            Guard::Write => {
                for field in preset.bpm_fields(format) {
                    wanted.push((field, text(field), true));
                }
                for field in preset.bpm_fields_if_present(format) {
                    if file.get(field)?.is_some() {
                        wanted.push((field, text(field), true));
                    }
                }
            }
            Guard::Skip(reason) => skipped.extend(reason.map(|reason| SkippedValue {
                kind: SkippedKind::Tempo,
                reason,
            })),
        }
    }

    let mut changes = Vec::new();
    for (field, new, is_bpm) in wanted {
        let current = file.get(field)?;
        let matches = current
            .as_deref()
            .is_some_and(|current| current == new || (is_bpm && same_bpm(current, &new)));
        if !matches {
            changes.push(FieldChange {
                field: field.to_string(),
                current,
                new: Some(new),
            });
        }
    }

    let replaces_label = options.label == LabelPlacement::CommentReplace;
    let label_values = TagValues {
        key: label_key,
        ..values
    };
    let label = label::label_text(label_values, options);
    // The field the label is written into, the RIFF INFO field it is also
    // written into in a WAV file that has an INFO list, and whether the
    // label goes after the text already there.
    let (label_field, info_field, at_end) = match options.label {
        LabelPlacement::TitleStart => (format.title_fields()[0], riff_info::TITLE, false),
        LabelPlacement::TitleEnd => (format.title_fields()[0], riff_info::TITLE, true),
        LabelPlacement::ArtistStart => (format.artist_fields()[0], riff_info::ARTIST, false),
        LabelPlacement::CommentStart => (format.comment_fields()[0], riff_info::COMMENT, false),
        LabelPlacement::CommentEnd => (format.comment_fields()[0], riff_info::COMMENT, true),
        LabelPlacement::CommentReplace => (format.comment_fields()[0], riff_info::COMMENT, false),
        LabelPlacement::Grouping => (format.grouping_fields()[0], "", false),
        LabelPlacement::None => ("", "", false),
    };
    // Every field a write of any placement touches, the fields of the
    // other placements included: a label left in one of them by an
    // earlier write is taken out of it, so a field never holds two.
    let all_label_fields: [&str; 4] = [
        format.title_fields()[0],
        format.artist_fields()[0],
        format.comment_fields()[0],
        format.grouping_fields()[0],
    ];
    // In a WAV file the label also goes into the matching RIFF INFO value,
    // which is where rekordbox reads a WAV file's comment, title and
    // artist.
    let in_info_list = !info_field.is_empty() && file.has_info_list();
    // The field the label is written into, and every field an earlier
    // write of another placement could have left a label in, the RIFF INFO
    // values of a WAV file included. Only the target is written a new
    // label; the others only give up an earlier one, so no field holds
    // two labels. With no placement, no field is touched.
    let mut fields: Vec<&str> = Vec::new();
    if options.label != LabelPlacement::None {
        fields.push(label_field);
        for field in all_label_fields {
            if !fields.contains(&field) {
                fields.push(field);
            }
        }
        if file.has_info_list() {
            fields.extend([riff_info::TITLE, riff_info::ARTIST, riff_info::COMMENT]);
        }
    }
    for field in fields {
        let current = file.get(field)?;
        // The label written here goes into the target field, and in a
        // WAV file into its RIFF INFO value as well. Every other field
        // only gives up the label an earlier write left there.
        let is_target = field == label_field || (in_info_list && field == info_field);
        let (has_label, own_text) = match &current {
            Some(text) => {
                let (leading, own, trailing) = label::split_labels(text);
                (leading.is_some() || trailing.is_some(), own.to_string())
            }
            None => (false, String::new()),
        };
        let Some(label) = &label else {
            continue;
        };
        // A label already there is about a key that was left alone, so
        // it is not rewritten with the key missing.
        let new = if is_target {
            if key_left_out && has_label && !replaces_label {
                continue;
            }
            label::with_label(label, current.as_deref(), at_end, replaces_label)
        } else if has_label {
            // Another field gives up the label an earlier write left
            // there; the text the user wrote stays.
            own_text
        } else {
            continue;
        };
        if current.as_deref() != Some(new.as_str()) {
            changes.push(FieldChange {
                field: field.to_string(),
                current,
                new: (!new.is_empty()).then_some(new),
            });
        }
    }

    let current_items = changes
        .iter()
        .map(|change| file.raw(&change.field))
        .collect::<Result<_, _>>()?;
    let planned: Vec<(&str, Option<&str>)> = changes
        .iter()
        .map(|change| (change.field.as_str(), change.new.as_deref()))
        .collect();
    file.check_can_write(&planned)?;
    Ok(WritePlan {
        path: path.to_path_buf(),
        format,
        changes,
        current_items,
        tag_length: file.tag_length(),
        file_length: file.file_length(),
        skipped,
        by_analysis: true,
    })
}

enum Guard {
    Write,
    /// Leave the value out; the reason is `None` when the file already
    /// holds the wanted value and there is nothing to report.
    Skip(Option<SkipReason>),
}

struct Existing<'a> {
    file: &'a TagFile,
    history: &'a WrittenValues,
    path: &'a Path,
    fields: &'static [&'static str],
    is_readable: &'a dyn Fn(&str) -> bool,
    is_same: &'a dyn Fn(&str) -> bool,
}

fn guard(
    options: &TagWriteOptions,
    confidence: Option<Confidence>,
    existing: Existing<'_>,
) -> Result<Guard, EuphoriaError> {
    if options.keep_existing {
        let mut readable = Vec::new();
        for field in existing.fields {
            if let Some(text) = existing.file.get(field)?
                && (existing.is_readable)(&text)
            {
                readable.push((*field, text));
            }
        }
        let wrote_all_itself = readable
            .iter()
            .all(|(field, text)| existing.history.written(existing.path, field) == Some(text));
        if !readable.is_empty() && !wrote_all_itself {
            let reason = (!readable.iter().all(|(_, text)| (existing.is_same)(text)))
                .then(|| SkipReason::AlreadyTagged(readable[0].1.clone()));
            return Ok(Guard::Skip(reason));
        }
    }
    Ok(
        if options.skip_low_confidence && confidence == Some(Confidence::Low) {
            Guard::Skip(Some(SkipReason::LowConfidence(Confidence::Low)))
        } else {
            Guard::Write
        },
    )
}

/// Writes the changes of `plan` and returns the record that undoes them.
/// Nothing else in the file changes: every other tag item, the artwork and
/// the audio keep the bytes they had. An empty plan leaves the file
/// untouched.
///
/// Fails with [`EuphoriaError::TagConflict`], writing nothing, when a field
/// no longer holds what the plan was made from.
pub fn apply_plan(plan: &WritePlan) -> Result<TagBackup, EuphoriaError> {
    apply_plan_observing(plan, || {})
}

pub(super) fn apply_plan_observing(
    plan: &WritePlan,
    after: impl FnMut(),
) -> Result<TagBackup, EuphoriaError> {
    let backup = plan.backup();
    if plan.is_empty() {
        return Ok(backup);
    }
    let mut file = TagFile::load(&plan.path, Purpose::Rewriting)?;
    for (change, planned_item) in plan.changes.iter().zip(&plan.current_items) {
        let is_as_planned =
            file.get(&change.field)? == change.current && file.raw(&change.field)? == *planned_item;
        if !is_as_planned {
            return Err(conflict(&plan.path, &change.field));
        }
    }
    for change in &plan.changes {
        match &change.new {
            Some(new) => file.set(&change.field, new)?,
            None => file.remove(&change.field)?,
        }
    }
    file.save_with_observer(after)?;
    Ok(backup)
}

/// Restores what a write replaced: each field gets back the exact bytes it
/// had, and the fields the write created are removed.
///
/// Fails with [`EuphoriaError::TagConflict`], writing nothing, when a field
/// no longer holds the value the write left, so that a later edit is not
/// overwritten.
pub fn undo(backup: &TagBackup) -> Result<(), EuphoriaError> {
    undo_observing(backup, || {})
}

pub(super) fn undo_observing(backup: &TagBackup, after: impl FnMut()) -> Result<(), EuphoriaError> {
    if backup.fields.is_empty() {
        return Ok(());
    }
    let mut file = TagFile::load(&backup.path, Purpose::Rewriting)?;
    for field in &backup.fields {
        if file.get(&field.field)? != field.written {
            return Err(conflict(&backup.path, &field.field));
        }
    }
    file.prefer_lengths(backup.original_tag_length, backup.original_file_length);
    for field in &backup.fields {
        match (&field.original_item, &field.original) {
            (Some(item), _) => file.restore(&field.field, Some(item))?,
            (None, Some(original)) => file.set(&field.field, original)?,
            (None, None) => file.restore(&field.field, None)?,
        }
    }
    file.save_with_observer(after)
}

fn conflict(path: &Path, field: &str) -> EuphoriaError {
    EuphoriaError::TagConflict {
        path: path.to_path_buf(),
        field: field.to_string(),
    }
}

fn format_bpm(tempo: f32, fractional: bool) -> String {
    if !fractional {
        return format!("{tempo:.0}");
    }
    let text = format!("{tempo:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A tempo typed or read as text: a positive number below 1000 with a
/// point or a comma as the decimal mark, so "127.5" and "127,5" are the
/// same tempo. A text with both marks, such as "1,234.5", is not read.
pub fn parse_tempo(text: &str) -> Option<f32> {
    let text = text.trim();
    let commas = text.matches(',').count();
    let normalized = match (commas, text.contains('.')) {
        (0, _) => text.to_string(),
        (1, false) => text.replace(',', "."),
        _ => return None,
    };
    normalized
        .parse::<f32>()
        .ok()
        .filter(|tempo| tempo.is_finite() && *tempo > 0.0 && *tempo < 1000.0)
}

/// True when both texts are the same number, so "128.00" already matches
/// "128" and "127,5" matches "127.5", and neither is rewritten.
fn same_bpm(current: &str, new: &str) -> bool {
    match (parse_tempo(current), parse_tempo(new)) {
        (Some(current), Some(new)) => {
            (f64::from(current) - f64::from(new)).abs() < BPM_MATCH_TOLERANCE
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Mode;

    #[test]
    fn tempo_is_whole_unless_fractions_are_wanted() {
        assert_eq!(format_bpm(127.5, false), "128");
        assert_eq!(format_bpm(127.5, true), "127.5");
        assert_eq!(format_bpm(128.0, true), "128");
        assert_eq!(format_bpm(100.0, true), "100");
        assert_eq!(format_bpm(174.004, true), "174");
    }

    #[test]
    fn tempo_texts_match_by_value() {
        assert!(same_bpm("128.00", "128"));
        assert!(same_bpm(" 128 ", "128"));
        assert!(!same_bpm("127.5", "128"));
        assert!(!same_bpm("fast", "128"));
    }

    #[test]
    fn a_decimal_comma_is_a_tempo_and_matches_the_point() {
        assert_eq!(parse_tempo("127,5"), Some(127.5));
        assert_eq!(parse_tempo(" 127.5 "), Some(127.5));
        assert_eq!(parse_tempo("128"), Some(128.0));
        assert_eq!(parse_tempo("1,234.5"), None);
        assert_eq!(parse_tempo("1,2,3"), None);
        assert_eq!(parse_tempo("0"), None);
        assert_eq!(parse_tempo("1000"), None);
        assert_eq!(parse_tempo("fast"), None);
        assert!(same_bpm("127,5", "127.5"));
        assert!(same_bpm("128,00", "128"));
        assert!(!same_bpm("127,5", "128"));
    }

    /// A copy of one of the fixtures, so that a write can be planned for
    /// it without touching the fixture itself.
    fn scratch_copy(fixture: &str, name: &str) -> PathBuf {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(fixture);
        let path = std::env::temp_dir().join(format!(
            "euphoria-mod-plans-{}-{name}-{fixture}",
            std::process::id()
        ));
        std::fs::copy(source, &path).expect("the fixture is copied");
        path
    }

    fn a_minor_with_energy(energy: u8) -> TagValues {
        TagValues {
            key: Some(Key::new(9, Mode::Minor)),
            bpm: None,
            energy: Some(energy),
            ..TagValues::default()
        }
    }

    /// The placement options of a write that writes nothing else.
    fn label_options(placement: LabelPlacement) -> TagWriteOptions {
        TagWriteOptions {
            write_bpm: false,
            label: placement,
            ..TagWriteOptions::default()
        }
    }

    /// The new value of the change to `field`, if the plan has one.
    fn written<'a>(plan: &'a WritePlan, field: &str) -> Option<Option<&'a str>> {
        plan.changes()
            .iter()
            .find(|change| change.field == field)
            .map(|change| change.new.as_deref())
    }

    #[test]
    fn each_placement_writes_the_label_into_its_own_field() {
        let cases: [(LabelPlacement, &str, Option<&str>); 8] = [
            (LabelPlacement::TitleStart, "TIT2", Some("8A - Energy 7")),
            (LabelPlacement::TitleEnd, "TIT2", Some("8A - Energy 7")),
            (LabelPlacement::ArtistStart, "TPE1", Some("8A - Energy 7")),
            (LabelPlacement::CommentStart, "COMM", Some("8A - Energy 7")),
            (LabelPlacement::CommentEnd, "COMM", Some("8A - Energy 7")),
            (
                LabelPlacement::CommentReplace,
                "COMM",
                Some("8A - Energy 7"),
            ),
            (LabelPlacement::Grouping, "TIT1", Some("8A - Energy 7")),
            (LabelPlacement::None, "TIT2", None),
        ];
        for (placement, field, expected) in cases {
            let path = scratch_copy("sine-440hz-mono.mp3", "placement");
            let plan = plan_write(&path, a_minor_with_energy(7), &label_options(placement))
                .expect("the write is planned");
            assert_eq!(written(&plan, field), expected.map(Some), "{placement:?}");
        }
    }

    #[test]
    fn a_label_written_into_one_field_is_taken_out_when_it_moves() {
        let path = scratch_copy("sine-440hz-mono.mp3", "moved");
        let values = a_minor_with_energy(7);
        apply_plan(&plan_write(&path, values, &label_options(LabelPlacement::TitleStart)).unwrap())
            .expect("the write is applied");
        let plan = plan_write(&path, values, &label_options(LabelPlacement::CommentStart)).unwrap();
        assert_eq!(written(&plan, "TIT2"), Some(None));
        assert_eq!(written(&plan, "COMM"), Some(Some("8A - Energy 7")));
    }

    #[test]
    fn the_pad_camelot_option_pads_the_key_field_and_the_label() {
        let path = scratch_copy("sine-440hz-mono.mp3", "padded");
        let values = TagValues {
            key: Some(Key::new(10, Mode::Minor)),
            ..a_minor_with_energy(7)
        };
        let options = TagWriteOptions {
            pad_camelot: true,
            label: LabelPlacement::TitleStart,
            write_bpm: false,
            ..TagWriteOptions::default()
        };
        let plan = plan_write(&path, values, &options).expect("the write is planned");
        assert_eq!(written(&plan, "TKEY"), Some(Some("03A")));
        assert_eq!(written(&plan, "TIT2"), Some(Some("03A - Energy 7")));
    }
}
