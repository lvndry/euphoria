// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tracks the user has added and the order and subset shown in the table.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use euphoria_core::quality::{QualityReport, QualityVerdict};
use euphoria_core::{
    BeatGrid, Correction, Cue, Key, KeyDifference, LibraryDistribution, SavedLoop, SetStage,
    StageFeatures, TagKey, TagKeyAgreement, TempoRange, TrackAnalysis, TrackCues, TrackName,
    stage_of,
};

use crate::camelot::CamelotPosition;
use crate::folder_tree::FolderColumn;
use crate::format;
use crate::track_filters::TrackFilters;

/// The dash shown where analysis found no value.
pub(crate) const NOT_FOUND: &str = "\u{2013}";

/// Where a track is in its analysis.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TrackStatus {
    /// Waiting for a free worker.
    Queued,
    /// A worker is analyzing the file now.
    Analyzing,
    /// The core returned a result.
    Analyzed(Box<TrackAnalysis>),
    /// The core could not analyze the file; the text says why.
    Failed(String),
    /// The file is no longer where it was: moved, deleted, or on a drive
    /// that is not connected.
    Missing,
}

/// What a track says when its queued analysis was cancelled.
pub(crate) const STOPPED_REASON: &str = "analysis was stopped before it reached this file";

/// Why a file has no analysis.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TrackFailure {
    /// The file is no longer there.
    Missing,
    /// The file is there but could not be analyzed; the text says why.
    Failed(String),
}

impl From<String> for TrackFailure {
    fn from(reason: String) -> Self {
        TrackFailure::Failed(reason)
    }
}

impl From<&str> for TrackFailure {
    fn from(reason: &str) -> Self {
        TrackFailure::Failed(reason.to_string())
    }
}

pub(crate) use euphoria_core::ReviewReason;

/// One audio file in the library, with the text the table shows for it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Track {
    /// The audio file.
    pub(crate) path: PathBuf,
    /// The file name, shown as the title when the tags have none.
    pub(crate) file_name: String,
    /// The title in the file's tags, once read.
    pub(crate) tag_title: Option<String>,
    /// The artist in the file's tags, once read.
    pub(crate) artist: Option<String>,
    /// The album in the file's tags, once read.
    pub(crate) album: Option<String>,
    /// The key field of the file's tags, once read, when it has one.
    pub(crate) tag_key: Option<TagKey>,
    /// The genre in the file's tags, once read.
    pub(crate) genre: Option<String>,
    /// The year in the file's tags, once read.
    pub(crate) year: Option<u16>,
    /// The label in the file's tags, once read.
    pub(crate) label: Option<String>,
    /// The comment in the file's tags, once read.
    pub(crate) comment: Option<String>,
    /// When the track arrived: the file's creation time, read when the
    /// file was scanned and falling back to its modification time.
    pub(crate) added: Option<SystemTime>,
    /// The file extension in upper case, for example "FLAC".
    pub(crate) format: String,
    /// The name of the folder holding the file.
    pub(crate) folder: String,
    /// Where the track is in its analysis.
    pub(crate) status: TrackStatus,
    /// The key and tempo the user set, which win over the detected ones.
    pub(crate) correction: Correction,
    /// The cues the user set, which replace those analysis placed, even
    /// when empty. `None` keeps the automatic cues.
    pub(crate) edited_cues: Option<Vec<Cue>>,
    /// The loops the user saved, in order of their start.
    pub(crate) saved_loops: Vec<SavedLoop>,

    /// The beat grid as analysis fitted it, the source every tempo range is
    /// applied to. Projecting from the stored grid each time, instead of the
    /// grid another range already reported, keeps changing the range back
    /// and forth from moving the first downbeat.
    canonical_beat_grid: Option<BeatGrid>,
    /// The range the library shows tempos in, which decides whether a
    /// doubtful tempo has a half or double worth checking.
    tempo_range: TempoRange,
    file_name_lowercase: String,
    title_lowercase: String,
    artist_lowercase: Option<String>,
    folder_lowercase: String,
    genre_lowercase: Option<String>,
    album_lowercase: Option<String>,
    label_lowercase: Option<String>,
    comment_lowercase: Option<String>,
}

impl Track {
    fn new(path: PathBuf, tempo_range: TempoRange) -> Self {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let format = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let folder = path
            .parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            folder_lowercase: folder.to_lowercase(),
            genre_lowercase: None,
            album_lowercase: None,
            label_lowercase: None,
            comment_lowercase: None,
            file_name_lowercase: file_name.to_lowercase(),
            title_lowercase: file_name.to_lowercase(),
            artist_lowercase: None,
            genre: None,
            year: None,
            label: None,
            comment: None,
            added: None,
            path,
            tag_title: None,
            artist: None,
            album: None,
            tag_key: None,
            file_name,
            format,
            folder,
            status: TrackStatus::Queued,
            correction: Correction::default(),
            edited_cues: None,
            saved_loops: Vec::new(),
            canonical_beat_grid: None,
            tempo_range,
        }
    }

    /// The title to show: the one in the tags, or the file name.
    pub(crate) fn title(&self) -> &str {
        self.tag_title.as_deref().unwrap_or(&self.file_name)
    }

    /// The artists in the tags as they are shown, "A, B" for a tag that
    /// lists A and B, or `None` when the tags have none.
    pub(crate) fn shown_artist(&self) -> Option<Cow<'_, str>> {
        self.artist.as_deref().map(euphoria_core::shown_artist)
    }

    /// The artists as shown, or the folder when the tags name none.
    pub(crate) fn artist_or_folder(&self) -> String {
        self.shown_artist()
            .map_or_else(|| self.folder.clone(), Cow::into_owned)
    }

    /// Takes the title, artist, album, genre, key, year, label and comment
    /// from the file's tags.
    fn set_names(&mut self, name: TrackName) {
        self.title_lowercase = name
            .title
            .as_deref()
            .unwrap_or(&self.file_name)
            .to_lowercase();
        self.artist_lowercase = name
            .artist
            .as_deref()
            .map(|artist| euphoria_core::shown_artist(artist).to_lowercase());
        self.genre_lowercase = name.genre.as_deref().map(str::to_lowercase);
        self.album_lowercase = name.album.as_deref().map(str::to_lowercase);
        self.label_lowercase = name.label.as_deref().map(str::to_lowercase);
        self.comment_lowercase = name.comment.as_deref().map(str::to_lowercase);
        self.tag_title = name.title;
        self.artist = name.artist;
        self.album = name.album;
        self.tag_key = name.key;
        self.genre = name.genre;
        self.year = name.year;
        self.label = name.label;
        self.comment = name.comment;
    }

    /// The lowercase title, artist, file name, folder name, genre, album
    /// and label, which the command palette matches against. The fields the
    /// tags have none of are empty.
    pub(crate) fn search_fields(&self) -> [&str; 7] {
        [
            &self.title_lowercase,
            self.artist_lowercase.as_deref().unwrap_or_default(),
            &self.file_name_lowercase,
            &self.folder_lowercase,
            self.genre_lowercase.as_deref().unwrap_or_default(),
            self.album_lowercase.as_deref().unwrap_or_default(),
            self.label_lowercase.as_deref().unwrap_or_default(),
        ]
    }

    /// The genre in the file's tags, once read.
    pub(crate) fn genre(&self) -> Option<&str> {
        self.genre.as_deref()
    }

    /// True while the track has no result yet: queued or being analyzed.
    pub(crate) fn is_unfinished(&self) -> bool {
        matches!(self.status, TrackStatus::Queued | TrackStatus::Analyzing)
    }

    /// The analysis, when the track has one.
    pub(crate) fn analysis(&self) -> Option<&TrackAnalysis> {
        match &self.status {
            TrackStatus::Analyzed(analysis) => Some(&**analysis),
            TrackStatus::Queued
            | TrackStatus::Analyzing
            | TrackStatus::Failed(_)
            | TrackStatus::Missing => None,
        }
    }

    /// True when the file is no longer where it was.
    pub(crate) fn is_missing(&self) -> bool {
        self.status == TrackStatus::Missing
    }

    /// The key of the track: the one the user set, or the detected one.
    pub(crate) fn key(&self) -> Option<Key> {
        self.correction.key.or_else(|| self.detected_key())
    }

    /// The tempo of the track: the one the user set, with a tempo or a
    /// grid, or the detected one in the tempo range on show.
    pub(crate) fn bpm(&self) -> Option<f32> {
        self.correction
            .grid
            .map(|grid| grid.bpm as f32)
            .or(self.correction.bpm)
            .or_else(|| self.detected_bpm())
    }

    /// How the key field of the tags compares with the key of the track,
    /// the user's or the detected one, once both are known.
    pub(crate) fn tag_key_agreement(&self) -> Option<TagKeyAgreement> {
        Some(self.tag_key.as_ref()?.compare(self.key()?))
    }

    /// How the tags differ from the detected key, when they name another
    /// key and the user has not set one: a reason to review the track.
    pub(crate) fn key_conflict(&self) -> Option<KeyDifference> {
        if self.correction.key.is_some() || self.correction.key_confirmed {
            return None;
        }
        match self.tag_key_agreement()? {
            TagKeyAgreement::Differs(difference) => Some(difference),
            TagKeyAgreement::Same | TagKeyAgreement::Unreadable => None,
        }
    }

    /// The key analysis found, whatever the user set.
    pub(crate) fn detected_key(&self) -> Option<Key> {
        self.analysis().and_then(|analysis| analysis.key)
    }

    /// The tempo analysis found, whatever the user set.
    pub(crate) fn detected_bpm(&self) -> Option<f32> {
        self.analysis().and_then(|analysis| analysis.bpm)
    }

    /// Where the beats and bars fall: the grid the user set, or the
    /// detected one while the tempo is the detected one, since that grid
    /// was fitted to it and a tempo the user set has none.
    pub(crate) fn beat_grid(&self) -> Option<BeatGrid> {
        if let Some(grid) = self.correction.corrected_grid() {
            return self.analysis().map(|_| grid);
        }
        self.analysis()
            .and_then(|analysis| analysis.beat_grid)
            .filter(|_| self.correction.bpm.is_none())
    }

    /// True when the cues analysis placed still fit the track's grid: a
    /// tempo the user set drops them, and a grid the user set moves them.
    fn keeps_automatic_cues(&self) -> bool {
        self.correction.bpm.is_none() || self.correction.grid.is_some()
    }

    /// The cues of the track: the user's set when there is one, and
    /// otherwise those analysis placed on the grid, moved with the grid
    /// the user set.
    /// A user's cue past the end of the analyzed track is left out, the
    /// same rule as [`TrackCues::of`]; until the track has an analysis
    /// every cue of the set is shown, to be dropped once the length is
    /// known.
    pub(crate) fn cues(&self) -> TrackCues {
        let duration = self
            .analysis()
            .map(|analysis| f64::from(analysis.duration_seconds));
        match (&self.edited_cues, self.analysis()) {
            (Some(edited), _) => TrackCues::within(edited.clone(), duration.unwrap_or(f64::NAN)),
            (None, Some(analysis)) if self.keeps_automatic_cues() => {
                TrackCues::automatic(&self.correction.moved_cues(analysis))
            }
            (None, _) => TrackCues::automatic(&[]),
        }
    }

    /// How many cues the track has, once it is analyzed: the same ones
    /// [`Track::cues`] gives.
    pub(crate) fn cue_count(&self) -> Option<usize> {
        let analysis = self.analysis()?;
        Some(match &self.edited_cues {
            Some(edited) => {
                let duration = f64::from(analysis.duration_seconds);
                edited
                    .iter()
                    .filter(|cue| duration <= 0.0 || cue.seconds <= duration)
                    .count()
            }
            None if self.keeps_automatic_cues() => self
                .correction
                .moved_cues(analysis)
                .len()
                .min(euphoria_core::HotCue::ALL.len()),
            None => 0,
        })
    }

    /// The length in seconds, once the track is analyzed.
    pub(crate) fn duration_seconds(&self) -> Option<f32> {
        self.analysis().map(|analysis| analysis.duration_seconds)
    }

    /// The average bit rate the quality analysis measured, in kbit/s, once
    /// the track is analyzed.
    pub(crate) fn bitrate_kbps(&self) -> Option<u32> {
        self.quality().and_then(|report| report.bitrate_kbps)
    }

    /// True when the track arrived within [`RECENTLY_ADDED_DAYS`].
    pub(crate) fn added_recently(&self) -> bool {
        cutoff_of_recently_added()
            .is_some_and(|cutoff| self.added.is_some_and(|added| added >= cutoff))
    }

    /// The energy rating from 1 to 10: the one the user set, or the
    /// detected one.
    pub(crate) fn energy(&self) -> Option<u8> {
        self.correction.energy.or_else(|| self.detected_energy())
    }

    /// The energy rating analysis found, whatever the user set.
    pub(crate) fn detected_energy(&self) -> Option<u8> {
        self.analysis().and_then(|analysis| analysis.energy)
    }

    /// What the set stage is read from: the tempo the user set or the
    /// detected one in the default range, and the loudness of the analysis.
    /// Nothing for a track without an analysis.
    pub(crate) fn stage_features(&self) -> StageFeatures {
        let Some(analysis) = self.analysis() else {
            return StageFeatures::default();
        };
        let mut features = analysis.stage_features();
        if let Some(bpm) = self.correction.bpm {
            features.tempo = Some(bpm);
        }
        features
    }

    /// How the file is encoded and how good it sounds, once it is analyzed.
    pub(crate) fn quality(&self) -> Option<&QualityReport> {
        self.analysis()
            .and_then(|analysis| analysis.quality.as_ref())
    }

    /// Whether the quality verdict is one a DJ may want to act on: a low bit
    /// rate, or a file that was likely made from a lower quality one.
    pub(crate) fn has_quality_to_check(&self) -> bool {
        self.quality().is_some_and(|quality| {
            matches!(
                quality.verdict,
                QualityVerdict::WeakOnABigSystem | QualityVerdict::LikelyReencoded
            )
        })
    }

    /// What a cell shows for a value analysis may not find: the value, a
    /// dash when the track was analyzed and has none, and nothing while the
    /// track is waiting, being analyzed or failed.
    pub(crate) fn value_or_dash(&self, value: Option<String>) -> Option<String> {
        value.or_else(|| self.analysis().map(|_| NOT_FOUND.to_string()))
    }

    /// Why the track is worth checking: its analysis failed, the core rates
    /// its key low, or its tempo low with a half or double a DJ could count
    /// in the library's tempo range, or its tags name another key. A value
    /// the user set or confirmed is no longer in doubt.
    pub(crate) fn review_reasons(&self) -> Vec<ReviewReason> {
        match &self.status {
            TrackStatus::Failed(message) => euphoria_core::failed_reason(message.clone()),
            TrackStatus::Analyzed(analysis) => euphoria_core::review_reasons(
                analysis,
                &self.correction,
                self.tag_key.as_ref(),
                self.tempo_range,
            ),
            TrackStatus::Queued | TrackStatus::Analyzing | TrackStatus::Missing => Vec::new(),
        }
    }

    /// Whether the track is worth checking: it has a reason to review.
    pub(crate) fn needs_review(&self) -> bool {
        !self.review_reasons().is_empty()
    }

    /// Why analysis failed, when it did.
    #[cfg(test)]
    pub(crate) fn failure(&self) -> Option<&str> {
        match &self.status {
            TrackStatus::Failed(reason) => Some(reason),
            TrackStatus::Queued
            | TrackStatus::Analyzing
            | TrackStatus::Analyzed(_)
            | TrackStatus::Missing => None,
        }
    }

    /// True when every word of `query_lowercase` matches the track: as part
    /// of the file name, the title, the artist, the genre, the album or the
    /// label, as the whole Camelot code, or as the start of the tempo.
    fn matches(&self, query_lowercase: &str) -> bool {
        query_lowercase.split_whitespace().all(|word| {
            self.file_name_lowercase.contains(word)
                || self.title_lowercase.contains(word)
                || self
                    .artist_lowercase
                    .as_deref()
                    .is_some_and(|artist| artist.contains(word))
                || self
                    .genre_lowercase
                    .as_deref()
                    .is_some_and(|genre| genre.contains(word))
                || self
                    .album_lowercase
                    .as_deref()
                    .is_some_and(|album| album.contains(word))
                || self
                    .label_lowercase
                    .as_deref()
                    .is_some_and(|label| label.contains(word))
                || self.key().is_some_and(|key| {
                    [key.camelot(), key.open_key(), key.short_name()]
                        .iter()
                        .any(|code| code.eq_ignore_ascii_case(word))
                })
                || self
                    .bpm()
                    .is_some_and(|bpm| format::bpm(bpm).starts_with(word))
        })
    }
}

