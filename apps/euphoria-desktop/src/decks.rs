// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Two decks to prepare a set: a track on each, played, paused and moved
//! through, with deck B's tempo following deck A's and aligned to A's
//! beat grid, a volume for each and a crossfader, and the tracks that would
//! mix best after the one on deck A, for the energy going up, staying or
//! going down.

use std::f32::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use euphoria_core::harmony::transition::TrackLanes;
use euphoria_core::harmony::{
    BpmRange, EnergyDirection, EnergyRange, Lineup, MashupOptions, MatchScore, MixOptions,
    Relation, Side, StemPairing,
};
use euphoria_core::stems::StemFiles;
use euphoria_core::{SectionCue, TrackAnalysis};
use gpui::{Context, Task};

use crate::app::EuphoriaApp;
use crate::deck_audio::{
    DeckCommand, DeckId, DeckLink, GridTiming, deck_mix, matching_rate, prepare_track,
};
use crate::library::Track;
use crate::mashup::{DeckSetup, MashupIdea, StemLibrary};
use crate::next_rail::EnergyChoice;
use crate::playback::{OpenRequest, PlaybackProblem, StemMix, Voice};
use crate::playlists::PlaylistId;
use crate::suggestion_hints::{FilterHint, ListQuery};
use crate::views::waveform::SeenBounds;

/// How hard the decks work: the share of one core each deck takes, and the
/// frames the decoders could not fill in time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LoadReadout {
    pub(crate) a_percent: f64,
    pub(crate) b_percent: f64,
    pub(crate) dropped_frames: u64,
}

impl LoadReadout {
    pub(crate) fn has_dropped_frames(&self) -> bool {
        self.dropped_frames > 0
    }

    pub(crate) fn details(&self) -> String {
        let load = format!(
            "A {:.1}%, B {:.1}% of a core",
            self.a_percent, self.b_percent
        );
        match self.dropped_frames {
            0 => load,
            1 => format!("{load}; 1 sample of sound was not ready in time"),
            frames => format!("{load}; {frames} samples of sound were not ready in time"),
        }
    }

    /// The warning shown when the sound could not keep up, in words a DJ
    /// reads at a glance; the sample count is in `details`.
    pub(crate) fn dropped_text(&self) -> String {
        "Sound skipped: the computer was busy".to_string()
    }
}

/// How many tracks the suggestions list.
const SUGGESTION_LIMIT: usize = 40;

/// How often the decks are drawn again while one plays.
const DECK_REFRESH: Duration = Duration::from_millis(40);

/// What is on one deck.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeckView {
    /// Index of the track in the library.
    pub(crate) track_index: Option<usize>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) grid: Option<GridTiming>,
    /// The track's tempo, from its grid when it has one.
    pub(crate) bpm: Option<f64>,
    pub(crate) cues: Vec<SectionCue>,
    pub(crate) duration_seconds: Option<f64>,
    /// Played at this many times its own speed.
    pub(crate) rate: f64,
    pub(crate) keylock: bool,
    /// The deck's fader, 0 to 1.
    pub(crate) volume: f32,
    /// True while the window asked the deck to play.
    pub(crate) playing: bool,
    /// The replacement source is still being opened. Transport must wait.
    pub(crate) loading: bool,
    /// True when sync asks for a tempo the deck cannot play: it plays the
    /// nearest it can.
    pub(crate) tempo_out_of_reach: bool,
    /// The bars the deck was asked to loop, until it is asked to leave.
    pub(crate) loop_bars: Option<u32>,
    /// Why the track could not be loaded, when it could not.
    pub(crate) problem: Option<String>,
    /// Semitones the deck's pitch is shifted by.
    pub(crate) shift_semitones: i8,
    /// The stems of the track, when it has been separated.
    pub(crate) stem_files: Option<StemFiles>,
    /// True while the deck plays the track's stems in place of the track.
    pub(crate) use_stems: bool,
    /// The level of each stem, in the order of `Stem::ALL`, from 0 to 1.
    pub(crate) stem_levels: [f32; 4],
    /// The stem levels, shared with the sound.
    pub(crate) stem_mix: Arc<StemMix>,
}

impl DeckView {
    fn empty() -> Self {
        Self {
            rate: 1.0,
            keylock: true,
            volume: 1.0,
            stem_levels: [1.0; 4],
            ..Self::default()
        }
    }

    fn refresh_track(&mut self, track: &Track) {
        let analysis = track.analysis();
        self.grid = analysis.and_then(|analysis| grid_of(track, analysis));
        self.bpm = self
            .grid
            .map(|grid| grid.bpm)
            .or_else(|| track.bpm().map(f64::from));
        self.cues = analysis
            .filter(|_| self.grid.is_some())
            .map(|analysis| analysis.cues.clone())
            .unwrap_or_default();
        if let Some(analysis) = analysis {
            self.duration_seconds = Some(f64::from(analysis.duration_seconds));
        }
    }

    /// The tempo heard: the track's own times its speed.
    pub(crate) fn heard_bpm(&self) -> Option<f64> {
        self.bpm.map(|bpm| bpm * self.rate)
    }
}

/// Which tracks the suggestions come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SuggestionScope {
    /// Every track in the library.
    #[default]
    Library,
    /// The tracks the table shows: the folder or playlist on show,
    /// filtered by the search.
    Shown,
    /// The starred tracks.
    Favorites,
    /// The tracks of a playlist.
    Playlist(PlaylistId),
}

/// The pool the suggestions are chosen from, set above the suggestions.
/// `None` fields leave the pool open, as the defaults do.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct SuggestionFilter {
    /// The furthest the candidate's tempo may be from deck A's, in percent.
    /// `None` keeps the core's window.
    pub(crate) tempo_window_percent: Option<f32>,
    /// The key relations that count. `None` keeps the core's defaults.
    pub(crate) relations: Option<Vec<Relation>>,
    /// The lowest energy a candidate may have, on the 1 to 10 scale.
    pub(crate) energy_min: Option<f32>,
    /// The highest energy a candidate may have.
    pub(crate) energy_max: Option<f32>,
    /// The slowest tempo a candidate may have, in beats per minute.
    pub(crate) bpm_min: Option<f32>,
    /// The fastest tempo a candidate may have.
    pub(crate) bpm_max: Option<f32>,
    /// Text the candidate's genre must contain, in any case.
    pub(crate) genre: Option<String>,
}

impl SuggestionFilter {
    /// The energy of the candidates, when both ends are set.
    pub(crate) fn energy_range(&self) -> Option<EnergyRange> {
        EnergyRange::new(self.energy_min?, self.energy_max?)
    }

    /// The tempo of the candidates, when both ends are set.
    pub(crate) fn bpm_range(&self) -> Option<BpmRange> {
        BpmRange::new(self.bpm_min?, self.bpm_max?)
    }

    /// The key relations that count, or `defaults` when none were chosen.
    pub(crate) fn relations_or(&self, defaults: &[Relation]) -> Vec<Relation> {
        self.relations.clone().unwrap_or_else(|| defaults.to_vec())
    }

