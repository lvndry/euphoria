// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Harmonic mixing: how two keys relate on the Camelot wheel, which tracks
//! mix into a given one, which to play next, which layer over it as a
//! mashup, and sets ordered along an energy curve.

mod mashup;
mod mashup_lineup;
mod mix;
mod next;
mod relation;
pub mod set;
pub mod transition;
pub mod words;

pub use mashup::{
    DEFAULT_MASHUP_TEMPO_PERCENT, DEFAULT_MAX_KEY_SHIFT, INSTRUMENTAL_ONLY, IdeaShift, KeyFit,
    Layering, MashupMatch, MashupOptions, MashupReason, MashupTrack, STEM_BAND_EDGES_HZ,
    STEM_BANDS, Side, StemPairing, StemPart, StemPresence, StemProfile, VOCALS_ONLY, genre_fits,
    mashups_for, next_idea_seed, pair_parts, shuffle_ideas,
};
pub use mashup_lineup::{
    BarState, LINEUP_PHRASE_BARS, Lineup, MAX_LINEUP_BARS, clash_timeline, lineup_line,
    mashup_lineups,
};
pub use mix::{
    BpmRange, DEFAULT_MAX_TEMPO_DIFFERENCE_PERCENT, EnergyRange, MixMatch, MixOptions, MixTrack,
    TempoFit, TempoScaling, TrackFeatures, mixes_into,
};
pub use next::{
    EnergyDirection, MatchScore, next_tracks, next_tracks_favoring, next_tracks_scored,
};
pub use relation::Relation;
pub use set::{
    CurvePreset, Deviation, EnergyCurve, LeftOut, MissingFeature, Pin, PinPosition, PlannedTrack,
    SetError, SetOptions, SetPlan, SetTrack, Transition, build_set, evaluate_set,
};
pub use words::{TempoMove, Tone, energy_move, energy_move_hint};