/// The column the table is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortColumn {
    /// Title, or file name where the tags have none, ignoring letter case.
    Title,
    /// Artist, ignoring letter case.
    Artist,
    /// Position around the Camelot wheel: number, then minor before major.
    Key,
    /// Tempo.
    Bpm,
    /// Length.
    Duration,
    /// Energy rating.
    Energy,
    /// Number of cues, edited ones when the user set them.
    Cues,
    /// Quality verdict, from likely re-encoded up to lossless.
    Quality,
    /// File format.
    Format,
    /// Path of the containing folder, as the Folder column shows it.
    Folder,
    /// Genre, ignoring letter case.
    Genre,
    /// Album, ignoring letter case.
    Album,
    /// Label, ignoring letter case.
    Label,
    /// Year, as a number.
    Year,
    /// Comment, ignoring letter case.
    Comment,
    /// Bit rate the quality analysis measured, as a number.
    Bitrate,
    /// When the track arrived.
    Added,
}

/// A column and a direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SortOrder {
    /// The column to sort by.
    pub(crate) column: SortColumn,
    /// True for largest first.
    pub(crate) descending: bool,
}

impl SortOrder {
    /// The order after the header of `column` is clicked: ascending on a new
    /// column, reversed on the current one. The first click on Added is the
    /// exception: newest first.
    pub(crate) fn after_click(current: Option<SortOrder>, column: SortColumn) -> SortOrder {
        match current {
            Some(order) if order.column == column => SortOrder {
                column,
                descending: !order.descending,
            },
            _ => SortOrder {
                column,
                descending: column == SortColumn::Added,
            },
        }
    }
}

/// Which tracks the table shows, within the folder on show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LibraryFilter {
    /// Every track.
    #[default]
    AllTracks,
    /// Tracks whose key is rated low, whose tempo may be counted in the
    /// wrong octave, whose tags name another key, and tracks whose analysis
    /// failed.
    NeedsReview,
    /// Tracks whose file is no longer where it was.
    Missing,
    /// Tracks added within the last [`RECENTLY_ADDED_DAYS`] days.
    RecentlyAdded,
}

/// How many days back the Recently added view reaches.
pub(crate) const RECENTLY_ADDED_DAYS: u64 = 30;

/// The time [`RECENTLY_ADDED_DAYS`] days before now, or `None` when the
/// clock is before then.
fn cutoff_of_recently_added() -> Option<SystemTime> {
    let age = Duration::from_secs(RECENTLY_ADDED_DAYS * 24 * 60 * 60);
    SystemTime::now().checked_sub(age)
}

/// How many tracks are in each state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LibraryCounts {
    /// Every track.
    pub(crate) total: usize,
    /// Tracks that need review: a key rated low, a tempo that may be counted
    /// in the wrong octave, a key that differs from the tags, or a failure.
    pub(crate) needs_review: usize,
    /// Tracks whose file is no longer where it was.
    pub(crate) missing: usize,
    /// Tracks added within the last [`RECENTLY_ADDED_DAYS`] days.
    pub(crate) recently_added: usize,
}

/// Every track the user has added, in the order they were added.
#[derive(Debug, Default)]
pub(crate) struct Library {
    tracks: Vec<Track>,
    index_by_path: HashMap<PathBuf, usize>,
    folders: Vec<PathBuf>,
    review_count: usize,
    /// The range tempos are shown in.
    tempo_range: TempoRange,
    revision: u64,
    structure_revision: u64,
    stage_cache: RefCell<StageCache>,
}

/// The set stage of each track, worked out for one state of the library.
#[derive(Debug, Default)]
struct StageCache {
    revision: Option<u64>,
    stages: Vec<Option<SetStage>>,
}

impl Library {
    /// The set stage of the track at `index` among all the tracks of the
    /// library, or `None` when it has no tempo or the library is too small.
    /// The stages are worked out again after the library changes, when one is
    /// asked for.
    pub(crate) fn stage_at(&self, index: usize) -> Option<SetStage> {
        let mut cache = self.stage_cache.borrow_mut();
        if cache.revision != Some(self.revision) || cache.stages.len() != self.tracks.len() {
            let features: Vec<StageFeatures> =
                self.tracks.iter().map(Track::stage_features).collect();
            let distribution = LibraryDistribution::from_features(features.iter().copied());
            cache.stages = features
                .iter()
                .map(|track| stage_of(track, &distribution))
                .collect();
            cache.revision = Some(self.revision);
        }
        cache.stages.get(index).copied().flatten()
    }

    /// The tracks, in the order they were added. A track keeps its index
    /// until a track before it is removed, which bumps
    /// [`Library::structure_revision`].
    pub(crate) fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// The track at `index`.
    pub(crate) fn track(&self, index: usize) -> Option<&Track> {
        self.tracks.get(index)
    }

    /// The track of the file at `path`.
    pub(crate) fn track_by_path(&self, path: &Path) -> Option<&Track> {
        self.index_by_path
            .get(path)
            .and_then(|index| self.tracks.get(*index))
    }

    /// The index of the track for the file at `path`.
    pub(crate) fn index_of(&self, path: &Path) -> Option<usize> {
        self.index_by_path.get(path).copied()
    }