    /// Counts `relation` when it is not counted, and stops counting it when
    /// it is, starting from `defaults` when none were chosen. The last
    /// relation counted stays, so the suggestions never go empty for want
    /// of a key move.
    pub(crate) fn toggle_relation(&mut self, relation: Relation, defaults: &[Relation]) {
        let mut relations = self.relations_or(defaults);
        if let Some(position) = relations.iter().position(|counted| *counted == relation) {
            if relations.len() == 1 {
                return;
            }
            relations.remove(position);
        } else {
            relations.push(relation);
            relations.sort();
        }
        self.relations = Some(relations);
    }

    /// True when the candidate's `genre` contains the filter's genre,
    /// ignoring case. A candidate without a genre is out of a pool narrowed
    /// by one.
    pub(crate) fn genre_fits(&self, genre: Option<&str>) -> bool {
        euphoria_core::harmony::genre_fits(self.genre.as_deref(), genre)
    }

    /// This filter with the fields of `typed` in place of its own, and the
    /// first problem met reading them. A field that does not read, or a
    /// range with one end missing, leaves that part of the pool open.
    pub(crate) fn with_typed(&self, typed: &TypedFilter) -> (SuggestionFilter, Option<String>) {
        let mut problems = Vec::new();
        let tempo_window_percent = match number(&typed.tempo_window) {
            Typed::Empty => None,
            Typed::Number(percent) if percent > 0.0 => Some(percent),
            Typed::Number(_) | Typed::Unreadable => {
                problems.push("The tempo window is a number of percent above zero.");
                None
            }
        };
        let (bpm_min, bpm_max) = typed_range(
            &typed.bpm_from,
            &typed.bpm_to,
            |slowest, fastest| 0.0 < slowest && slowest <= fastest,
            "The tempo range is two tempos in beats per minute, slowest first.",
            &mut problems,
        );
        let (energy_min, energy_max) = typed_range(
            &typed.energy_from,
            &typed.energy_to,
            |lowest, highest| 1.0 <= lowest && lowest <= highest && highest <= 10.0,
            "The energy range is two numbers from 1 to 10, lowest first.",
            &mut problems,
        );
        let genre = Some(typed.genre.trim())
            .filter(|genre| !genre.is_empty())
            .map(str::to_string);
        let filter = SuggestionFilter {
            tempo_window_percent,
            bpm_min,
            bpm_max,
            energy_min,
            energy_max,
            genre,
            relations: self.relations.clone(),
        };
        (filter, problems.first().map(|problem| problem.to_string()))
    }

    /// The parts of the pool that are narrowed, each in a few words, for
    /// saying why a list is short. Empty when the filter is open.
    pub(crate) fn narrowing(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(relations) = &self.relations {
            let labels: Vec<&str> = relations.iter().map(Relation::label).collect();
            parts.push(format!("key moves {}", labels.join(", ")));
        }
        if let Some(percent) = self.tempo_window_percent {
            parts.push(format!("tempo window {percent} percent"));
        }
        if let Some(range) = self.bpm_min.zip(self.bpm_max) {
            parts.push(format!("tempo {} to {} BPM", range.0, range.1));
        }
        if let Some(range) = self.energy_min.zip(self.energy_max) {
            parts.push(format!("energy {} to {}", range.0, range.1));
        }
        if let Some(genre) = self
            .genre
            .as_deref()
            .map(str::trim)
            .filter(|genre| !genre.is_empty())
        {
            parts.push(format!("genre {genre}"));
        }
        parts
    }

    /// The options for the next track suggestions.
    pub(crate) fn mix_options(&self) -> MixOptions {
        let defaults = MixOptions::default();
        MixOptions {
            allow_half_and_double_tempo: true,
            max_tempo_difference_percent: self
                .tempo_window_percent
                .unwrap_or(defaults.max_tempo_difference_percent),
            relations: self.relations_or(&defaults.relations),
            bpm_range: self.bpm_range(),
            energy_range: self.energy_range(),
        }
    }

    /// The options for the mashup ideas.
    pub(crate) fn mashup_options(&self) -> MashupOptions {
        let defaults = MashupOptions::default();
        MashupOptions {
            max_tempo_difference_percent: self
                .tempo_window_percent
                .unwrap_or(defaults.max_tempo_difference_percent),
            relations: self.relations_or(&defaults.relations),
            bpm_range: self.bpm_range(),
            energy_range: self.energy_range(),
            ..defaults
        }
    }
}

/// The pool fields as typed above the suggestions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TypedFilter {
    pub(crate) tempo_window: String,
    pub(crate) bpm_from: String,
    pub(crate) bpm_to: String,
    pub(crate) energy_from: String,
    pub(crate) energy_to: String,
    pub(crate) genre: String,
}

enum Typed {
    Empty,
    Number(f32),
    Unreadable,
}

fn number(text: &str) -> Typed {
    let text = text.trim();
    if text.is_empty() {
        return Typed::Empty;
    }
    let normalized = if text.matches(',').count() == 1 && !text.contains('.') {
        text.replace(',', ".")
    } else {
        text.to_string()
    };
    match normalized.parse::<f32>() {
        Ok(value) if value.is_finite() => Typed::Number(value),
        _ => Typed::Unreadable,
    }
}

fn typed_range(
    from: &str,
    to: &str,
    is_range: impl Fn(f32, f32) -> bool,
    problem: &'static str,
    problems: &mut Vec<&'static str>,
) -> (Option<f32>, Option<f32>) {
    match (number(from), number(to)) {
        (Typed::Empty, Typed::Empty) => (None, None),
        (Typed::Number(low), Typed::Number(high)) if is_range(low, high) => (Some(low), Some(high)),
        (Typed::Empty, _) | (_, Typed::Empty) => {
            problems.push("Type both ends of a range, or leave both empty.");
            (None, None)
        }
        _ => {
            problems.push(problem);
            (None, None)
        }
    }
}

/// What the list under the decks suggests for deck B.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DeckMode {
    /// Tracks to play after deck A's.
    #[default]
    NextTrack,
    /// Tracks to layer over deck A's.
    Mashup,
}

/// A track that would mix well after the one on deck A.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NextTrack {
    pub(crate) track_index: usize,
    pub(crate) relation: Relation,
    pub(crate) tempo_difference_percent: Option<f32>,
    pub(crate) energy_difference: Option<f32>,
    /// True when the user marked the transition from deck A into it.
    pub(crate) is_favorite: bool,
    /// How the ranking scored it: the fit and, in a tooltip, every part.
    pub(crate) score: MatchScore,
}

