// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Product logic for Euphoria: decoding, key and tempo detection, energy
//! rating, harmony.
//! This crate has no user interface and prints nothing.

/// Analyzing files and batches of files.
pub mod analysis;
/// The artists an artist tag names, and how they are shown.
pub mod artists;
/// The cover art of a track: embedded in its tags, or an image beside it.
pub mod artwork;
/// Decoding audio files to mono samples.
pub mod audio;
pub mod audio_budget;
/// Decoding audio files a little at a time, for playback.
pub mod audio_stream;
/// Remembering analyses between runs.
pub mod cache;
/// How far to trust a detected key or tempo.
pub mod confidence;
/// Keys and tempos set by the user.
pub mod correction;
/// The colours cues get in DJ programs.
pub mod cue_colours;
/// Key and tempo detectors.
pub mod detect;
/// Energy rating from 1 to 10 and the features behind it.
pub mod energy;
/// The error type returned by the library.
pub mod error;
/// Writing analysis results in the formats of other DJ software.
pub mod export;
/// Starred tracks and marked transitions, kept with the playlists.
pub mod favorites;
/// A light audio fingerprint that recognises which track of a library is
/// playing, and where in it.
pub mod fingerprint;
/// Key relations, ranking of the tracks that mix into another, and sets
/// ordered along an energy curve.
pub mod harmony;
/// Musical keys, Camelot and Open Key notation.
pub mod key;
pub mod key_source;
/// Finding audio files in folders.
pub mod library;
/// Reading the key, tempo and energy of the audio the computer is playing.
pub mod live;
/// Transitions the user placed by hand, which planning a mix keeps.
pub mod locked_transitions;
#[cfg(feature = "pitch-shift")]
pub mod mashup;
/// How strongly each of the 12 notes sounds in a track.
pub mod pitch_classes;
/// The energy and stem levels the transition planner reads.
pub mod plan_signals;
/// Playlists the user builds, kept by the content of their files.
pub mod playlists;
/// Preparing tracks for a club system: loudness, true peak and tuning.
#[cfg(feature = "pitch-shift")]
pub mod prepare;
/// How good a file sounds for DJ use: codec, bit rate, cutoff, clipping.
pub mod quality;
/// The beat grid a DJ fixed in rekordbox, read from the collection XML.
pub mod rekordbox_grid;
/// Linking a track whose file went missing to where the file is now.
pub mod relink;
/// Why a track is worth checking by ear.
pub mod review;
#[cfg(feature = "pitch-shift")]
pub mod set_render;
/// Where a track tends to sit in a set: warm-up, build or peak, from its
/// tempo and loudness compared with the rest of the library.
pub mod set_stage;
/// Changing the key of a track by shifting its pitch.
#[cfg(feature = "pitch-shift")]
pub mod shift;
#[cfg(feature = "pitch-shift")]
mod signalsmith;
/// Separating tracks into vocals, drums, bass and the rest.
#[cfg(feature = "stems")]
pub mod stems;
/// The key a file's tags carry, compared with the detected key.
pub mod tag_key;
/// Reading audio file tags and writing analysis results into them, with a
/// preview before and an undo after.
pub mod tags;
/// The range of tempos a track is reported at.
pub mod tempo_range;
/// The cues of a track: those analysis placed, or the user's.
pub mod track_cues;
/// Filtering tracks by tempo, energy and sound quality.
pub mod track_filter;
/// Loops a user saved on a track.
pub mod track_loops;
/// Reading the title, artist and key stored in audio files.
pub mod track_name;