    /// The folders the user added, in the order they were added.
    pub(crate) fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Remembers a folder the user added. Returns false when it was already
    /// there.
    pub(crate) fn add_folder(&mut self, folder: PathBuf) -> bool {
        if self.folders.contains(&folder) {
            return false;
        }
        self.folders.push(folder);
        self.revision += 1;
        self.structure_revision += 1;
        true
    }

    /// Adds files as queued tracks and returns the ones that were not in
    /// the library yet, which are the ones to analyze.
    pub(crate) fn add_files(&mut self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut added = Vec::new();
        for file in files {
            if self.index_by_path.contains_key(&file) {
                continue;
            }
            self.index_by_path.insert(file.clone(), self.tracks.len());
            self.tracks.push(Track::new(file.clone(), self.tempo_range));
            added.push(file);
        }
        if !added.is_empty() {
            self.revision += 1;
            self.structure_revision += 1;
        }
        added
    }

    /// Adds tracks for files that are no longer there, such as those of a
    /// playlist whose file was deleted, so they can be located or removed.
    /// Returns how many were not in the library yet.
    pub(crate) fn add_missing(&mut self, files: impl IntoIterator<Item = PathBuf>) -> usize {
        let added = self.add_files(files.into_iter().collect());
        for file in &added {
            if let Some(index) = self.index_by_path.get(file) {
                self.tracks[*index].status = TrackStatus::Missing;
            }
        }
        added.len()
    }

    /// Queues a missing track again, once its file is back. Returns false
    /// when the file is not in the library or its track is not missing.
    pub(crate) fn revive(&mut self, path: &Path) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if !track.is_missing() {
            return false;
        }
        track.status = TrackStatus::Queued;
        self.revision += 1;
        true
    }

    /// Queues a track whose analysis failed to be analyzed again. Returns
    /// false when the file is not in the library or its track did not fail.
    pub(crate) fn requeue_failed(&mut self, path: &Path) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if !matches!(track.status, TrackStatus::Failed(_)) {
            return false;
        }
        track.status = TrackStatus::Queued;
        self.review_count -= 1;
        self.revision += 1;
        true
    }

    /// Readies the track at `path` for analysis again. A failed track waits
    /// in the queue; an analyzed track keeps showing its analysis until the
    /// new one replaces it. Returns false when the file is not in the
    /// library or its track is queued, being analyzed or missing already.
    pub(crate) fn requeue_for_analysis(&mut self, path: &Path) -> bool {
        match self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get(*index))
            .map(|track| &track.status)
        {
            Some(TrackStatus::Analyzed(_)) => true,
            Some(TrackStatus::Failed(_)) => self.requeue_failed(path),
            _ => false,
        }
    }

    /// Gives a track whose queued analysis was cancelled a reason to show,
    /// so it can be analyzed again. Returns false when it is not queued.
    pub(crate) fn mark_stopped(&mut self, path: &Path) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if track.status != TrackStatus::Queued {
            return false;
        }
        track.status = TrackStatus::Failed(STOPPED_REASON.to_string());
        self.review_count += 1;
        self.revision += 1;
        true
    }

    /// Points the missing track of `old` at `new`, where its file is now,
    /// keeping the key, tempo and cues the user set. The track stays missing
    /// until [`Library::revive`] queues it. Returns false when `old` is not
    /// a missing track or `new` is already in the library.
    pub(crate) fn relink(&mut self, old: &Path, new: PathBuf) -> bool {
        if self.index_by_path.contains_key(&new) {
            return false;
        }
        let Some(index) = self.index_by_path.get(old).copied() else {
            return false;
        };
        if !self.tracks[index].is_missing() {
            return false;
        }
        let mut relinked = Track::new(new.clone(), self.tempo_range);
        relinked.status = TrackStatus::Missing;
        relinked.correction = self.tracks[index].correction;
        relinked.edited_cues = self.tracks[index].edited_cues.take();
        relinked.saved_loops = std::mem::take(&mut self.tracks[index].saved_loops);
        self.tracks[index] = relinked;
        self.index_by_path.remove(old);
        self.index_by_path.insert(new, index);
        self.revision += 1;
        self.structure_revision += 1;
        true
    }

    /// Points the track of `old` at `new`, where the same file is now,
    /// keeping its place, its analysis, its tags and what the user set.
    /// Returns false when `old` is not in the library or `new` already is.
    pub(crate) fn move_track(&mut self, old: &Path, new: PathBuf) -> bool {
        if self.index_by_path.contains_key(&new) {
            return false;
        }
        let Some(index) = self.index_by_path.remove(old) else {
            return false;
        };
        let at_new_path = Track::new(new.clone(), self.tempo_range);
        let track = &mut self.tracks[index];
        if track.tag_title.is_none() {
            track.title_lowercase = at_new_path.title_lowercase;
        }
        track.path = at_new_path.path;
        track.file_name = at_new_path.file_name;
        track.file_name_lowercase = at_new_path.file_name_lowercase;
        track.format = at_new_path.format;
        track.folder = at_new_path.folder;
        track.folder_lowercase = at_new_path.folder_lowercase;
        self.index_by_path.insert(new, index);
        self.revision += 1;
        self.structure_revision += 1;
        true
    }

    /// Takes the track of `path` out of the library. The tracks after it
    /// move up one index. Returns false when the file is not in the
    /// library.
    pub(crate) fn remove(&mut self, path: &Path) -> bool {
        let Some(index) = self.index_by_path.remove(path) else {
            return false;
        };
        let removed = self.tracks.remove(index);
        if removed.needs_review() {
            self.review_count -= 1;
        }
        for later_index in self.index_by_path.values_mut() {
            if *later_index > index {
                *later_index -= 1;
            }
        }
        self.revision += 1;
        self.structure_revision += 1;
        true
    }

    /// Marks a queued track as being analyzed now. Returns false when the
    /// file is not in the library or is no longer queued.
    pub(crate) fn mark_analyzing(&mut self, path: &Path) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if track.status != TrackStatus::Queued {
            return false;
        }
        track.status = TrackStatus::Analyzing;
        true
    }

    /// Stores the result of analyzing `path`. Returns false when the file is
    /// not in the library.
    pub(crate) fn record_outcome(
        &mut self,
        path: &Path,
        outcome: Result<TrackAnalysis, TrackFailure>,
    ) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if track.needs_review() {
            self.review_count -= 1;
        }
        track.status = match outcome {
            Ok(analysis) => {
                track.canonical_beat_grid = analysis.beat_grid;
                TrackStatus::Analyzed(Box::new(analysis.with_tempo_range(self.tempo_range)))
            }
            Err(TrackFailure::Failed(reason)) => {
                track.canonical_beat_grid = None;
                TrackStatus::Failed(reason)
            }
            Err(TrackFailure::Missing) => {
                track.canonical_beat_grid = None;
                TrackStatus::Missing
            }
        };
        if track.needs_review() {
            self.review_count += 1;
        }
        self.revision += 1;
        true
    }

    /// Sets the key, tempo and energy the user chose for the track at `path`; an
    /// empty correction goes back to the detected values. Returns false when
    /// the file is not in the library.
    pub(crate) fn set_correction(&mut self, path: &Path, correction: Correction) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if track.needs_review() {
            self.review_count -= 1;
        }
        track.correction = correction;
        if track.needs_review() {
            self.review_count += 1;
        }
        self.revision += 1;
        true
    }

    /// Sets the cues the user chose for the track at `path`; `None` goes
    /// back to the cues analysis placed. Returns false when the file is not
    /// in the library.
    pub(crate) fn set_edited_cues(&mut self, path: &Path, cues: Option<Vec<Cue>>) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        track.edited_cues = cues.map(|cues| TrackCues::edited(cues).cues);
        self.revision += 1;
        true
    }

    /// Sets the loops the user saved for the track at `path`. Returns false
    /// when the file is not in the library.
    pub(crate) fn set_saved_loops(&mut self, path: &Path, loops: Vec<SavedLoop>) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        track.saved_loops = euphoria_core::track_loops::sorted_loops(loops);
        self.revision += 1;
        true
    }

    /// The range tempos are shown in.
    pub(crate) fn tempo_range(&self) -> TempoRange {
        self.tempo_range
    }

    /// Shows every tempo in `range`. Nothing is analyzed again: each tempo
    /// is placed in the range from the estimate the analysis kept.
    pub(crate) fn set_tempo_range(&mut self, range: TempoRange) {
        if self.tempo_range == range {
            return;
        }
        self.tempo_range = range;
        for track in &mut self.tracks {
            track.tempo_range = range;
            if let TrackStatus::Analyzed(analysis) = &mut track.status {
                // The same as `with_tempo_range`, in place, so the rest of
                // the analysis, such as its key timeline, is not copied.
                analysis.set_tempo_range_from(track.canonical_beat_grid, range);
            }
        }
        self.review_count = self
            .tracks
            .iter()
            .filter(|track| track.needs_review())
            .count();
        self.revision += 1;
    }

    /// A number that changes whenever a folder or a track is added or a
    /// track's result or tags come in.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// A number that changes only when a folder or a track is added,
    /// removed or relinked, not when a result comes in.
    pub(crate) fn structure_revision(&self) -> u64 {
        self.structure_revision
    }

    /// Takes the title, artist, genre and key field of the track at `path` from
    /// its tags. Returns false when the file is not in the library.
    pub(crate) fn set_names(&mut self, path: &Path, name: TrackName) -> bool {
        let Some(track) = self
            .index_by_path
            .get(path)
            .and_then(|index| self.tracks.get_mut(*index))
        else {
            return false;
        };
        if track.needs_review() {
            self.review_count -= 1;
        }
        track.set_names(name);
        if track.needs_review() {
            self.review_count += 1;
        }
        self.revision += 1;
        true
    }

    /// Sets when the tracks at the given paths arrived, from the file times
    /// read at the scan. Returns how many tracks it set.
    pub(crate) fn set_added_times(&mut self, added: &HashMap<PathBuf, SystemTime>) -> usize {
        let mut changed = 0;
        for (path, time) in added {
            if let Some(index) = self.index_by_path.get(path).copied()
                && let Some(track) = self.tracks.get_mut(index)
            {
                track.added = Some(*time);
                changed += 1;
            }
        }
        if changed > 0 {
            self.revision += 1;
        }
        changed
    }

    /// How many tracks are in each state.
    pub(crate) fn counts(&self) -> LibraryCounts {
        LibraryCounts {
            total: self.tracks.len(),
            needs_review: self.review_count,
            missing: self
                .tracks
                .iter()
                .filter(|track| track.is_missing())
                .count(),
            recently_added: self
                .tracks
                .iter()
                .filter(|track| track.added_recently())
                .count(),
        }
    }

    /// Indexes of the tracks to show, filtered and in display order.
    ///
    /// Without a sort order tracks stay in the order they were added. With
    /// one, tracks that have no value in the sorted column come last in
    /// either direction, and ties keep the order they were added in.
    /// Only tracks inside `folder` are shown when it is given, `track_filters`
    /// narrow the rest, and the
    /// Folder column sorts by `folder_column`.
    pub(crate) fn visible_tracks(
        &self,
        filter: LibraryFilter,
        folder: Option<&Path>,
        query: &str,
        track_filters: &TrackFilters,
        sort_order: Option<SortOrder>,
        folder_column: &FolderColumn,
    ) -> Vec<usize> {
        let query_lowercase = query.trim().to_lowercase();
        let mut visible: Vec<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| match filter {
                LibraryFilter::AllTracks => true,
                LibraryFilter::NeedsReview => track.needs_review(),
                LibraryFilter::Missing => track.is_missing(),
                LibraryFilter::RecentlyAdded => track.added_recently(),
            })
            .filter(|(_, track)| folder.is_none_or(|folder| track.path.starts_with(folder)))
            .filter(|(_, track)| track.matches(&query_lowercase))
            .filter(|(index, track)| {
                track_filters.matches(&StagedTrack {
                    track,
                    stage: if track_filters.stages.is_empty() {
                        None
                    } else {
                        self.stage_at(*index)
                    },
                })
            })
            .map(|(index, _)| index)
            .collect();
        if let Some(sort_order) = sort_order {
            visible.sort_by(|first, second| match sort_order.column {
                SortColumn::Folder => directed(folder_column.compare(*first, *second), sort_order),
                _ => compare_tracks(&self.tracks[*first], &self.tracks[*second], sort_order),
            });
        }
        visible
    }
}