/// The decks, their mixer and the suggestions.
pub(crate) struct Decks {
    /// True while the decks are on screen.
    pub(crate) is_open: bool,
    link: Option<DeckLink>,
    /// Dropping this stops the sound of the decks.
    voice: Option<Box<dyn Voice>>,
    pub(crate) views: [DeckView; 2],
    /// From 0, deck A alone, to 1, deck B alone.
    pub(crate) crossfader: f32,
    /// True while deck B's tempo follows deck A's.
    pub(crate) sync: bool,
    pub(crate) direction: EnergyDirection,
    pub(crate) scope: SuggestionScope,
    /// The pool the suggestions are chosen from.
    pub(crate) filter: SuggestionFilter,
    /// Why the pool typed on the suggestions surface is not used, when it
    /// is not.
    pub(crate) filter_problem: Option<String>,
    pub(crate) suggestions: Vec<NextTrack>,
    /// The filter that hides the most tracks from a short suggestion list,
    /// named under it with a way to turn it off.
    pub(crate) suggestion_hint: Option<FilterHint>,
    /// The window of the plan of A into B the decks show, as an index into
    /// the plan's windows.
    pub(crate) plan_window: usize,
    /// Where the list of suggestions is scrolled.
    pub(crate) suggestions_scroll: gpui::ScrollHandle,
    /// Deck A's track and the suggestions in view whose plans were last
    /// asked for.
    pub(crate) requested_suggestion_plans: Option<(usize, Vec<usize>)>,
    pub(crate) mode: DeckMode,
    /// The tracks that layer over deck A's, best first.
    /// The deck the user last touched: the deck the deck keys act on.
    pub(crate) last_touched_deck: DeckId,
    pub(crate) ideas: Vec<MashupIdea>,
    /// The idea on deck B, as the arrows step through them.
    pub(crate) idea_index: Option<usize>,
    /// The seed the idea order was shuffled with, 0 for the ranked order.
    pub(crate) idea_seed: u64,
    /// Where the mashup on the two decks lines up, best first: where the
    /// vocals of the vocal track start over the other track.
    pub(crate) lineups: Vec<Lineup>,
    /// Which deck carries the vocal track of the lineups.
    pub(crate) lineup_side: Side,
    /// The lineup chosen, as an index into `lineups`.
    pub(crate) selected_lineup: Option<usize>,
    /// The lanes of the two mashup tracks the lineups were measured on,
    /// the instrumental first.
    pub(crate) lineup_lanes: Option<Arc<(TrackLanes, TrackLanes)>>,
    /// Counts lineup refreshes, so a measurement that finishes after the
    /// decks changed is dropped.
    pub(crate) lineup_generation: u64,
    /// The stems found in the cache, and how they sound.
    pub(crate) stem_library: StemLibrary,
    /// Which decks the user set to a part by hand, so the other deck
    /// follows only when it was not.
    pub(crate) pairing: StemPairing,
    /// Where each deck's stem faders were last drawn.
    pub(crate) stem_fader_bounds: [[SeenBounds; 4]; 2],
    /// Counts loads, so a file opened after another was asked for is
    /// dropped.
    load_generation: [u64; 2],
    /// While deck B's track is opening on deck A to take over from B.
    handoff: Option<Handoff>,
    is_refreshing: bool,
    waveform_tasks: [Option<Task<()>>; 2],
    /// Where each deck's waveform was last drawn, for turning a click into
    /// a position in its track.
    pub(crate) waveform_bounds: [SeenBounds; 2],
    /// Where each deck's fader and the crossfader were last drawn.
    pub(crate) fader_bounds: [SeenBounds; 2],
    pub(crate) crossfader_bounds: SeenBounds,
    #[cfg(test)]
    pub(crate) sent: std::cell::RefCell<Vec<SentCommand>>,
    #[cfg(test)]
    pub(crate) opened: std::cell::RefCell<Vec<(DeckId, f64)>>,
    #[cfg(test)]
    pub(crate) gains_set: std::cell::Cell<[f32; 2]>,
}

/// What a test sees of a command sent to the decks.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SentCommand {
    Load(DeckId),
    Play { deck: DeckId, quantized: bool },
    Pause(DeckId),
    Seek { deck: DeckId, seconds: f64 },
    SetRate { deck: DeckId, rate: f64 },
    Other,
}

impl Decks {
    /// The decks with the suggestions pool the settings named, instead of
    /// the open one.
    pub(crate) fn with_filter(filter: SuggestionFilter) -> Self {
        Self {
            filter,
            ..Self::default()
        }
    }

    /// The key relations the suggestions in the current mode count when
    /// none were chosen.
    pub(crate) fn default_relations(&self) -> Vec<Relation> {
        match self.mode {
            DeckMode::NextTrack => MixOptions::default().relations,
            DeckMode::Mashup => MashupOptions::default().relations,
        }
    }

    /// The key relations the suggestions in the current mode count.
    pub(crate) fn counted_relations(&self) -> Vec<Relation> {
        self.filter.relations_or(&self.default_relations())
    }
}

/// Deck B's track opening on deck A: the loads it belongs to, so a later
/// load on either deck calls it off.
#[derive(Debug, Clone, Copy)]
struct Handoff {
    a_generation: u64,
    b_generation: u64,
}

impl Default for Decks {
    fn default() -> Self {
        Self {
            is_open: false,
            link: None,
            voice: None,
            views: [DeckView::empty(), DeckView::empty()],
            crossfader: 0.5,
            sync: true,
            direction: EnergyDirection::Same,
            scope: SuggestionScope::Library,
            filter: SuggestionFilter::default(),
            filter_problem: None,
            suggestions: Vec::new(),
            suggestion_hint: None,
            plan_window: 0,
            suggestions_scroll: gpui::ScrollHandle::new(),
            requested_suggestion_plans: None,
            mode: DeckMode::NextTrack,
            last_touched_deck: DeckId::A,
            ideas: Vec::new(),
            idea_index: None,
            idea_seed: 0,
            lineups: Vec::new(),
            lineup_side: Side::Candidate,
            selected_lineup: None,
            lineup_lanes: None,
            lineup_generation: 0,
            stem_library: StemLibrary::default(),
            pairing: StemPairing::default(),
            stem_fader_bounds: Default::default(),
            load_generation: [0, 0],
            handoff: None,
            is_refreshing: false,
            waveform_tasks: [None, None],
            waveform_bounds: Default::default(),
            fader_bounds: Default::default(),
            crossfader_bounds: Default::default(),
            #[cfg(test)]
            sent: Default::default(),
            #[cfg(test)]
            opened: Default::default(),
            #[cfg(test)]
            gains_set: Default::default(),
        }
    }
}

impl Decks {
    /// What is on `deck`.
    pub(crate) fn view(&self, deck: DeckId) -> &DeckView {
        &self.views[index(deck)]
    }

    pub(crate) fn view_mut(&mut self, deck: DeckId) -> &mut DeckView {
        &mut self.views[index(deck)]
    }

    /// Where `deck` is heard now, in seconds, from the sound itself.
    pub(crate) fn position_seconds(&self, deck: DeckId) -> f64 {
        self.link
            .as_ref()
            .map_or(0.0, |link| link.meter(deck).position_seconds())
    }