pub use analysis::{
    ANALYZER_VERSION, AnalysisObserver, AnalysisStage, FileResult, Progress, TrackAnalysis,
    Unobserved, analyze_file, analyze_file_observed, analyze_files, analyze_files_observed,
    analyzer_version,
};
pub use artists::{artist_names, shown_artist};
pub use audio::{
    AudioBuffer, DecodeDamage, MAXIMUM_SAMPLE_RATE, MINIMUM_SAMPLE_RATE, SEVERE_LOST_SHARE,
    declared_duration_seconds, decode_mono,
};
pub use audio_budget::{
    AudioBudget, AudioPermit, DEFAULT_AUDIO_BUDGET_MINUTES, global_audio_budget,
    set_audio_budget_minutes,
};
pub use audio_stream::AudioStream;
pub use cache::{
    Cache, CachePolicy, CachedAnalysis, CachedAnalyzer, CachedBatch, ContentHash,
    DATA_DIRECTORY_VARIABLE, DetectedValues, LibraryFingerprints, StoredCorrection,
    analyze_files_cached, analyze_files_cached_observed, clear_cache, default_cache_path,
};
pub use confidence::Confidence;
pub use correction::{Correction, GridCorrection};
pub use cue_colours::{
    CueColours, ENERGY_COLOUR_STEPS, ENERGY_CUE_COLOURS, energy_cue_colour, energy_step,
};
pub use detect::{BeatGrid, CueSection, KeySection, MAXIMUM_CUES, OctaveEvidence, SectionCue};
pub use energy::{
    ENERGY_CURVE_HOP_SECONDS, ENERGY_CURVE_WINDOW_SECONDS, ENERGY_MAXIMUM_SAMPLE_RATE,
    ENERGY_MINIMUM_SAMPLE_RATE, ENERGY_MODEL, ENERGY_MODEL_VERSION, EnergyCurvePoint,
    EnergyFeatures, EnergyModel, EnergyRating, FeatureAnchor, SectionEnergy, energy_curve,
    energy_features, rate_energy, rate_features, rate_sections,
};
pub use error::{DecodeFailure, ErrorSource, EuphoriaError, ExportProblem};
pub use export::{
    AssembledLibrary, CORRECTIONS_SCHEMA_VERSION, ExportContents, M3uTrack, PathInclusion,
    PlaylistLayout, SkippedTrack, UnreadTags, assemble_library, assemble_library_with,
    playlist_count, playlists_from_folders, render_corrections_jsonl, render_m3u8,
    write_corrections_file, write_m3u8_file,
};
pub use favorites::{FavoriteMashup, FavoriteTransition, SavedDeck, StoredFavorites};
pub use harmony::{
    CurvePreset, Deviation, EnergyCurve, LeftOut, MissingFeature, MixMatch, MixOptions, MixTrack,
    Pin, PinPosition, PlannedTrack, Relation, SetError, SetOptions, SetPlan, SetTrack, TempoFit,
    TempoScaling, TrackFeatures, Transition, build_set, evaluate_set, mixes_into,
};
pub use key::{Key, Mode};
pub use key_source::KeySource;
pub use library::{
    AudioScan, SEARCHED_PATH_LIMIT, SUPPORTED_EXTENSIONS, ScanWarning, SkippedExtension,
    UNSUPPORTED_AUDIO_EXTENSIONS, find_audio_files, home_folder, is_supported_audio_file,
    scan_audio_files, scan_audio_files_counting, search_description, search_description_parts,
    with_home_as_tilde,
};
pub use locked_transitions::{BlendBars, LockedTransition, locked_blend};
pub use pitch_classes::{PITCH_CLASS_COUNT, note_names, notes_in_key, pitch_class_profile};
pub use playlists::{
    EntryCheck, EntryLocation, PlaylistEntry, PlaylistStore, StoredPlaylist,
    default_playlists_path, locate_entry, locate_moved_files,
};
pub use relink::{RelinkMatch, check_relink, find_in_folder};
pub use review::{ReviewReason, failed_reason, is_reviewed, review_reasons};
pub use set_stage::{
    LibraryDistribution, SetStage, StageFeatures, StagePercentiles, stage_of, stage_percentiles,
    stage_score,
};
pub use tag_key::{KeyDifference, TagKey, TagKeyAgreement};
pub use tempo_range::TempoRange;
pub use track_cues::{Cue, CueOrigin, HotCue, TrackCues, check_cues};
pub use track_filter::{FilterableTrack, QualityChoice, TrackFilters, TypedTrackFilters};
pub use track_loops::{MAXIMUM_SAVED_LOOPS, SavedLoop, check_loops, loops_within};
pub use track_name::{TrackName, read_track_name};