/// A track with its set stage, as a filter reads it.
struct StagedTrack<'track> {
    track: &'track Track,
    stage: Option<SetStage>,
}

impl euphoria_core::FilterableTrack for StagedTrack<'_> {
    fn is_analyzed(&self) -> bool {
        self.track.analysis().is_some()
    }

    fn bpm(&self) -> Option<f32> {
        self.track.bpm()
    }

    fn energy(&self) -> Option<u8> {
        self.track.energy()
    }

    fn quality(&self) -> Option<&QualityReport> {
        self.track.quality()
    }

    fn stage(&self) -> Option<SetStage> {
        self.stage
    }
}

impl Library {
    /// The rows of a playlist holding `paths` in order: the tracks of the
    /// library among them that match the search, in the playlist's order or
    /// sorted by `sort_order`. Files the library does not hold are left out.
    pub(crate) fn playlist_rows(
        &self,
        paths: &[PathBuf],
        query: &str,
        track_filters: &TrackFilters,
        sort_order: Option<SortOrder>,
        folder_column: &FolderColumn,
    ) -> Vec<usize> {
        let query_lowercase = query.trim().to_lowercase();
        let mut rows: Vec<usize> = paths
            .iter()
            .filter_map(|path| self.index_of(path))
            .filter(|index| self.tracks[*index].matches(&query_lowercase))
            .filter(|index| track_filters.matches(&self.tracks[*index]))
            .collect();
        if let Some(sort_order) = sort_order {
            rows.sort_by(|first, second| match sort_order.column {
                SortColumn::Folder => directed(folder_column.compare(*first, *second), sort_order),
                _ => compare_tracks(&self.tracks[*first], &self.tracks[*second], sort_order),
            });
        }
        rows
    }
}