    pub(crate) fn is_finished(&self, deck: DeckId) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.meter(deck).is_finished())
    }

    /// The loop of `deck` in seconds into its track, while it has one,
    /// including one it is about to start or about to leave.
    pub(crate) fn loop_seconds(&self, deck: DeckId) -> Option<(f64, f64)> {
        self.link.as_ref()?.meter(deck).loop_seconds()
    }

    /// True while `deck` loops `bars` bars and has not been asked to leave.
    pub(crate) fn is_looping(&self, deck: DeckId, bars: u32) -> bool {
        self.view(deck).loop_bars == Some(bars) && self.loop_seconds(deck).is_some()
    }

    /// True while `deck` waits for the other's downbeat to start.
    pub(crate) fn is_waiting(&self, deck: DeckId) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.meter(deck).is_waiting())
    }

    /// How hard the decks work, for the owner to see while listening: the
    /// share of one core each deck takes, and the frames the decoders
    /// could not fill in time.
    pub(crate) fn load_readout(&self) -> Option<LoadReadout> {
        let link = self.link.as_ref()?;
        let a = link.meter(DeckId::A);
        let b = link.meter(DeckId::B);
        Some(LoadReadout {
            a_percent: a.load() * 100.0,
            b_percent: b.load() * 100.0,
            dropped_frames: a.starved_frames() + b.starved_frames(),
        })
    }

    /// Sets what each deck is heard at, over the faders and the
    /// crossfader, until they are applied again.
    pub(crate) fn set_gains(&self, gains: [f32; 2]) {
        #[cfg(test)]
        self.gains_set.set(gains);
        if let Some(link) = &self.link {
            for deck in DeckId::BOTH {
                link.meter(deck).set_gain(gains[index(deck)]);
            }
        }
    }

    pub(crate) fn send(&self, command: DeckCommand) {
        #[cfg(test)]
        self.sent.borrow_mut().push(match &command {
            DeckCommand::Load { deck, .. } => SentCommand::Load(*deck),
            DeckCommand::Play { deck, quantize_to } => SentCommand::Play {
                deck: *deck,
                quantized: quantize_to.is_some(),
            },
            DeckCommand::Pause(deck) => SentCommand::Pause(*deck),
            DeckCommand::Seek { deck, seconds } => SentCommand::Seek {
                deck: *deck,
                seconds: *seconds,
            },
            DeckCommand::SetRate { deck, rate } => SentCommand::SetRate {
                deck: *deck,
                rate: *rate,
            },
            _ => SentCommand::Other,
        });
        if let Some(link) = &self.link {
            link.send(command);
        }
    }

    /// The volume after each fader and the crossfader. The crossfader is an
    /// equal-power law: each deck's gain is the fade the other gets, so the
    /// total power stays put while the mix moves. At the middle both play at
    /// 71 percent; a deck at the near end plays at full.
    pub(crate) fn gains(&self) -> [f32; 2] {
        let position = self.crossfader.clamp(0.0, 1.0);
        [
            self.views[0].volume * (position * FRAC_PI_2).cos(),
            self.views[1].volume * (position * FRAC_PI_2).sin(),
        ]
    }

    pub(crate) fn apply_gains(&self) {
        if let Some(link) = &self.link {
            let gains = self.gains();
            for deck in DeckId::BOTH {
                link.meter(deck).set_gain(gains[index(deck)]);
            }
        }
    }

    /// The speed deck B plays at to follow deck A's tempo, when sync is on
    /// and both tempos are known.
    fn synced_rate(&self) -> Option<f64> {
        if !self.sync {
            return None;
        }
        let leading = self.views[0].heard_bpm()?;
        let own = self.views[1].bpm?;
        Some(matching_rate(own, leading))
    }

    /// Sets deck B's speed to follow deck A, or back to its own when sync is
    /// off.
    fn follow_tempo(&mut self) {
        let rate = self.synced_rate().unwrap_or(1.0);
        self.views[1].rate = rate;
        self.views[1].tempo_out_of_reach = match (self.sync, self.views[0].heard_bpm()) {
            (true, Some(leading)) => self.views[1].heard_bpm().is_some_and(|heard| {
                let ratio = heard / leading;
                // Half and double tempo are matches too.
                [1.0, 2.0, 0.5]
                    .iter()
                    .all(|scale: &f64| (ratio * scale - 1.0).abs() > 1e-3)
            }),
            _ => false,
        };
        self.send(DeckCommand::SetRate {
            deck: DeckId::B,
            rate,
        });
    }
}

fn index(deck: DeckId) -> usize {
    match deck {
        DeckId::A => 0,
        DeckId::B => 1,
    }
}

/// The grid of a track, unless the user set its tempo by hand: a grid
/// fitted to the detected tempo would not match.
fn grid_of(track: &Track, analysis: &TrackAnalysis) -> Option<GridTiming> {
    if track.correction.bpm.is_some() {
        return None;
    }
    analysis.beat_grid.map(|grid| GridTiming {
        first_downbeat_seconds: grid.first_downbeat_seconds,
        bpm: grid.bpm,
    })
}

impl EuphoriaApp {
    /// Shows the decks, or hides them and stops their sound.
    pub(crate) fn toggle_decks(&mut self, cx: &mut Context<'_, Self>) {
        if self.decks.is_open {
            self.planner.playback = None;
            self.planner.return_to = None;
            self.decks.is_open = false;
            self.decks.voice = None;
            self.decks.link = None;
            self.decks.waveform_tasks = [None, None];
            self.decks.handoff = None;
            for deck in DeckId::BOTH {
                self.decks.load_generation[index(deck)] += 1;
                let view = self.decks.view_mut(deck);
                view.playing = false;
                view.loading = false;
            }
            cx.notify();
            return;
        }
        let (link, mix) = deck_mix();
        match self.output.play_decks(mix) {
            Ok(voice) => {
                self.stop_player(cx);
                self.decks.voice = Some(voice);
                self.decks.link = Some(link);
                self.decks.is_open = true;
                self.decks.apply_gains();
                // A deck whose track was loaded before goes back on.
                for deck in DeckId::BOTH {
                    if let Some(track_index) = self.decks.view(deck).track_index {
                        self.load_on_deck(deck, track_index, cx);
                    }
                }
            }
            Err(problem) => self.notice = vec![problem.message().to_string()],
        }
        cx.notify();
    }

    /// Shows the decks or hides them, for the Decks command. The decks are
    /// drawn under the library, so once they open the focus view closes.
    pub(crate) fn toggle_decks_from_command(&mut self, cx: &mut Context<'_, Self>) {
        let was_open = self.decks.is_open;
        self.toggle_decks(cx);
        if !was_open && self.decks.is_open {
            self.close_focus_view(cx);
        }
    }

    /// Loads the selected track on `deck`.
    pub(crate) fn load_selected_on_deck(&mut self, deck: DeckId, cx: &mut Context<'_, Self>) {
        self.decks.last_touched_deck = deck;
        if let Some(track_index) = self.selected {
            self.load_on_deck(deck, track_index, cx);
        }
    }

    /// Opens the track at `track_index` off the main thread and puts it on
    /// `deck`, paused at its start.
    pub(crate) fn load_on_deck(
        &mut self,
        deck: DeckId,
        track_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        self.load_on_deck_with(deck, track_index, DeckSetup::default(), cx);
    }

    /// Puts the track at `track_index` on `deck` as [`Self::load_on_deck`]
    /// does, shifted and with its stems as `setup` says.
    pub(crate) fn load_on_deck_with(
        &mut self,
        deck: DeckId,
        track_index: usize,
        setup: DeckSetup,
        cx: &mut Context<'_, Self>,
    ) {
        self.decks.last_touched_deck = deck;
        if !self.put_track_on_deck(deck, track_index, setup, cx) {
            return;
        }
        self.decks.follow_tempo();
        self.open_deck_source(deck, 0.0, false, cx);
    }

    /// Sets `deck` up for the track at `track_index`, paused, and starts
    /// its waveform, without opening its sound. False when there is no
    /// such track.
    fn put_track_on_deck(
        &mut self,
        deck: DeckId,
        track_index: usize,
        setup: DeckSetup,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(track) = self.session.library().track(track_index) else {
            return false;
        };
        let path = track.path.clone();
        let stem_files = self
            .stems
            .ready_files(&path)
            .or_else(|| self.decks.stem_library.files(&path));
        let view = self.decks.view_mut(deck);
        view.playing = false;
        view.track_index = Some(track_index);
        view.path = Some(path.clone());
        view.duration_seconds = None;
        view.refresh_track(track);
        view.problem = None;
        view.rate = 1.0;
        view.shift_semitones = setup.shift_semitones;
        view.use_stems = setup.stem_levels.is_some() && stem_files.is_some();
        view.stem_levels = setup.stem_levels.unwrap_or([1.0; 4]);
        view.stem_files = stem_files;
        self.decks.pairing.load(crate::mashup::side_of(deck));
        let view = self.decks.view_mut(deck);
        // A new mix for the new source: the old one may still be heard
        // fading out on the audio thread.
        view.stem_mix = Arc::new(StemMix::default());
        crate::mashup::apply_stem_levels(view);
        self.decks.send(DeckCommand::Pause(deck));
        self.decks.waveform_tasks[index(deck)] = self.load_deck_waveform(&path, track.bpm(), cx);
        if self.decks.view(deck).stem_files.is_none() {
            self.scan_for_stems(cx);
        }
        if deck == DeckId::A {
            self.decks.idea_seed = 0;
            self.refresh_suggestions();
        }
        self.decks.plan_window = 0;
        self.refresh_mashup_lineups(cx);
        self.request_deck_plan(cx);
        true
    }

    /// Puts deck B's track on deck A where B is, at B's speed, and empties
    /// deck B, so the next track can go on B. B keeps playing until A has
    /// its sound, then A carries on from B's place without a gap.
    pub(crate) fn move_b_to_a(&mut self, cx: &mut Context<'_, Self>) {
        self.decks.last_touched_deck = DeckId::A;
        let from = self.decks.view(DeckId::B);
        let Some(track_index) = from.track_index else {
            return;
        };
        if !self.decks.is_open || from.loading || from.problem.is_some() {
            return;
        }
        if self.plan_source() == Some(crate::planner_playback::PlanSource::Decks) {
            self.hand_decks_over_after_transition(cx);
        }
        let from = self.decks.view(DeckId::B);
        let setup = DeckSetup {
            shift_semitones: from.shift_semitones,
            stem_levels: from.use_stems.then_some(from.stem_levels),
        };
        let rate = from.rate;
        let keylock = from.keylock;
        let seconds = self.decks.position_seconds(DeckId::B);
        if !self.put_track_on_deck(DeckId::A, track_index, setup, cx) {
            return;
        }
        let view = self.decks.view_mut(DeckId::A);
        view.rate = rate;
        view.keylock = keylock;
        self.decks.follow_tempo();
        self.open_deck_source(DeckId::A, seconds, false, cx);
        self.decks.handoff = Some(Handoff {
            a_generation: self.decks.load_generation[index(DeckId::A)],
            b_generation: self.decks.load_generation[index(DeckId::B)],
        });
    }

    /// Deck A has opened the track it takes over from deck B: A moves to
    /// where B is now and plays if B did, B stops and empties, and the
    /// crossfader and volumes swap sides so the level heard stays the same.
    fn finish_handoff(&mut self, cx: &mut Context<'_, Self>) {
        let Some(handoff) = self.decks.handoff.take() else {
            return;
        };
        if handoff.a_generation != self.decks.load_generation[index(DeckId::A)]
            || handoff.b_generation != self.decks.load_generation[index(DeckId::B)]
        {
            return;
        }
        let seconds = self.decks.position_seconds(DeckId::B);
        let was_playing = self.decks.view(DeckId::B).playing;
        let a_volume = self.decks.view(DeckId::A).volume;
        let b_volume = self.decks.view(DeckId::B).volume;
        self.decks.send(DeckCommand::Pause(DeckId::B));
        self.decks.load_generation[index(DeckId::B)] += 1;
        self.decks.waveform_tasks[index(DeckId::B)] = None;
        *self.decks.view_mut(DeckId::B) = DeckView {
            volume: a_volume,
            ..DeckView::empty()
        };
        self.decks.view_mut(DeckId::A).volume = b_volume;
        self.decks.crossfader = 1.0 - self.decks.crossfader;
        self.decks.apply_gains();
        self.decks.send(DeckCommand::Seek {
            deck: DeckId::A,
            seconds,
        });
        self.decks.follow_tempo();
        if was_playing {
            self.start_deck(DeckId::A);
            self.follow_decks(cx);
        }
        cx.notify();
    }

    /// Adds the track on `deck` to the end of the playlist `id`.
    pub(crate) fn add_deck_track_to_playlist(
        &mut self,
        deck: DeckId,
        id: PlaylistId,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(path) = self.decks.view(deck).path.clone() else {
            return;
        };
        self.add_to_playlist(id, &[path], cx);
    }