fn compare_tracks(first: &Track, second: &Track, sort_order: SortOrder) -> Ordering {
    match sort_order.column {
        SortColumn::Title => directed(
            first.title_lowercase.cmp(&second.title_lowercase),
            sort_order,
        ),
        SortColumn::Artist => compare_optional(
            first.artist_lowercase.as_ref(),
            second.artist_lowercase.as_ref(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Format => directed(first.format.cmp(&second.format), sort_order),
        SortColumn::Folder => Ordering::Equal,
        SortColumn::Genre => compare_optional(
            first.genre_lowercase.as_ref(),
            second.genre_lowercase.as_ref(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Album => compare_optional(
            first.album_lowercase.as_ref(),
            second.album_lowercase.as_ref(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Label => compare_optional(
            first.label_lowercase.as_ref(),
            second.label_lowercase.as_ref(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Year => compare_optional(first.year, second.year, sort_order, Ord::cmp),
        SortColumn::Comment => compare_optional(
            first.comment_lowercase.as_ref(),
            second.comment_lowercase.as_ref(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Bitrate => compare_optional(
            first.bitrate_kbps(),
            second.bitrate_kbps(),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Added => compare_optional(
            first.added.map(to_seconds),
            second.added.map(to_seconds),
            sort_order,
            f64::total_cmp,
        ),
        SortColumn::Key => compare_optional(
            first
                .key()
                .map(|key| CamelotPosition::of(&key).wheel_order()),
            second
                .key()
                .map(|key| CamelotPosition::of(&key).wheel_order()),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Bpm => compare_optional(first.bpm(), second.bpm(), sort_order, f32::total_cmp),
        SortColumn::Energy => {
            compare_optional(first.energy(), second.energy(), sort_order, Ord::cmp)
        }
        SortColumn::Cues => {
            compare_optional(first.cue_count(), second.cue_count(), sort_order, Ord::cmp)
        }
        SortColumn::Quality => compare_optional(
            first.quality().map(|report| quality_rank(report.verdict)),
            second.quality().map(|report| quality_rank(report.verdict)),
            sort_order,
            Ord::cmp,
        ),
        SortColumn::Duration => compare_optional(
            first.duration_seconds(),
            second.duration_seconds(),
            sort_order,
            f32::total_cmp,
        ),
    }
}

/// An instant as seconds since the Unix epoch, for sorting instants. An
/// instant before the epoch sorts before all of them.
fn to_seconds(time: SystemTime) -> f64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(f64::MIN, |age| age.as_secs_f64())
}

/// Where a verdict sits from the most to the least worth checking.
fn quality_rank(verdict: QualityVerdict) -> u8 {
    match verdict {
        QualityVerdict::LikelyReencoded => 0,
        QualityVerdict::WeakOnABigSystem => 1,
        QualityVerdict::Acceptable => 2,
        QualityVerdict::Good => 3,
        QualityVerdict::LimitedBandwidth => 4,
        QualityVerdict::Lossless => 5,
    }
}

fn directed(ordering: Ordering, sort_order: SortOrder) -> Ordering {
    if sort_order.descending {
        ordering.reverse()
    } else {
        ordering
    }
}

fn compare_optional<Value>(
    first: Option<Value>,
    second: Option<Value>,
    sort_order: SortOrder,
    compare: impl Fn(&Value, &Value) -> Ordering,
) -> Ordering {
    match (first, second) {
        (Some(first), Some(second)) => directed(compare(&first, &second), sort_order),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag_names(title: Option<String>, artist: Option<String>) -> TrackName {
        TrackName {
            title,
            artist,
            ..TrackName::default()
        }
    }

    fn analysis(key: Option<&str>, bpm: Option<f32>, duration_seconds: f32) -> TrackAnalysis {
        TrackAnalysis {
            duration_seconds,
            key: key.map(|text| text.parse().unwrap()),
            bpm,
            energy: None,
            tuning_cents: None,
            key_runner_up: None,
            key_score_margin: None,
            key_source: None,
            loudness_range_lu: None,
            pitch_class_profile: None,
            tempo_estimate: None,
            tempo_score_margin: None,
            tempo_octave_evidence: None,
            beat_grid: None,
            cues: Vec::new(),
            key_timeline: Vec::new(),
            quality: None,
        }
    }

    /// Six tracks: four analyzed, one failed, one still pending.
    fn sample_library() -> Library {
        let mut library = Library::default();
        library.add_files(
            [
                "/music/house/Low Tide.aiff",
                "/music/house/saffron.mp3",
                "/music/techno/Glasshouse.flac",
                "/music/techno/Undertow.wav",
                "/music/techno/broken.mp3",
                "/music/techno/waiting.m4a",
            ]
            .map(PathBuf::from)
            .to_vec(),
        );
        let outcomes = [
            (
                "/music/house/Low Tide.aiff",
                Some("A minor"),
                Some(124.0),
                408.0,
            ),
            (
                "/music/house/saffron.mp3",
                Some("E minor"),
                Some(122.0),
                432.0,
            ),
            (
                "/music/techno/Glasshouse.flac",
                Some("C major"),
                Some(124.5),
                362.0,
            ),
            ("/music/techno/Undertow.wav", None, None, 370.0),
        ];
        for (path, key, bpm, duration_seconds) in outcomes {
            library.record_outcome(Path::new(path), Ok(analysis(key, bpm, duration_seconds)));
        }
        library.record_outcome(
            Path::new("/music/techno/broken.mp3"),
            Err("cannot decode".into()),
        );
        library
    }

    fn names(library: &Library, indexes: &[usize]) -> Vec<String> {
        indexes
            .iter()
            .map(|index| library.tracks()[*index].file_name.clone())
            .collect()
    }

    fn visible(library: &Library, query: &str, sort_order: Option<SortOrder>) -> Vec<String> {
        names(
            library,
            &library.visible_tracks(
                LibraryFilter::AllTracks,
                None,
                query,
                &TrackFilters::default(),
                sort_order,
                &FolderColumn::new(library.tracks(), library.folders(), None),
            ),
        )
    }

    fn ascending(column: SortColumn) -> Option<SortOrder> {
        Some(SortOrder {
            column,
            descending: false,
        })
    }

    fn descending(column: SortColumn) -> Option<SortOrder> {
        Some(SortOrder {
            column,
            descending: true,
        })
    }

    #[test]
    fn the_title_comes_from_the_tags_with_the_file_name_as_fallback() {
        let mut library = sample_library();
        assert_eq!(library.tracks()[0].title(), "Low Tide.aiff");
        assert!(library.set_names(
            Path::new("/music/house/Low Tide.aiff"),
            TrackName {
                genre: Some("Deep House".to_string()),
                ..tag_names(
                    Some("Low Tide (Extended Mix)".to_string()),
                    Some("Marine Layer".to_string()),
                )
            },
        ));
        assert!(!library.set_names(Path::new("/nowhere.mp3"), tag_names(None, None)));
        let track = &library.tracks()[0];
        assert_eq!(track.title(), "Low Tide (Extended Mix)");
        assert_eq!(track.artist.as_deref(), Some("Marine Layer"));
        assert_eq!(track.genre.as_deref(), Some("Deep House"));
        assert_eq!(track.file_name, "Low Tide.aiff");
    }

    #[test]
    fn a_tag_with_several_artists_shows_them_with_commas_and_keeps_the_tag() {
        let mut library = sample_library();
        library.set_names(
            Path::new("/music/techno/Undertow.wav"),
            tag_names(
                Some("Umuthi (The Cure)".to_string()),
                Some("BlaQRhythm;Elo Mude".to_string()),
            ),
        );
        let track = library
            .track_by_path(Path::new("/music/techno/Undertow.wav"))
            .unwrap();
        assert_eq!(track.artist.as_deref(), Some("BlaQRhythm;Elo Mude"));
        assert_eq!(
            track.shown_artist().as_deref(),
            Some("BlaQRhythm, Elo Mude")
        );
        assert_eq!(track.artist_or_folder(), "BlaQRhythm, Elo Mude");
        assert_eq!(visible(&library, "blaqrhythm", None), ["Undertow.wav"]);
        assert_eq!(visible(&library, "elo mude", None), ["Undertow.wav"]);
        assert_eq!(visible(&library, "blaqrhythm, elo", None), ["Undertow.wav"]);
    }

    #[test]
    fn search_finds_the_title_and_the_artist_as_well_as_the_file_name() {
        let mut library = sample_library();
        library.set_names(
            Path::new("/music/techno/Undertow.wav"),
            tag_names(
                Some("Deep Water".to_string()),
                Some("Kaito Sato".to_string()),
            ),
        );
        assert_eq!(visible(&library, "kaito", None), ["Undertow.wav"]);
        assert_eq!(visible(&library, "deep water", None), ["Undertow.wav"]);
        assert_eq!(visible(&library, "undertow", None), ["Undertow.wav"]);
    }

    #[test]
    fn sorting_by_title_uses_the_tags_and_by_artist_puts_tracks_without_one_last() {
        let mut library = sample_library();
        library.set_names(
            Path::new("/music/techno/waiting.m4a"),
            tag_names(
                Some("Aaa first by title".to_string()),
                Some("Zed".to_string()),
            ),
        );
        library.set_names(
            Path::new("/music/house/saffron.mp3"),
            tag_names(None, Some("anna".to_string())),
        );
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Title))[0],
            "waiting.m4a"
        );
        let by_artist = visible(&library, "", ascending(SortColumn::Artist));
        assert_eq!(by_artist[..2], ["saffron.mp3", "waiting.m4a"]);
        let by_artist_descending = visible(&library, "", descending(SortColumn::Artist));
        assert_eq!(by_artist_descending[..2], ["waiting.m4a", "saffron.mp3"]);
        assert_eq!(by_artist_descending.len(), 6);
    }

    /// An analysis rated by the core's confidence rules: a key margin of
    /// 0.02 is high and 0.001 low; a tempo margin of 0.6 is high and 0.01 low.
    fn rated(key_margin: f32, tempo_estimate: f32, tempo_margin: f32) -> TrackAnalysis {
        TrackAnalysis {
            key_runner_up: Some("E minor".parse().unwrap()),
            key_score_margin: Some(key_margin),
            key_source: None,
            loudness_range_lu: None,
            pitch_class_profile: None,
            tempo_estimate: Some(tempo_estimate),
            tempo_score_margin: Some(tempo_margin),
            tempo_octave_evidence: None,
            ..analysis(Some("A minor"), Some(tempo_estimate), 300.0)
        }
    }

    #[test]
    fn a_correction_wins_over_the_analysis_and_resets_to_it() {
        let mut library = Library::default();
        let path = Path::new("/music/track.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));
        let e_minor: Key = "E minor".parse().unwrap();
        let revision = library.revision();

        let correction = Correction::of_key(e_minor).with_bpm(Some(62.0)).unwrap();
        assert!(library.set_correction(path, correction));
        let track = &library.tracks()[0];
        assert_eq!(track.key(), Some(e_minor));
        assert_eq!(track.bpm(), Some(62.0));
        assert_eq!(track.detected_key(), Some("A minor".parse().unwrap()));
        assert_eq!(track.detected_bpm(), Some(124.0));
        assert!(library.revision() > revision);
        let folder_column = FolderColumn::new(library.tracks(), library.folders(), None);
        let found = library.visible_tracks(
            LibraryFilter::AllTracks,
            None,
            "9a",
            &TrackFilters::default(),
            None,
            &folder_column,
        );
        assert_eq!(found.len(), 1, "search finds the key the user set");

        library.set_tempo_range(TempoRange::new(70.0, 140.0).unwrap());
        assert_eq!(
            library.tracks()[0].bpm(),
            Some(62.0),
            "a tempo set by hand is not folded"
        );

        assert!(library.set_correction(path, Correction::default()));
        let track = &library.tracks()[0];
        assert_eq!(track.key(), Some("A minor".parse().unwrap()));
        assert_eq!(track.bpm(), Some(124.0));
        assert!(!library.set_correction(Path::new("/music/other.mp3"), correction));
    }

    #[test]
    fn a_corrected_value_leaves_needs_review_and_the_other_value_still_counts() {
        let mut library = Library::default();
        let both = Path::new("/music/both doubtful.mp3");
        let failed = Path::new("/music/broken.mp3");
        library.add_files(vec![both.to_path_buf(), failed.to_path_buf()]);
        library.record_outcome(both, Ok(rated(0.001, 174.0, 0.01)));
        library.record_outcome(failed, Err("cannot decode".into()));
        assert_eq!(library.counts().needs_review, 2);

        let key_only = Correction::of_key("E minor".parse().unwrap());
        library.set_correction(both, key_only);
        assert_eq!(
            library.counts().needs_review,
            2,
            "the tempo is still doubtful"
        );
        library.set_correction(both, key_only.with_bpm(Some(124.0)).unwrap());
        assert_eq!(library.counts().needs_review, 1);
        library.set_correction(failed, key_only);
        assert_eq!(
            library.counts().needs_review,
            1,
            "a failed file still needs a look"
        );
        library.set_correction(both, Correction::default());
        assert_eq!(library.counts().needs_review, 2);
    }

    #[test]
    fn a_correction_given_before_the_analysis_counts_once_it_arrives() {
        let mut library = Library::default();
        let path = Path::new("/music/early.mp3");
        library.add_files(vec![path.to_path_buf()]);
        let correction = Correction::of_key("E minor".parse().unwrap())
            .with_bpm(Some(124.0))
            .unwrap();
        library.set_correction(path, correction);
        assert_eq!(library.tracks()[0].key(), Some("E minor".parse().unwrap()));
        library.record_outcome(path, Ok(rated(0.001, 124.0, 0.01)));
        assert_eq!(library.counts().needs_review, 0);
        assert_eq!(library.tracks()[0].key(), Some("E minor".parse().unwrap()));
    }

    fn with_tag_key(text: &str) -> TrackName {
        TrackName {
            key: TagKey::from_text(text),
            ..TrackName::default()
        }
    }

    #[test]
    fn a_key_that_differs_from_the_tags_needs_review_until_the_user_sets_one() {
        let mut library = Library::default();
        let path = Path::new("/music/sure.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));
        assert_eq!(library.counts().needs_review, 0);

        library.set_names(path, with_tag_key("9A"));
        let track = &library.tracks()[0];
        assert_eq!(track.key_conflict(), Some(KeyDifference::Fifth));
        assert_eq!(library.counts().needs_review, 1);
        let listed = library.visible_tracks(
            LibraryFilter::NeedsReview,
            None,
            "",
            &TrackFilters::default(),
            None,
            &FolderColumn::default(),
        );
        assert_eq!(names(&library, &listed), ["sure.mp3"]);

        let a_minor: Key = "A minor".parse().unwrap();
        library.set_correction(path, Correction::of_key(a_minor));
        assert_eq!(library.tracks()[0].key_conflict(), None);
        assert_eq!(
            library.tracks()[0].tag_key_agreement(),
            Some(TagKeyAgreement::Differs(KeyDifference::Fifth)),
            "the difference is still shown"
        );
        assert_eq!(library.counts().needs_review, 0);
    }

    #[test]
    fn each_reason_is_named_and_a_track_can_have_several() {
        let mut library = Library::default();
        let broken = Path::new("/music/broken.mp3");
        let key = Path::new("/music/key.mp3");
        let tempo = Path::new("/music/tempo.mp3");
        let everything = Path::new("/music/everything.mp3");
        let sure = Path::new("/music/sure.mp3");
        for path in [broken, key, tempo, everything, sure] {
            library.add_files(vec![path.to_path_buf()]);
        }
        library.record_outcome(broken, Err("cannot decode".into()));
        library.record_outcome(key, Ok(rated(0.001, 124.0, 0.6)));
        library.record_outcome(tempo, Ok(rated(0.02, 87.0, 0.01)));
        library.record_outcome(everything, Ok(rated(0.001, 87.0, 0.01)));
        library.record_outcome(sure, Ok(rated(0.02, 124.0, 0.6)));
        library.set_names(everything, with_tag_key("9A"));
        let tag_key = library.tracks()[3].tag_key.as_ref().unwrap().key.unwrap();

        let reasons = |index: usize| library.tracks()[index].review_reasons();
        assert_eq!(
            reasons(0),
            [ReviewReason::Failed("cannot decode".to_string())]
        );
        assert_eq!(reasons(1), [ReviewReason::KeyUnsure]);
        assert_eq!(reasons(2), [ReviewReason::TempoUnsure]);
        assert_eq!(
            reasons(3),
            [
                ReviewReason::KeyUnsure,
                ReviewReason::TempoUnsure,
                ReviewReason::KeyConflict { tag_key }
            ]
        );
        assert!(reasons(4).is_empty());
        assert!(!library.tracks()[4].needs_review());
        assert_eq!(library.counts().needs_review, 4);
    }

    #[test]
    fn the_tempo_range_decides_whether_a_doubtful_tempo_is_counted_for_review() {
        let mut library = Library::default();
        let dubstep = Path::new("/music/dubstep.mp3");
        let house = Path::new("/music/house.mp3");
        library.add_files(vec![dubstep.to_path_buf()]);
        library.record_outcome(dubstep, Ok(rated(0.02, 140.0, 0.01)));
        assert!(library.tracks()[0].review_reasons().is_empty());
        assert_eq!(library.counts().needs_review, 0);

        let hip_hop = TempoRange::new(70.0, 140.0).unwrap();
        library.set_tempo_range(hip_hop);
        assert_eq!(
            library.tracks()[0].review_reasons(),
            [ReviewReason::TempoUnsure]
        );
        assert_eq!(library.counts().needs_review, 1);

        library.add_files(vec![house.to_path_buf()]);
        library.record_outcome(house, Ok(rated(0.02, 119.8, 0.01)));
        assert!(library.tracks()[1].review_reasons().is_empty());
        assert_eq!(library.counts().needs_review, 1);

        library.set_tempo_range(TempoRange::DEFAULT);
        assert_eq!(library.counts().needs_review, 0);
    }

    #[test]
    fn looks_right_ends_the_doubt_without_setting_a_value_and_keeps_the_grid() {
        let mut library = Library::default();
        let path = Path::new("/music/doubtful.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Ok(rated(0.001, 87.0, 0.01)));
        assert_eq!(library.counts().needs_review, 1);

        let key_confirmed = Correction::default().confirming_key();
        library.set_correction(path, key_confirmed);
        let track = &library.tracks()[0];
        assert_eq!(track.review_reasons(), [ReviewReason::TempoUnsure]);
        assert_eq!(track.key(), Some("A minor".parse().unwrap()));
        assert_eq!(library.counts().needs_review, 1);

        library.set_correction(path, key_confirmed.confirming_bpm());
        let track = &library.tracks()[0];
        assert!(track.review_reasons().is_empty());
        assert_eq!(track.bpm(), Some(174.0), "the tempo is the detected one");
        assert_eq!(library.counts().needs_review, 0);

        library.record_outcome(path, Ok(rated(0.001, 87.0, 0.01)));
        assert_eq!(
            library.counts().needs_review,
            0,
            "analyzing again keeps the confirmation"
        );

        library.set_correction(path, Correction::default());
        assert_eq!(library.counts().needs_review, 1);
    }

    #[test]
    fn a_key_conflict_settled_either_way_stays_settled() {
        let mut library = Library::default();
        let path = Path::new("/music/sure.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));
        library.set_names(path, with_tag_key("9A"));
        let tag_key = library.tracks()[0].tag_key.as_ref().unwrap().key.unwrap();
        assert_eq!(library.counts().needs_review, 1);

        library.set_correction(path, Correction::of_key(tag_key));
        assert_eq!(library.counts().needs_review, 0);
        library.set_correction(path, Correction::default().confirming_key());
        assert_eq!(library.tracks()[0].key_conflict(), None);
        assert_eq!(library.counts().needs_review, 0);
        assert_eq!(library.tracks()[0].key(), Some("A minor".parse().unwrap()));

        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));
        library.set_names(path, with_tag_key("9A"));
        assert_eq!(
            library.counts().needs_review,
            0,
            "re-read tags, same answer"
        );
    }

    #[test]
    fn a_failed_track_is_queued_again_and_leaves_needs_review() {
        let mut library = Library::default();
        let path = Path::new("/music/broken.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Err("cannot decode".into()));
        assert_eq!(library.counts().needs_review, 1);
        assert!(library.requeue_failed(path));
        assert_eq!(library.counts().needs_review, 0);
        assert!(library.tracks()[0].is_unfinished());
        assert!(!library.requeue_failed(path));
    }

    #[test]
    fn tags_that_agree_or_cannot_be_read_do_not_need_review() {
        let mut library = Library::default();
        let path = Path::new("/music/sure.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));

        library.set_names(path, with_tag_key("8A - Energy 7"));
        assert_eq!(
            library.tracks()[0].tag_key_agreement(),
            Some(TagKeyAgreement::Same)
        );
        library.set_names(path, with_tag_key("banger"));
        assert_eq!(
            library.tracks()[0].tag_key_agreement(),
            Some(TagKeyAgreement::Unreadable)
        );
        library.set_names(path, with_tag_key(""));
        assert_eq!(library.tracks()[0].tag_key, None);
        assert_eq!(library.counts().needs_review, 0);
    }

    #[test]
    fn tags_read_before_the_analysis_count_once_it_arrives() {
        let mut library = Library::default();
        let path = Path::new("/music/sure.mp3");
        library.add_files(vec![path.to_path_buf()]);
        library.set_names(path, with_tag_key("8B"));
        assert_eq!(library.counts().needs_review, 0);
        library.record_outcome(path, Ok(rated(0.02, 124.0, 0.6)));
        assert_eq!(
            library.tracks()[0].key_conflict(),
            Some(KeyDifference::Relative)
        );
        assert_eq!(library.counts().needs_review, 1);
        library.set_names(path, with_tag_key("Am"));
        assert_eq!(library.counts().needs_review, 0, "the tags were rewritten");
    }

    #[test]
    fn needs_review_lists_low_keys_low_tempos_and_failed_files() {
        let mut library = Library::default();
        library.add_files(
            [
                "/music/sure.mp3",
                "/music/doubtful key.mp3",
                "/music/doubtful tempo.mp3",
                "/music/broken.mp3",
                "/music/waiting.mp3",
            ]
            .map(PathBuf::from)
            .to_vec(),
        );
        library.record_outcome(Path::new("/music/sure.mp3"), Ok(rated(0.02, 124.0, 0.6)));
        library.record_outcome(
            Path::new("/music/doubtful key.mp3"),
            Ok(rated(0.001, 124.0, 0.6)),
        );
        library.record_outcome(
            Path::new("/music/doubtful tempo.mp3"),
            Ok(rated(0.02, 174.0, 0.01)),
        );
        library.record_outcome(Path::new("/music/broken.mp3"), Err("cannot decode".into()));
        let needing_review = library.visible_tracks(
            LibraryFilter::NeedsReview,
            None,
            "",
            &TrackFilters::default(),
            None,
            &FolderColumn::default(),
        );
        assert_eq!(
            names(&library, &needing_review),
            ["doubtful key.mp3", "doubtful tempo.mp3", "broken.mp3"]
        );
        assert_eq!(library.counts().needs_review, 3);

        library.record_outcome(
            Path::new("/music/doubtful key.mp3"),
            Ok(rated(0.02, 124.0, 0.6)),
        );
        assert_eq!(
            library.counts().needs_review,
            2,
            "a result that came in again"
        );
    }

    #[test]
    fn a_tempo_range_moves_every_tempo_without_analyzing_again() {
        let mut library = Library::default();
        library.add_files(
            ["/music/half time.mp3", "/music/house.mp3"]
                .map(PathBuf::from)
                .to_vec(),
        );
        library.record_outcome(
            Path::new("/music/half time.mp3"),
            Ok(rated(0.02, 87.0, 0.6)),
        );
        library.record_outcome(Path::new("/music/house.mp3"), Ok(rated(0.02, 124.0, 0.6)));
        let tempos = |library: &Library| -> Vec<Option<f32>> {
            library.tracks().iter().map(Track::bpm).collect()
        };
        assert_eq!(tempos(&library), [Some(174.0), Some(124.0)]);

        let hip_hop = TempoRange::new(70.0, 140.0).unwrap();
        let revision = library.revision();
        library.set_tempo_range(hip_hop);
        assert_eq!(library.tempo_range(), hip_hop);
        assert_eq!(tempos(&library), [Some(87.0), Some(124.0)]);
        assert!(library.revision() > revision);

        library.add_files(vec![PathBuf::from("/music/late.mp3")]);
        library.record_outcome(Path::new("/music/late.mp3"), Ok(rated(0.02, 150.0, 0.6)));
        assert_eq!(
            library.tracks()[2].bpm(),
            Some(75.0),
            "a result that comes in later"
        );
    }

    #[test]
    fn a_range_set_in_place_gives_the_tempos_a_new_analysis_would() {
        let mut library = Library::default();
        let paths = [
            "/music/a.mp3",
            "/music/b.mp3",
            "/music/c.mp3",
            "/music/d.mp3",
        ];
        library.add_files(paths.map(PathBuf::from).to_vec());
        let estimates = [87.0, 124.0, 150.0, 61.5];
        for (path, estimate) in paths.iter().zip(estimates) {
            let mut analysis = rated(0.02, estimate, 0.6);
            analysis.beat_grid = Some(BeatGrid {
                first_downbeat_seconds: 0.125,
                bpm: f64::from(estimate),
                salience: 5.0,
                drift_seconds: None,
            });
            library.record_outcome(Path::new(path), Ok(analysis));
        }
        let mut no_estimate = analysis(Some("A minor"), Some(95.0), 300.0);
        no_estimate.key_timeline = vec![euphoria_core::KeySection {
            start_seconds: 0.0,
            end_seconds: 300.0,
            key: "A minor".parse().unwrap(),
        }];
        library.add_files(vec![PathBuf::from("/music/e.mp3")]);
        library.record_outcome(Path::new("/music/e.mp3"), Ok(no_estimate.clone()));

        for range in [
            TempoRange::new(70.0, 140.0).unwrap(),
            TempoRange::new(120.0, 200.0).unwrap(),
            TempoRange::DEFAULT,
        ] {
            library.set_tempo_range(range);
            for track in library.tracks() {
                let analysis = track.analysis().unwrap();
                let expected = analysis.clone().with_tempo_range(range);
                assert_eq!(analysis.bpm, expected.bpm, "{range}");
                assert_eq!(analysis.beat_grid, expected.beat_grid, "{range}");
            }
        }
        let kept = library.tracks()[4].analysis().unwrap();
        assert_eq!(kept.key_timeline, no_estimate.key_timeline);
    }

    #[test]
    fn a_range_set_and_set_back_restores_the_downbeat_analysis_fitted() {
        let mut library = Library::default();
        let path = Path::new("/music/a.mp3");
        library.add_files(vec![PathBuf::from(path)]);
        let mut analysis = rated(0.02, 87.0, 0.6);
        analysis.beat_grid = Some(BeatGrid {
            first_downbeat_seconds: 2.0,
            bpm: 87.0,
            salience: 5.0,
            drift_seconds: None,
        });
        library.record_outcome(path, Ok(analysis));

        // 2.0 seconds is beyond the 1.379-second bar of the 174 BPM grid
        // this range reports, so its projection wraps the downbeat.
        library.set_tempo_range(TempoRange::new(120.0, 240.0).unwrap());
        let grid = library.tracks()[0].analysis().unwrap().beat_grid.unwrap();
        assert_eq!(grid.bpm, 174.0, "the reported tempo's octave");
        assert!((grid.first_downbeat_seconds - 2.0 % (4.0 * 60.0 / 174.0)).abs() < 1e-3);

        // Going back to the range the analysis fitted in restores the fitted
        // grid; projecting the wrapped one instead would keep it at 0.62.
        library.set_tempo_range(TempoRange::new(60.0, 120.0).unwrap());
        let restored = library.tracks()[0].analysis().unwrap();
        assert_eq!(restored.beat_grid.unwrap().bpm, 87.0);
        assert!((restored.beat_grid.unwrap().first_downbeat_seconds - 2.0).abs() < 1e-3);
    }
    #[test]
    fn search_finds_a_key_in_every_notation() {
        let mut library = sample_library();
        library.record_outcome(
            Path::new("/music/techno/waiting.m4a"),
            Ok(analysis(Some("C major"), Some(120.0), 300.0)),
        );
        for code in ["8a", "1m", "am"] {
            assert_eq!(visible(&library, code, None), ["Low Tide.aiff"], "{code}");
        }
    }

    #[test]
    fn a_track_shows_its_file_name_format_and_folder() {
        let library = sample_library();
        let track = &library.tracks()[0];
        assert_eq!(track.file_name, "Low Tide.aiff");
        assert_eq!(track.format, "AIFF");
        assert_eq!(track.folder, "house");
    }

    #[test]
    fn a_moved_track_keeps_its_place_analysis_and_tags_under_its_new_name() {
        let mut library = sample_library();
        let old = library.tracks()[0].path.clone();
        let tagged_title = library.tracks()[0].tag_title.clone();
        let status = library.tracks()[0].status.clone();
        let new = PathBuf::from("/music/moved/renamed.flac");
        assert!(library.move_track(&old, new.clone()));
        let moved = &library.tracks()[0];
        assert_eq!(moved.path, new);
        assert_eq!(moved.file_name, "renamed.flac");
        assert_eq!(moved.format, "FLAC");
        assert_eq!(moved.folder, "moved");
        assert_eq!(moved.tag_title, tagged_title);
        assert_eq!(moved.status, status);
        assert_eq!(library.index_of(&new), Some(0));
        assert_eq!(library.index_of(&old), None);
        assert!(!library.move_track(&old, PathBuf::from("/music/other.mp3")));
        let second = library.tracks()[1].path.clone();
        assert!(!library.move_track(&second, new));
    }

    #[test]
    fn a_track_is_queued_then_analyzing_then_analyzed() {
        let mut library = Library::default();
        let path = PathBuf::from("/music/next.mp3");
        library.add_files(vec![path.clone()]);
        assert_eq!(library.tracks()[0].status, TrackStatus::Queued);
        assert!(library.tracks()[0].is_unfinished());

        assert!(library.mark_analyzing(&path));
        assert_eq!(library.tracks()[0].status, TrackStatus::Analyzing);
        assert!(library.tracks()[0].is_unfinished());

        library.record_outcome(&path, Ok(analysis(None, None, 300.0)));
        assert!(!library.tracks()[0].is_unfinished());
        assert!(
            !library.mark_analyzing(&path),
            "a finished track stays finished"
        );
        assert!(library.tracks()[0].analysis().is_some());
        assert!(!library.mark_analyzing(Path::new("/music/unknown.mp3")));
    }

    #[test]
    fn adding_a_file_twice_keeps_one_track() {
        let mut library = sample_library();
        let added = library.add_files(vec![
            PathBuf::from("/music/house/saffron.mp3"),
            PathBuf::from("/music/house/new.mp3"),
        ]);
        assert_eq!(added, vec![PathBuf::from("/music/house/new.mp3")]);
        assert_eq!(library.counts().total, 7);
    }

    fn with_quality(verdict: QualityVerdict) -> TrackAnalysis {
        TrackAnalysis {
            quality: Some(QualityReport {
                codec: "aac".to_string(),
                lossless: false,
                bitrate_kbps: Some(128),
                sample_rate: 44_100,
                bit_depth: None,
                channels: Some(2),
                cutoff_hz: Some(16_000.0),
                clipped_share: 0.0,
                integrated_loudness_lufs: None,
                true_peak_dbtp: None,
                damage: Default::default(),
                cancelled_share: 0.0,
                verdict,
            }),
            ..analysis(Some("A minor"), Some(124.0), 300.0)
        }
    }

    #[test]
    fn the_quality_column_sorts_weak_and_likely_re_encoded_tracks_first() {
        let mut library = sample_library();
        library.record_outcome(
            Path::new("/music/house/Low Tide.aiff"),
            Ok(with_quality(QualityVerdict::WeakOnABigSystem)),
        );
        library.record_outcome(
            Path::new("/music/house/saffron.mp3"),
            Ok(with_quality(QualityVerdict::Good)),
        );
        library.record_outcome(
            Path::new("/music/techno/Glasshouse.flac"),
            Ok(with_quality(QualityVerdict::LikelyReencoded)),
        );
        assert!(library.tracks()[0].quality().is_some());
        assert!(library.tracks()[4].quality().is_none());

        let by_quality = visible(&library, "", ascending(SortColumn::Quality));
        assert_eq!(
            &by_quality[..3],
            ["Glasshouse.flac", "Low Tide.aiff", "saffron.mp3"]
        );
        let reversed = visible(&library, "", descending(SortColumn::Quality));
        assert_eq!(
            &reversed[..3],
            ["saffron.mp3", "Low Tide.aiff", "Glasshouse.flac"]
        );
    }

    #[test]
    fn a_limited_bandwidth_is_information_and_not_a_reason_to_check() {
        let mut library = sample_library();
        library.record_outcome(
            Path::new("/music/house/saffron.mp3"),
            Ok(with_quality(QualityVerdict::LimitedBandwidth)),
        );
        library.record_outcome(
            Path::new("/music/house/Low Tide.aiff"),
            Ok(with_quality(QualityVerdict::Lossless)),
        );
        let by_quality = visible(&library, "", ascending(SortColumn::Quality));
        let limited = by_quality.iter().position(|name| name == "saffron.mp3");
        let lossless = by_quality.iter().position(|name| name == "Low Tide.aiff");
        assert!(limited < lossless);
    }

    #[test]
    fn sorts_by_the_number_of_cues_edited_ones_included() {
        let mut library = sample_library();
        let cue = |seconds: f64| Cue {
            seconds,
            name: String::new(),
            hot_cue: None,
            energy: None,
        };
        library.set_edited_cues(
            Path::new("/music/house/saffron.mp3"),
            Some(vec![cue(1.0), cue(2.0), cue(3.0)]),
        );
        library.set_edited_cues(
            Path::new("/music/techno/Undertow.wav"),
            Some(vec![cue(1.0)]),
        );
        let saffron = library.track_by_path(Path::new("/music/house/saffron.mp3"));
        assert_eq!(saffron.unwrap().cue_count(), Some(3));
        let waiting = library.track_by_path(Path::new("/music/techno/waiting.m4a"));
        assert_eq!(waiting.unwrap().cue_count(), None);
        let ascending_names = visible(&library, "", ascending(SortColumn::Cues));
        assert_eq!(ascending_names[ascending_names.len() - 4], "Undertow.wav");
        assert_eq!(ascending_names[ascending_names.len() - 3], "saffron.mp3");
        let descending_names = visible(&library, "", descending(SortColumn::Cues));
        assert_eq!(descending_names[0], "saffron.mp3");
        assert_eq!(descending_names[1], "Undertow.wav");
    }

    #[test]
    fn counts_follow_outcomes() {
        let mut library = sample_library();
        assert_eq!(
            library.counts(),
            LibraryCounts {
                total: 6,
                needs_review: 1,
                missing: 0,
                recently_added: 0,
            }
        );
        library.record_outcome(
            Path::new("/music/techno/broken.mp3"),
            Ok(analysis(None, None, 1.0)),
        );
        assert_eq!(library.counts().needs_review, 0);
        assert!(!library.record_outcome(Path::new("/not/in/library.mp3"), Err("".into())));
    }

    #[test]
    fn without_a_sort_order_tracks_stay_in_the_order_added() {
        let library = sample_library();
        assert_eq!(
            visible(&library, "", None),
            [
                "Low Tide.aiff",
                "saffron.mp3",
                "Glasshouse.flac",
                "Undertow.wav",
                "broken.mp3",
                "waiting.m4a"
            ]
        );
    }

    #[test]
    fn sorts_titles_without_regard_to_letter_case() {
        let library = sample_library();
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Title)),
            [
                "broken.mp3",
                "Glasshouse.flac",
                "Low Tide.aiff",
                "saffron.mp3",
                "Undertow.wav",
                "waiting.m4a"
            ]
        );
    }

    #[test]
    fn sorts_keys_around_the_camelot_wheel_with_unknown_keys_last() {
        let library = sample_library();
        // A minor is 8A, C major is 8B, E minor is 9A.
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Key)),
            [
                "Low Tide.aiff",
                "Glasshouse.flac",
                "saffron.mp3",
                "Undertow.wav",
                "broken.mp3",
                "waiting.m4a"
            ]
        );
        assert_eq!(
            visible(&library, "", descending(SortColumn::Key)),
            [
                "saffron.mp3",
                "Glasshouse.flac",
                "Low Tide.aiff",
                "Undertow.wav",
                "broken.mp3",
                "waiting.m4a"
            ]
        );
    }

    #[test]
    fn sorts_tempo_and_duration_numerically() {
        let library = sample_library();
        assert_eq!(
            visible(&library, "", descending(SortColumn::Bpm))[..3],
            ["Glasshouse.flac", "Low Tide.aiff", "saffron.mp3"]
        );
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Duration))[..4],
            [
                "Glasshouse.flac",
                "Undertow.wav",
                "Low Tide.aiff",
                "saffron.mp3"
            ]
        );
    }

    #[test]
    fn sorts_energy_numerically_with_unrated_tracks_last() {
        let mut library = Library::default();
        let rated = [
            ("calm.mp3", Some(2)),
            ("peak.mp3", Some(10)),
            ("silent.mp3", None),
            ("warm.mp3", Some(6)),
        ];
        for (name, energy) in rated {
            let path = PathBuf::from(format!("/music/{name}"));
            library.add_files(vec![path.clone()]);
            library.record_outcome(
                &path,
                Ok(TrackAnalysis {
                    energy,
                    tuning_cents: None,
                    key_runner_up: None,
                    key_score_margin: None,
                    key_source: None,
                    loudness_range_lu: None,
                    pitch_class_profile: None,
                    tempo_estimate: None,
                    tempo_score_margin: None,
                    tempo_octave_evidence: None,
                    beat_grid: None,
                    cues: Vec::new(),
                    key_timeline: Vec::new(),
                    quality: None,
                    ..analysis(None, None, 300.0)
                }),
            );
        }
        library.add_files(vec![PathBuf::from("/music/pending.mp3")]);

        assert_eq!(library.tracks()[1].energy(), Some(10));
        assert_eq!(library.tracks()[2].energy(), None);
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Energy)),
            [
                "calm.mp3",
                "warm.mp3",
                "peak.mp3",
                "silent.mp3",
                "pending.mp3"
            ]
        );
        assert_eq!(
            visible(&library, "", descending(SortColumn::Energy)),
            [
                "peak.mp3",
                "warm.mp3",
                "calm.mp3",
                "silent.mp3",
                "pending.mp3"
            ]
        );
    }

    #[test]
    fn a_missing_value_is_a_dash_only_once_the_track_is_analyzed() {
        let mut library = sample_library();
        library.record_outcome(
            Path::new("/music/house/Low Tide.aiff"),
            Ok(TrackAnalysis {
                energy: Some(7),
                tuning_cents: None,
                key_runner_up: None,
                key_score_margin: None,
                key_source: None,
                loudness_range_lu: None,
                pitch_class_profile: None,
                tempo_estimate: None,
                tempo_score_margin: None,
                tempo_octave_evidence: None,
                beat_grid: None,
                cues: Vec::new(),
                key_timeline: Vec::new(),
                quality: None,
                ..analysis(Some("A minor"), Some(124.0), 408.0)
            }),
        );
        let energy_cell = |name: &str| {
            let track = library
                .tracks()
                .iter()
                .find(|track| track.file_name == name)
                .unwrap();
            track.value_or_dash(track.energy().map(|energy| energy.to_string()))
        };
        assert_eq!(energy_cell("Low Tide.aiff").as_deref(), Some("7"));
        assert_eq!(energy_cell("saffron.mp3").as_deref(), Some("\u{2013}"));
        assert_eq!(energy_cell("broken.mp3"), None);
        assert_eq!(energy_cell("waiting.m4a"), None);
    }

    #[test]
    fn sorts_folders_without_regard_to_letter_case() {
        let mut library = Library::default();
        library.add_files(
            [
                "/music/techno/b.mp3",
                "/music/House/a.mp3",
                "/music/ambient/c.mp3",
            ]
            .map(PathBuf::from)
            .to_vec(),
        );
        assert_eq!(
            visible(&library, "", ascending(SortColumn::Folder)),
            ["c.mp3", "a.mp3", "b.mp3"]
        );
        assert_eq!(
            visible(&library, "", descending(SortColumn::Folder)),
            ["b.mp3", "a.mp3", "c.mp3"]
        );
    }

    #[test]
    fn clicking_a_header_sorts_ascending_then_reverses() {
        let first = SortOrder::after_click(None, SortColumn::Bpm);
        assert_eq!(ascending(SortColumn::Bpm), Some(first));
        let second = SortOrder::after_click(Some(first), SortColumn::Bpm);
        assert_eq!(descending(SortColumn::Bpm), Some(second));
        let other_column = SortOrder::after_click(Some(second), SortColumn::Key);
        assert_eq!(ascending(SortColumn::Key), Some(other_column));
    }

    #[test]
    fn search_matches_part_of_the_file_name_in_any_case() {
        let library = sample_library();
        assert_eq!(visible(&library, "TIDE", None), ["Low Tide.aiff"]);
        assert_eq!(visible(&library, "  low   tide ", None), ["Low Tide.aiff"]);
        assert_eq!(
            visible(&library, ".mp3", None),
            ["saffron.mp3", "broken.mp3"]
        );
    }

    #[test]
    fn search_matches_a_whole_key_code() {
        let library = sample_library();
        assert_eq!(visible(&library, "8a", None), ["Low Tide.aiff"]);
        assert_eq!(visible(&library, "8B", None), ["Glasshouse.flac"]);
        assert!(visible(&library, "8", None).is_empty());
    }

    #[test]
    fn search_matches_the_start_of_the_tempo() {
        let library = sample_library();
        assert_eq!(
            visible(&library, "124", None),
            ["Low Tide.aiff", "Glasshouse.flac"]
        );
        assert_eq!(visible(&library, "124.5", None), ["Glasshouse.flac"]);
        assert_eq!(visible(&library, "122 saff", None), ["saffron.mp3"]);
    }

    #[test]
    fn filters_by_folder_and_by_failure() {
        let mut library = sample_library();
        library.add_folder(PathBuf::from("/music/house"));
        assert!(!library.add_folder(PathBuf::from("/music/house")));
        let no_column = FolderColumn::default();
        let in_folder = library.visible_tracks(
            LibraryFilter::AllTracks,
            Some(Path::new("/music/house")),
            "",
            &TrackFilters::default(),
            None,
            &no_column,
        );
        assert_eq!(
            names(&library, &in_folder),
            ["Low Tide.aiff", "saffron.mp3"]
        );
        let needing_review = library.visible_tracks(
            LibraryFilter::NeedsReview,
            None,
            "",
            &TrackFilters::default(),
            None,
            &no_column,
        );
        assert_eq!(names(&library, &needing_review), ["broken.mp3"]);
        let needing_review_in_house = library.visible_tracks(
            LibraryFilter::NeedsReview,
            Some(Path::new("/music/house")),
            "",
            &TrackFilters::default(),
            None,
            &no_column,
        );
        assert!(needing_review_in_house.is_empty());
        let searched_in_techno = library.visible_tracks(
            LibraryFilter::AllTracks,
            Some(Path::new("/music/techno")),
            "glass",
            &TrackFilters::default(),
            None,
            &no_column,
        );
        assert_eq!(names(&library, &searched_in_techno), ["Glasshouse.flac"]);
    }

    /// A library of `count` analyzed tracks in one folder.
    fn analyzed_library(count: u32) -> Library {
        let mut library = Library::default();
        library.add_files(
            (0..count)
                .map(|number| PathBuf::from(format!("/music/set/track {number:05}.flac")))
                .collect(),
        );
        for number in 0..count {
            let key = Key::new((number % 12) as u8, euphoria_core::Mode::Minor);
            library.record_outcome(
                Path::new(&format!("/music/set/track {number:05}.flac")),
                Ok(TrackAnalysis {
                    duration_seconds: 200.0 + (number % 240) as f32,
                    key: Some(key),
                    bpm: Some(90.0 + (number % 80) as f32),
                    energy: Some((number % 10) as u8 + 1),
                    tuning_cents: None,
                    key_runner_up: None,
                    key_score_margin: None,
                    key_source: None,
                    loudness_range_lu: None,
                    pitch_class_profile: None,
                    tempo_estimate: None,
                    tempo_score_margin: None,
                    tempo_octave_evidence: None,
                    beat_grid: None,
                    cues: Vec::new(),
                    key_timeline: Vec::new(),
                    quality: None,
                }),
            );
        }
        library
    }

    /// The shortest of three runs of filtering and sorting `library` by key,
    /// so that a moment the test machine spends on other work does not count.
    fn shortest_sort_time(library: &Library) -> Duration {
        (0..3)
            .map(|_| {
                let started = std::time::Instant::now();
                let shown = library.visible_tracks(
                    LibraryFilter::AllTracks,
                    None,
                    "track",
                    &TrackFilters::default(),
                    descending(SortColumn::Key),
                    &FolderColumn::default(),
                );
                let elapsed = started.elapsed();
                assert_eq!(shown.len(), library.tracks().len());
                elapsed
            })
            .min()
            .unwrap_or_default()
    }

    #[test]
    fn ten_thousand_tracks_filter_and_sort_quickly() {
        let library = analyzed_library(10_000);

        let elapsed = shortest_sort_time(&library);

        // On an M5 the shortest of three runs takes 20 to 300 ms with the
        // other tests running, the longest when every core is busy. The
        // bound is ten times that, so only a far slower filter or sort,
        // such as one that allocates in every comparison, fails it.
        assert!(
            elapsed < Duration::from_secs(3),
            "10,000 tracks took {elapsed:?}"
        );
    }

    #[test]
    fn a_user_cue_past_the_end_is_hidden_once_the_track_is_analyzed() {
        let mut library = Library::default();
        let path = Path::new("/music/techno/Undertow.wav");
        let cues = vec![
            Cue {
                seconds: 12.0,
                name: "Intro".to_string(),
                hot_cue: Some(euphoria_core::HotCue::from_letter('A').unwrap()),
                energy: None,
            },
            Cue {
                seconds: 999.0,
                name: "Past the end".to_string(),
                hot_cue: None,
                energy: None,
            },
        ];

        // Without an analysis the length is unknown and every cue of the
        // set is shown.
        library.add_files(vec![path.to_path_buf()]);
        library.set_edited_cues(path, Some(cues.clone()));
        let track = library.track_by_path(path).unwrap();
        assert_eq!(track.cues().cues, cues);

        // The analysis records the length, and the cue past the end of the
        // 370 s track is left out, the same rule as TrackCues::of.
        library.record_outcome(path, Ok(analysis(None, None, 370.0)));
        let shown = library.track_by_path(path).unwrap().cues().cues;
        assert_eq!(shown, cues[..1].to_vec());
        assert_eq!(
            library.track_by_path(path).unwrap().cue_count(),
            Some(shown.len())
        );
    }

    #[test]
    fn sorting_by_genre_is_case_insensitive_and_puts_empty_genres_last() {
        let mut library = Library::default();
        let paths = ["/music/a.mp3", "/music/b.mp3", "/music/c.mp3"];
        library.add_files(paths.map(PathBuf::from).to_vec());
        library.set_names(
            Path::new("/music/a.mp3"),
            TrackName {
                genre: Some("techno".to_string()),
                ..TrackName::default()
            },
        );
        library.set_names(
            Path::new("/music/b.mp3"),
            TrackName {
                genre: Some("Afro House".to_string()),
                ..TrackName::default()
            },
        );
        let sorted = visible(&library, "", ascending(SortColumn::Genre));
        assert_eq!(
            sorted[..2],
            ["b.mp3", "a.mp3"],
            "afro house sorts before techno"
        );
        assert_eq!(sorted[2], "c.mp3", "no genre is last");
    }

    #[test]
    fn sorting_by_year_is_numeric_and_puts_missing_years_last() {
        let mut library = Library::default();
        let paths = ["/music/a.mp3", "/music/b.mp3", "/music/c.mp3"];
        library.add_files(paths.map(PathBuf::from).to_vec());
        for (path, year) in [
            ("/music/a.mp3", Some(2005_u16)),
            ("/music/b.mp3", Some(999)),
            ("/music/c.mp3", None),
        ] {
            library.set_names(
                Path::new(path),
                TrackName {
                    year,
                    ..TrackName::default()
                },
            );
        }
        let sorted = visible(&library, "", ascending(SortColumn::Year));
        assert_eq!(sorted, ["b.mp3", "a.mp3", "c.mp3"], "999 sorts before 2005");
    }

    #[test]
    fn search_matches_the_genre_the_album_and_the_label() {
        let mut library = sample_library();
        library.set_names(
            Path::new("/music/techno/Glasshouse.flac"),
            TrackName {
                album: Some("Harbour Lights".to_string()),
                label: Some("Night Waves".to_string()),
                genre: Some("Melodic Techno".to_string()),
                ..TrackName::default()
            },
        );
        assert_eq!(visible(&library, "night waves", None), ["Glasshouse.flac"]);
        assert_eq!(visible(&library, "harbour", None), ["Glasshouse.flac"]);
        assert_eq!(visible(&library, "melodic", None), ["Glasshouse.flac"]);
    }

    #[test]
    fn recently_added_lists_only_the_tracks_added_in_the_last_30_days_newest_first() {
        let mut library = Library::default();
        let paths = ["/music/fresh.mp3", "/music/old.mp3"];
        library.add_files(paths.map(PathBuf::from).to_vec());
        let fresh = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        let older = SystemTime::now() - Duration::from_secs(45 * 24 * 60 * 60);
        assert_eq!(
            library.counts().recently_added,
            0,
            "an unknown time is not recent"
        );
        assert_eq!(
            library.set_added_times(&HashMap::from([
                (PathBuf::from("/music/fresh.mp3"), fresh),
                (PathBuf::from("/music/old.mp3"), older),
            ])),
            2
        );
        assert_eq!(library.counts().recently_added, 1);
        let recent = library.visible_tracks(
            LibraryFilter::RecentlyAdded,
            None,
            "",
            &TrackFilters::default(),
            None,
            &FolderColumn::default(),
        );
        assert_eq!(names(&library, &recent), ["fresh.mp3"]);
        let newest_first = library.visible_tracks(
            LibraryFilter::AllTracks,
            None,
            "",
            &TrackFilters::default(),
            descending(SortColumn::Added),
            &FolderColumn::default(),
        );
        assert_eq!(names(&library, &newest_first), ["fresh.mp3", "old.mp3"]);
        let first_click = SortOrder::after_click(None, SortColumn::Added);
        assert!(first_click.descending, "the first click is newest first");
    }
}