    pub(crate) fn open_deck_source(
        &mut self,
        deck: DeckId,
        seconds: f64,
        play: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(path) = self.decks.view(deck).path.clone() else {
            return;
        };
        #[cfg(test)]
        self.decks.opened.borrow_mut().push((deck, seconds));
        self.decks.view_mut(deck).loading = true;
        self.decks.view_mut(deck).playing = false;
        self.decks.view_mut(deck).loop_bars = None;
        self.decks.send(DeckCommand::Pause(deck));
        self.decks.load_generation[index(deck)] += 1;
        let generation = self.decks.load_generation[index(deck)];
        cx.notify();
        if self.decks.link.is_none() {
            return;
        }
        let grid = self.decks.view(deck).grid;
        let stems = self
            .decks
            .view(deck)
            .use_stems
            .then(|| self.decks.view(deck).stem_files.clone())
            .flatten();
        let stem_mix = Arc::clone(&self.decks.view(deck).stem_mix);
        let opening = self.output.open(OpenRequest {
            path,
            from_seconds: seconds as f32,
            semitones: 0,
            stems: stems.map(|files| (files, stem_mix)),
        });
        cx.spawn(async move |this, cx| {
            let opened = opening
                .recv()
                .await
                .unwrap_or(Err(PlaybackProblem::NotDecodable));
            this.update(cx, |this, cx| {
                if this.decks.load_generation[index(deck)] != generation {
                    return;
                }
                this.decks.view_mut(deck).loading = false;
                match opened {
                    Ok(source) => {
                        if this.decks.view(deck).duration_seconds.is_none() {
                            this.decks.view_mut(deck).duration_seconds =
                                source.duration_seconds().map(f64::from);
                        }
                        // The deck's stretcher is built here and not on the
                        // audio thread.
                        let track = prepare_track(source, grid);
                        this.decks.send(DeckCommand::Load { deck, track });
                        let view = this.decks.view(deck);
                        this.decks.send(DeckCommand::SetGrid {
                            deck,
                            grid: view.grid,
                        });
                        this.decks.send(DeckCommand::SetKeylock {
                            deck,
                            keylock: view.keylock,
                        });
                        this.decks.send(DeckCommand::SetRate {
                            deck,
                            rate: view.rate,
                        });
                        this.decks.send(DeckCommand::SetShift {
                            deck,
                            semitones: view.shift_semitones,
                        });
                        if play {
                            this.start_deck(deck);
                            this.follow_decks(cx);
                        }
                        if deck == DeckId::A {
                            this.finish_handoff(cx);
                        }
                    }
                    Err(problem) => {
                        this.decks.view_mut(deck).problem = Some(problem.message().to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Plays `deck` with its upcoming downbeats aligned to the other deck
    /// when it plays, or pauses it.
    pub(crate) fn toggle_deck_play(&mut self, deck: DeckId, cx: &mut Context<'_, Self>) {
        self.decks.last_touched_deck = deck;
        let view = self.decks.view(deck);
        if !self.decks.is_open
            || view.loading
            || view.track_index.is_none()
            || view.problem.is_some()
        {
            return;
        }
        if view.playing {
            self.decks.view_mut(deck).playing = false;
            self.decks.send(DeckCommand::Pause(deck));
        } else if self.decks.is_finished(deck) {
            self.open_deck_source(deck, 0.0, true, cx);
        } else {
            self.start_deck(deck);
        }
        self.follow_decks(cx);
        cx.notify();
    }

    pub(crate) fn start_deck(&mut self, deck: DeckId) {
        let other_plays = self.decks.view(deck.other()).playing;
        self.decks.view_mut(deck).playing = true;
        self.decks.send(DeckCommand::Play {
            deck,
            quantize_to: other_plays.then_some(deck.other()),
        });
    }

    /// Moves `deck` to `fraction` of its track.
    pub(crate) fn seek_deck(&mut self, deck: DeckId, fraction: f32, cx: &mut Context<'_, Self>) {
        self.decks.last_touched_deck = deck;
        if self.decks.view(deck).loading || self.decks.view(deck).problem.is_some() {
            return;
        }
        let Some(duration) = self.decks.view(deck).duration_seconds else {
            return;
        };
        let seconds = duration * f64::from(fraction.clamp(0.0, 1.0));
        if self.decks.is_finished(deck) {
            self.open_deck_source(deck, seconds, false, cx);
        } else {
            self.decks.view_mut(deck).loop_bars = None;
            self.decks.send(DeckCommand::Seek { deck, seconds });
        }
        cx.notify();
    }

    /// Loops `bars` bars of `deck` from its next downbeat. Pressed again
    /// for the same length, the deck plays the loop to its end once more
    /// and carries on with the track. Needs a beat grid.
    pub(crate) fn toggle_deck_loop(&mut self, deck: DeckId, bars: u32, cx: &mut Context<'_, Self>) {
        let view = self.decks.view(deck);
        if !self.decks.is_open || view.loading || view.problem.is_some() || view.grid.is_none() {
            return;
        }
        let grid = view.grid;
        let leaving = self.decks.is_looping(deck, bars);
        let asked = (!leaving).then_some(bars);
        self.decks.view_mut(deck).loop_bars = asked;
        if let Some(link) = &self.decks.link {
            link.set_loop(deck, asked, grid);
        }
        cx.notify();
    }

    /// Plays `deck` from its cue `cue_index`, aligning the upcoming
    /// downbeats when the other deck plays.
    pub(crate) fn play_deck_cue(
        &mut self,
        deck: DeckId,
        cue_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        self.decks.last_touched_deck = deck;
        if !self.decks.is_open
            || self.decks.view(deck).loading
            || self.decks.view(deck).problem.is_some()
        {
            return;
        }
        let Some(cue) = self.decks.view(deck).cues.get(cue_index).copied() else {
            return;
        };
        if self.decks.is_finished(deck) {
            self.open_deck_source(deck, cue.seconds, true, cx);
            return;
        }
        self.decks.view_mut(deck).loop_bars = None;
        self.decks.send(DeckCommand::Pause(deck));
        self.decks.send(DeckCommand::Seek {
            deck,
            seconds: cue.seconds,
        });
        self.start_deck(deck);
        self.follow_decks(cx);
        cx.notify();
    }

    /// Sets the fader of `deck`.
    pub(crate) fn set_deck_volume(
        &mut self,
        deck: DeckId,
        volume: f32,
        cx: &mut Context<'_, Self>,
    ) {
        self.decks.view_mut(deck).volume = volume.clamp(0.0, 1.0);
        self.decks.apply_gains();
        cx.notify();
    }

    /// Moves the crossfader, from 0 for deck A alone to 1 for deck B alone.
    pub(crate) fn set_crossfader(&mut self, position: f32, cx: &mut Context<'_, Self>) {
        self.decks.crossfader = position.clamp(0.0, 1.0);
        self.decks.apply_gains();
        cx.notify();
    }

    /// Keeps the pitch of `deck` when its speed changes, or lets it follow.
    pub(crate) fn toggle_keylock(&mut self, deck: DeckId, cx: &mut Context<'_, Self>) {
        let keylock = !self.decks.view(deck).keylock;
        self.decks.view_mut(deck).keylock = keylock;
        self.decks.send(DeckCommand::SetKeylock { deck, keylock });
        cx.notify();
    }

    /// Makes deck B follow deck A's tempo, or play at its own.
    pub(crate) fn toggle_sync(&mut self, cx: &mut Context<'_, Self>) {
        self.decks.sync = !self.decks.sync;
        self.decks.follow_tempo();
        cx.notify();
    }

    /// Chooses where the energy should go with the next track.
    pub(crate) fn set_energy_direction(
        &mut self,
        direction: EnergyDirection,
        cx: &mut Context<'_, Self>,
    ) {
        self.decks.direction = direction;
        self.refresh_suggestions();
        cx.notify();
    }

    /// Chooses where the suggestions come from.
    pub(crate) fn set_suggestion_scope(
        &mut self,
        scope: SuggestionScope,
        cx: &mut Context<'_, Self>,
    ) {
        self.decks.scope = scope;
        self.refresh_suggestions();
        self.refresh_mixes();
        cx.notify();
    }

    /// Loads a suggestion on deck B.
    pub(crate) fn load_suggestion(&mut self, track_index: usize, cx: &mut Context<'_, Self>) {
        self.load_on_deck(DeckId::B, track_index, cx);
    }

    /// Reflects analysis and manual tempo corrections without reopening the audio.
    pub(crate) fn refresh_deck_metadata(&mut self) {
        let mut tempo_changed = false;
        for deck in DeckId::BOTH {
            let Some(track) = self
                .decks
                .view(deck)
                .track_index
                .and_then(|index| self.session.library().track(index))
            else {
                continue;
            };
            let old_grid = self.decks.view(deck).grid;
            let old_bpm = self.decks.view(deck).bpm;
            self.decks.view_mut(deck).refresh_track(track);
            let view = self.decks.view(deck);
            if old_grid != view.grid {
                self.decks.send(DeckCommand::SetGrid {
                    deck,
                    grid: view.grid,
                });
            }
            tempo_changed |= old_bpm != view.bpm;
        }
        if tempo_changed {
            self.decks.follow_tempo();
        }
    }

    /// The library indexes of the tracks the suggestions come from.
    pub(crate) fn suggestion_indexes(&self) -> Vec<usize> {
        let library = self.session.library();
        match self.decks.scope {
            SuggestionScope::Library => (0..library.tracks().len()).collect(),
            SuggestionScope::Shown => self.visible.clone(),
            SuggestionScope::Favorites => self
                .session
                .favorites()
                .tracks()
                .iter()
                .filter_map(|path| library.index_of(path))
                .collect(),
            SuggestionScope::Playlist(id) => self
                .session
                .playlists()
                .get(id)
                .map(|playlist| {
                    playlist
                        .tracks
                        .iter()
                        .filter_map(|path| library.index_of(path))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Works out the tracks that mix best after the one on deck A, or that
    /// layer over it in mashup mode.
    pub(crate) fn refresh_suggestions(&mut self) {
        if !self.decks.is_open {
            return;
        }
        if self.decks.mode == DeckMode::Mashup {
            self.refresh_mashup_ideas();
            return;
        }
        let library = self.session.library();
        let Some(playing_index) = self
            .decks
            .view(DeckId::A)
            .track_index
            .filter(|index| library.track(*index).is_some())
        else {
            self.decks.suggestions.clear();
            self.decks.suggestion_hint = None;
            return;
        };
        let indexes = self.suggestion_indexes();
        let ranked = ListQuery {
            reference_index: playing_index,
            energy: EnergyChoice::from_direction(self.decks.direction),
            track_filters: crate::track_filters::TrackFilters::default(),
            suggestion_filter: self.decks.filter.clone(),
            pool: (self.decks.scope, indexes),
            played: Vec::new(),
            limit: SUGGESTION_LIMIT,
        }
        .rank(library, self.session.favorites());
        self.decks.suggestions = ranked
            .rows
            .iter()
            .map(|row| NextTrack {
                track_index: row.track_index,
                relation: row.relation,
                tempo_difference_percent: row.tempo_difference_percent,
                energy_difference: row.energy_change.map(|change| change as f32),
                is_favorite: row.is_favorite,
                score: row.score,
            })
            .collect();
        self.decks.suggestion_hint = ranked.hint;
    }

    /// Draws the decks again while one plays, so their positions move.
    pub(crate) fn follow_decks(&mut self, cx: &mut Context<'_, Self>) {
        if self.decks.is_refreshing {
            return;
        }
        self.decks.is_refreshing = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DECK_REFRESH).await;
                let goes_on = this.update(cx, |this, cx| {
                    if let Some(link) = &this.decks.link {
                        link.drop_retired();
                    }
                    for deck in DeckId::BOTH {
                        if !this.decks.view(deck).loading && this.decks.is_finished(deck) {
                            this.decks.view_mut(deck).playing = false;
                            if let Some(problem) = this
                                .decks
                                .link
                                .as_ref()
                                .and_then(|link| link.meter(deck).problem())
                            {
                                this.decks.view_mut(deck).problem =
                                    Some(problem.message().to_string());
                            }
                        }
                    }
                    cx.notify();
                    let goes_on =
                        this.decks.is_open && this.decks.views.iter().any(|view| view.playing);
                    if !goes_on {
                        this.decks.is_refreshing = false;
                    }
                    goes_on
                });
                if !matches!(goes_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_load_readout_flags_only_dropped_frames() {
        let calm = LoadReadout {
            a_percent: 3.0,
            b_percent: 4.0,
            dropped_frames: 0,
        };
        assert!(!calm.has_dropped_frames());
        assert_eq!(calm.details(), "A 3.0%, B 4.0% of a core");
        let starved = LoadReadout {
            dropped_frames: 2,
            ..calm
        };
        assert!(starved.has_dropped_frames());
        assert_eq!(
            starved.dropped_text(),
            "Sound skipped: the computer was busy"
        );
        assert_eq!(
            starved.details(),
            "A 3.0%, B 4.0% of a core; 2 samples of sound were not ready in time"
        );
    }

    use super::*;

    #[test]
    fn a_typed_tempo_may_use_a_decimal_comma() {
        assert!(matches!(number("127,5"), Typed::Number(value) if value == 127.5));
        assert!(matches!(number(" 87.5 "), Typed::Number(value) if value == 87.5));
        assert!(matches!(number("1,2,3"), Typed::Unreadable));
        assert!(matches!(number(""), Typed::Empty));
    }

    #[test]
    fn the_crossfader_trades_equal_power_between_the_decks() {
        let mut decks = Decks::default();
        let gains = decks.gains();
        let middle = std::f32::consts::FRAC_1_SQRT_2;
        assert!((gains[0] - middle).abs() < 1e-6 && (gains[1] - middle).abs() < 1e-6);
        decks.crossfader = 0.0;
        assert_eq!(decks.gains(), [1.0, 0.0]);
        decks.crossfader = 1.0;
        let gains = decks.gains();
        assert!(gains[0].abs() < 1e-6 && (gains[1] - 1.0).abs() < 1e-6);
        // The sum of the squared gains never rises above the sum of the
        // fader settings, whatever the position.
        for position in (0..=10).map(|step| step as f32 / 10.0) {
            decks.crossfader = position;
            let gains = decks.gains();
            let power = gains[0] * gains[0] + gains[1] * gains[1];
            assert!((power - 1.0).abs() < 1e-5, "{position}: {gains:?}");
        }
        decks.crossfader = 0.25;
        decks.views[0].volume = 0.5;
        let gains = decks.gains();
        assert!(
            (gains[0] - 0.5 * (0.25 * FRAC_PI_2).cos()).abs() < 1e-6,
            "{gains:?}"
        );
        // The crossfader only fades: no deck rises above its fader setting.
        assert!(
            gains[0] <= decks.views[0].volume + 1e-6 && gains[1] <= 1.0 + 1e-6,
            "{gains:?}"
        );
    }

    #[test]
    fn deck_b_follows_deck_a_only_while_synced() {
        let mut decks = Decks::default();
        decks.views[0].bpm = Some(120.0);
        decks.views[1].bpm = Some(125.0);
        decks.follow_tempo();
        assert!((decks.views[1].rate - 0.96).abs() < 1e-9);
        assert!((decks.views[1].heard_bpm().unwrap() - 120.0).abs() < 1e-9);
        assert!(!decks.views[1].tempo_out_of_reach);
        decks.sync = false;
        decks.follow_tempo();
        assert_eq!(decks.views[1].rate, 1.0);
    }

    #[test]
    fn a_tempo_out_of_reach_plays_the_nearest_and_says_so() {
        let mut decks = Decks::default();
        decks.views[0].bpm = Some(170.0);
        decks.views[1].bpm = Some(60.0);
        decks.follow_tempo();
        // 170 needs 2.83 times 60, and 85 needs 1.42 of it, which a deck
        // can play: half tempo is a match.
        assert!((decks.views[1].heard_bpm().unwrap() - 85.0).abs() < 1e-6);
        assert!(!decks.views[1].tempo_out_of_reach);
        decks.views[1].bpm = Some(30.0);
        decks.follow_tempo();
        assert_eq!(decks.views[1].rate, 2.0, "the fastest a deck plays");
        assert_eq!(decks.views[1].heard_bpm(), Some(60.0));
        assert!(decks.views[1].tempo_out_of_reach);
    }

    fn typed(fields: &[(&str, &str)]) -> TypedFilter {
        let mut typed = TypedFilter::default();
        for (field, value) in fields {
            let slot = match *field {
                "tempo_window" => &mut typed.tempo_window,
                "bpm_from" => &mut typed.bpm_from,
                "bpm_to" => &mut typed.bpm_to,
                "energy_from" => &mut typed.energy_from,
                "energy_to" => &mut typed.energy_to,
                "genre" => &mut typed.genre,
                other => panic!("no field {other}"),
            };
            *slot = value.to_string();
        }
        typed
    }

    #[test]
    fn typed_ranges_fill_the_filter() {
        let (filter, problem) = SuggestionFilter::default().with_typed(&typed(&[
            ("tempo_window", "4"),
            ("bpm_from", "118"),
            ("bpm_to", "128"),
            ("energy_from", "5"),
            ("energy_to", "8"),
            ("genre", " House "),
        ]));
        assert_eq!(problem, None);
        assert_eq!(filter.tempo_window_percent, Some(4.0));
        assert_eq!(filter.bpm_range(), BpmRange::new(118.0, 128.0));
        assert_eq!(filter.energy_range(), EnergyRange::new(5.0, 8.0));
        assert_eq!(filter.genre.as_deref(), Some("House"));
    }

    #[test]
    fn empty_fields_leave_the_pool_open() {
        assert_eq!(
            SuggestionFilter::default().with_typed(&TypedFilter::default()),
            (SuggestionFilter::default(), None)
        );
    }

    #[test]
    fn fields_that_do_not_read_say_so_and_stay_open() {
        for fields in [
            &[("bpm_from", "120")][..],
            &[("bpm_from", "130"), ("bpm_to", "120")],
            &[("energy_from", "0"), ("energy_to", "11")],
            &[("energy_from", "8"), ("energy_to", "5")],
            &[("tempo_window", "0")],
            &[("tempo_window", "fast")],
        ] {
            let (filter, problem) = SuggestionFilter::default().with_typed(&typed(fields));
            assert!(problem.is_some(), "{fields:?}");
            assert_eq!(filter, SuggestionFilter::default(), "{fields:?}");
        }
    }

    #[test]
    fn typing_keeps_the_chosen_relations() {
        let chosen = SuggestionFilter {
            relations: Some(vec![Relation::Same]),
            ..SuggestionFilter::default()
        };
        let (filter, _) = chosen.with_typed(&TypedFilter::default());
        assert_eq!(filter.relations, Some(vec![Relation::Same]));
    }

    #[test]
    fn toggling_a_relation_starts_from_the_defaults_and_keeps_the_last() {
        let defaults = MixOptions::default().relations;
        let mut filter = SuggestionFilter::default();
        filter.toggle_relation(Relation::EnergyBoost, &defaults);
        assert_eq!(
            filter.relations,
            Some(vec![
                Relation::Same,
                Relation::Adjacent,
                Relation::Relative,
                Relation::EnergyBoost
            ])
        );
        for relation in [
            Relation::Adjacent,
            Relation::Relative,
            Relation::EnergyBoost,
        ] {
            filter.toggle_relation(relation, &defaults);
        }
        assert_eq!(filter.relations, Some(vec![Relation::Same]));
        filter.toggle_relation(Relation::Same, &defaults);
        assert_eq!(filter.relations, Some(vec![Relation::Same]));
    }

    #[test]
    fn a_genre_matches_part_of_the_tag_in_any_case() {
        let filter = SuggestionFilter {
            genre: Some("house".to_string()),
            ..SuggestionFilter::default()
        };
        assert!(filter.genre_fits(Some("Deep House")));
        assert!(!filter.genre_fits(Some("Techno")));
        assert!(!filter.genre_fits(None));
        assert!(SuggestionFilter::default().genre_fits(None));
    }

    #[test]
    fn the_filter_reaches_the_core_options() {
        let filter = SuggestionFilter {
            tempo_window_percent: Some(3.0),
            bpm_min: Some(120.0),
            bpm_max: Some(124.0),
            energy_min: Some(4.0),
            energy_max: Some(6.0),
            relations: Some(vec![Relation::Same]),
            genre: None,
        };
        let mix = filter.mix_options();
        assert_eq!(mix.max_tempo_difference_percent, 3.0);
        assert_eq!(mix.relations, [Relation::Same]);
        assert_eq!(mix.bpm_range, BpmRange::new(120.0, 124.0));
        assert_eq!(mix.energy_range, EnergyRange::new(4.0, 6.0));
        assert!(mix.allow_half_and_double_tempo);
        let mashup = filter.mashup_options();
        assert_eq!(mashup.max_tempo_difference_percent, 3.0);
        assert_eq!(mashup.relations, [Relation::Same]);
        assert_eq!(mashup.bpm_range, BpmRange::new(120.0, 124.0));
        assert_eq!(mashup.energy_range, EnergyRange::new(4.0, 6.0));
        let open = SuggestionFilter::default();
        assert_eq!(
            open.mix_options().relations,
            MixOptions::default().relations
        );
        assert_eq!(
            open.mashup_options().max_tempo_difference_percent,
            MashupOptions::default().max_tempo_difference_percent
        );
        assert_eq!(open.mix_options().bpm_range, None);
    }
}
