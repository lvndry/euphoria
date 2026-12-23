// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mashup mode of the decks: the tracks that layer over deck A's, found by
//! `euphoria_core::harmony::mashups_for`, stepped through on deck B with
//! the key shift and stems each one asks for, and the pair rendered to a
//! WAV file by `euphoria_core::mashup::write_mashup`.
//!
//! The stems of tracks separated in an earlier session are found in the
//! stem cache in the background, and measured, so the finder can check
//! vocals against instruments.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use euphoria_core::harmony::transition::{
    BarLane, PlanSection, PlanTrack, Presence, TrackLanes, sections_from_cues,
};
use euphoria_core::harmony::{
    BarState, IdeaShift, KeyFit, Layering, Lineup, MAX_LINEUP_BARS, MashupReason, MashupTrack,
    MixTrack, Side, StemPart, StemProfile, TempoFit, clash_timeline, mashup_lineups, mashups_for,
    next_idea_seed, shuffle_ideas,
};
use euphoria_core::mashup::{MashupDeck, MashupLayer, write_mashup};
use euphoria_core::shift::ExistingOutput;
use euphoria_core::stems::{Stem, StemCache, StemFiles, layerable_profile, measure_stem_levels};
use euphoria_core::{BeatGrid, CachedAnalyzer, Key, SavedDeck, TrackAnalysis};
use gpui::Context;

use crate::app::EuphoriaApp;
use crate::deck_audio::{DeckCommand, DeckId};
use crate::decks::{DeckMode, DeckView};
use crate::library::Track;

/// How many ideas the list holds.
const IDEA_LIMIT: usize = 40;

/// How many lineups the list under the decks shows.
const LINEUP_LIMIT: usize = 5;

/// How often the window looks for stems found in the background.
const STEM_SCAN_POLL: Duration = Duration::from_millis(250);

/// How a deck is set up when a track goes on it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct DeckSetup {
    pub(crate) shift_semitones: i8,
    /// The stem levels to play, or `None` to play the whole track.
    pub(crate) stem_levels: Option<[f32; 4]>,
}

/// A track that layers over deck A's, and why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MashupIdea {
    pub(crate) track_index: usize,
    pub(crate) key: KeyFit,
    pub(crate) tempo: TempoFit,
    pub(crate) layering: Option<Layering>,
    pub(crate) reasons: Vec<MashupReason>,
}

impl MashupIdea {
    /// The stem levels of deck A and deck B the idea asks for: the vocals
    /// of one over the instrumental of the other. `None` for a deck that
    /// plays its whole track.
    pub(crate) fn stem_levels(&self) -> [Option<[f32; 4]>; 2] {
        self.layering.map_or([None, None], |layering| {
            layering.parts().map(StemPart::levels)
        })
    }
}

impl IdeaShift for MashupIdea {
    fn key_shift_semitones(&self) -> i8 {
        self.key.shift_semitones
    }
}

/// A track as the mashup finder sees it: with its key shifted as on its
/// deck, and its stem profile when it has one.
struct Layerable<'track> {
    track: &'track Track,
    shift_semitones: i8,
    profile: Option<&'track StemProfile>,
}

impl MixTrack for Layerable<'_> {
    fn key(&self) -> Option<Key> {
        self.track
            .key()
            .map(|key| key.transposed(self.shift_semitones))
    }

    fn bpm(&self) -> Option<f32> {
        self.track.bpm()
    }

    fn energy(&self) -> Option<f32> {
        self.track.energy().map(f32::from)
    }
}

impl MashupTrack for Layerable<'_> {
    fn stem_profile(&self) -> Option<&StemProfile> {
        self.profile
    }
}

/// What a background check found for one track: its stems and how they
/// sound, or nothing.
type Found = (PathBuf, Option<(StemFiles, StemProfile)>);

/// The stems found in the cache, and their profiles.
#[derive(Default)]
pub(crate) struct StemLibrary {
    found: HashMap<PathBuf, (StemFiles, StemProfile)>,
    checked: HashSet<PathBuf>,
    scan: Option<Receiver<Found>>,
}

impl StemLibrary {
    /// The stems of the track at `path`, when they were found.
    pub(crate) fn files(&self, path: &Path) -> Option<StemFiles> {
        self.found.get(path).map(|(files, _)| files.clone())
    }

    /// How the stems of the track at `path` sound, when they were found.
    pub(crate) fn profile(&self, path: &Path) -> Option<&StemProfile> {
        self.found.get(path).map(|(_, profile)| profile)
    }

    #[cfg(test)]
    pub(crate) fn pretend_scanning(&mut self) {
        self.scan = Some(channel().1);
    }

    #[cfg(test)]
    pub(crate) fn pretend_done_scanning(&mut self) {
        self.scan = None;
    }

    /// True while a check runs in the background.
    pub(crate) fn is_scanning(&self) -> bool {
        self.scan.is_some()
    }

    /// Takes in what the background check found since the last call.
    /// Returns true when it found new stems.
    fn collect(&mut self) -> bool {
        let Some(scan) = &self.scan else {
            return false;
        };
        let mut changed = false;
        loop {
            match scan.try_recv() {
                Ok((path, found)) => {
                    if let Some(found) = found.filter(|(files, _)| {
                        euphoria_core::plan_signals::stem_signature(files).is_some()
                    }) {
                        self.found.insert(path, found);
                    } else {
                        self.found.remove(&path);
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.scan = None;
                    break;
                }
            }
        }
        changed
    }

    /// Forgets that the track at `path` was checked, as when it has just
    /// been separated.
    pub(crate) fn recheck(&mut self, path: &Path) {
        self.checked.remove(path);
        self.found.remove(path);
    }
}

/// Looks for the stems of each of `paths` in the stem cache and measures
/// them, sending what it finds. `separated` holds stems the app already
/// knows of. Runs on a thread of its own.
fn check_stems(
    paths: Vec<PathBuf>,
    separated: HashMap<PathBuf, StemFiles>,
    analyzer: Option<Arc<CachedAnalyzer>>,
    found: std::sync::mpsc::Sender<Found>,
) {
    let stem_cache = StemCache::open_default().ok();
    for path in paths {
        let files = separated.get(&path).cloned().or_else(|| {
            let content = analyzer.as_ref()?.known_content(&path)?;
            stem_cache.as_ref()?.cached(&content)
        });
        let measured =
            files.and_then(|files| layerable_profile(&files).map(|profile| (files, profile)));
        if found.send((path, measured)).is_err() {
            return;
        }
    }
}

/// What the two tracks do in each bar from two start bars, up to
/// [`MAX_LINEUP_BARS`], over whichever track is shorter.
fn current_timeline(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    instrumental_start: usize,
    vocal_start: usize,
) -> Vec<BarState> {
    let sings = |bar: Option<&BarLane>| bar.is_some_and(|bar| bar.vocals == Presence::Present);
    (0..MAX_LINEUP_BARS)
        .map(|offset| {
            let instrumental_sings = sings(instrumental.bars.get(instrumental_start + offset));
            let vocal_sings = sings(vocal.bars.get(vocal_start + offset));
            match (instrumental_sings, vocal_sings) {
                (true, true) => BarState::Both,
                (true, false) => BarState::InstrumentalSings,
                (false, true) => BarState::VocalSings,
                (false, false) => BarState::Neither,
            }
        })
        .collect()
}

/// Sets the levels of `view`'s stems in the mix its sound follows.
pub(crate) fn apply_stem_levels(view: &DeckView) {
    for (stem, level) in Stem::ALL.iter().zip(view.stem_levels) {
        view.stem_mix.set_level(*stem, level);
    }
}

/// The side of the mashup finder a deck holds: A the reference, B the
/// candidate.
pub(crate) fn side_of(deck: DeckId) -> Side {
    match deck {
        DeckId::A => Side::Reference,
        DeckId::B => Side::Candidate,
    }
}

/// The part `view` plays, when it is one of the parts.
pub(crate) fn part_of(view: &DeckView) -> Option<StemPart> {
    if view.stem_files.is_none() || !view.use_stems {
        return Some(StemPart::Full);
    }
    StemPart::of_levels(Some(view.stem_levels))
}

impl EuphoriaApp {
    /// Shows tracks to play next, or tracks to layer over deck A.
    pub(crate) fn set_deck_mode(&mut self, mode: DeckMode, cx: &mut Context<'_, Self>) {
        if self.decks.mode == mode {
            return;
        }
        self.decks.mode = mode;
        self.decks.idea_index = None;
        if mode == DeckMode::Mashup {
            self.scan_for_stems(cx);
        }
        self.refresh_suggestions();
        self.refresh_mashup_lineups(cx);
        cx.notify();
    }

    /// Ranks the tracks that layer over deck A's, as it is shifted.
    pub(crate) fn refresh_mashup_ideas(&mut self) {
        let library = self.session.library();
        let deck_a = self.decks.view(DeckId::A);
        let Some(chosen) = deck_a.track_index.and_then(|index| library.track(index)) else {
            self.decks.ideas.clear();
            self.decks.idea_index = None;
            return;
        };
        let stems = &self.decks.stem_library;
        let reference = Layerable {
            track: chosen,
            shift_semitones: deck_a.shift_semitones,
            profile: stems.profile(&chosen.path),
        };
        let filter = &self.decks.filter;
        let candidates: Vec<Layerable<'_>> = self
            .suggestion_indexes()
            .into_iter()
            .filter_map(|index| library.track(index))
            .filter(|candidate| candidate.path != chosen.path)
            .filter(|candidate| filter.genre_fits(candidate.genre()))
            .map(|track| Layerable {
                track,
                shift_semitones: 0,
                profile: stems.profile(&track.path),
            })
            .collect();
        let previous = self
            .decks
            .idea_index
            .and_then(|position| self.decks.ideas.get(position))
            .map(|idea| idea.track_index);
        let options = euphoria_core::harmony::MashupOptions {
            reference_part: self.reference_part(),
            ..filter.mashup_options()
        };
        let mut ideas: Vec<MashupIdea> = mashups_for(&reference, &candidates, &options)
            .into_iter()
            .take(IDEA_LIMIT)
            .filter_map(|found| {
                Some(MashupIdea {
                    track_index: library.index_of(&found.track.track.path)?,
                    key: found.key,
                    tempo: found.tempo,
                    layering: found.layering,
                    reasons: found.reasons(),
                })
            })
            .collect();
        shuffle_ideas(&mut ideas, self.decks.idea_seed);
        self.decks.idea_index =
            previous.and_then(|track| ideas.iter().position(|idea| idea.track_index == track));
        self.decks.ideas = ideas;
    }

    /// Shows the ideas in a new order, spread across the key shifts.
    pub(crate) fn shuffle_mashup_ideas(&mut self, cx: &mut Context<'_, Self>) {
        self.decks.idea_seed = next_idea_seed(self.decks.idea_seed);
        self.decks.idea_index = None;
        self.refresh_suggestions();
        cx.notify();
    }

    /// Keeps the mashup on the decks, from the downbeat each deck is on, as
    /// a saved favorite.
    pub(crate) fn save_mashup(&mut self, cx: &mut Context<'_, Self>) {
        let Some(mashup) = self.saved_mashup() else {
            self.notice = vec!["Load a track on both decks to save a mashup.".to_string()];
            cx.notify();
            return;
        };
        self.session.favorites_mut().save_mashup(mashup);
        self.save_favorites(cx);
        let titles = self.mashup_titles();
        self.show_toast(
            format!("Saved the mashup {titles}"),
            Some(crate::toast::ToastAction::UndoSaveMashup),
            cx,
        );
        cx.notify();
    }

    /// The mashup on the decks as a saved favorite, when both decks hold a
    /// track: each deck's track, its shift, its stem levels and the downbeat
    /// it starts at.
    fn saved_mashup(&self) -> Option<crate::favorites::Mashup> {
        let library = self.session.library();
        let track_of = |deck: DeckId| {
            let view = self.decks.view(deck);
            let track = view.track_index.and_then(|index| library.track(index))?;
            Some((
                track.path.clone(),
                self.mashup_deck(deck)?.layer().start_seconds,
            ))
        };
        let (a, a_start) = track_of(DeckId::A)?;
        let (b, b_start) = track_of(DeckId::B)?;
        let deck = |deck: DeckId, start_seconds: f64| SavedDeck {
            shift_semitones: self.decks.view(deck).shift_semitones,
            stem_levels: self
                .decks
                .view(deck)
                .use_stems
                .then_some(self.decks.view(deck).stem_levels),
            start_seconds,
        };
        Some(crate::favorites::Mashup {
            a,
            b,
            a_deck: deck(DeckId::A, a_start),
            b_deck: deck(DeckId::B, b_start),
            note: None,
        })
    }

    /// The titles of the tracks on the decks, for a message about them.
    fn mashup_titles(&self) -> String {
        let library = self.session.library();
        let title = |deck: DeckId| {
            self.decks
                .view(deck)
                .track_index
                .and_then(|index| library.track(index))
                .map(|track| track.title().to_string())
                .unwrap_or_default()
        };
        format!("{} x {}", title(DeckId::A), title(DeckId::B))
    }

    /// Puts the tracks of the mashup the user saved at `position` on the
    /// decks in mashup mode, as they were saved.
    pub(crate) fn open_saved_mashup(&mut self, position: usize, cx: &mut Context<'_, Self>) {
        let Some(mashup) = self.session.favorites().mashups().get(position).cloned() else {
            return;
        };
        let library = self.session.library();
        let on_deck = |path: &PathBuf| library.index_of(path);
        let Some(a) = on_deck(&mashup.a) else { return };
        let Some(b) = on_deck(&mashup.b) else { return };
        self.decks.mode = DeckMode::Mashup;
        self.scan_for_stems(cx);
        self.load_on_deck_with(
            DeckId::A,
            a,
            DeckSetup {
                shift_semitones: mashup.a_deck.shift_semitones,
                stem_levels: mashup.a_deck.stem_levels,
            },
            cx,
        );
        self.load_on_deck_with(
            DeckId::B,
            b,
            DeckSetup {
                shift_semitones: mashup.b_deck.shift_semitones,
                stem_levels: mashup.b_deck.stem_levels,
            },
            cx,
        );
        self.open_deck_source(DeckId::A, mashup.a_deck.start_seconds, false, cx);
        self.open_deck_source(DeckId::B, mashup.b_deck.start_seconds, false, cx);
        self.refresh_suggestions();
        cx.notify();
    }

    /// Takes away the mashup at `position` from the saved ones.
    pub(crate) fn delete_saved_mashup(&mut self, position: usize, cx: &mut Context<'_, Self>) {
        if !self.session.favorites_mut().remove_mashup(position) {
            return;
        }
        self.save_favorites(cx);
        cx.notify();
    }

    /// Undoes the mashup saved last.
    pub(crate) fn undo_saved_mashup(&mut self, cx: &mut Context<'_, Self>) {
        self.session.favorites_mut().remove_mashup_last();
        self.save_favorites(cx);
        cx.notify();
    }

    /// The part deck A plays, when the user chose it by hand: the ideas
    /// that go with it rank first.
    fn reference_part(&self) -> Option<StemPart> {
        if !self.decks.pairing.is_set_by_hand(Side::Reference) {
            return None;
        }
        part_of(self.decks.view(DeckId::A)).filter(|part| *part != StemPart::Full)
    }

    /// Plays `part` of `deck`'s track, as the user chose: the other deck
    /// switches to the partner part, vocals over an instrumental, unless
    /// the user set it by hand since its track was loaded.
    pub(crate) fn choose_deck_part(
        &mut self,
        deck: DeckId,
        part: StemPart,
        cx: &mut Context<'_, Self>,
    ) {
        let view = self.decks.view(deck);
        if view.stem_files.is_none() || view.track_index.is_none() {
            return;
        }
        let ranked_part = self.reference_part();
        let partner = self.decks.pairing.choose(side_of(deck), part);
        self.set_deck_stems(deck, part.levels(), cx);
        if let Some(partner) = partner {
            self.set_deck_stems(deck.other(), partner.levels(), cx);
        }
        if self.decks.mode == DeckMode::Mashup && self.reference_part() != ranked_part {
            self.refresh_suggestions();
        }
        cx.notify();
    }

    /// Looks for the stems of the library's tracks in the background, once
    /// per track, and ranks the ideas again as they are found.
    pub(crate) fn scan_for_stems(&mut self, cx: &mut Context<'_, Self>) {
        if self.decks.stem_library.is_scanning() {
            return;
        }
        let library = self.session.library();
        let paths: Vec<PathBuf> = library
            .tracks()
            .iter()
            .map(|track| track.path.clone())
            .filter(|path| !self.decks.stem_library.checked.contains(path))
            .collect();
        if paths.is_empty() {
            return;
        }
        let separated: HashMap<PathBuf, StemFiles> = paths
            .iter()
            .filter_map(|path| Some((path.clone(), self.stems.ready_files(path)?)))
            .collect();
        self.decks
            .stem_library
            .checked
            .extend(paths.iter().cloned());
        let (sender, receiver) = channel();
        let analyzer = self.session.cache();
        let spawned = std::thread::Builder::new()
            .name("euphoria-mashup-stems".to_string())
            .spawn(move || check_stems(paths, separated, analyzer, sender));
        if spawned.is_err() {
            return;
        }
        self.decks.stem_library.scan = Some(receiver);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STEM_SCAN_POLL).await;
                let goes_on = this.update(cx, |this, cx| {
                    if this.decks.stem_library.collect() {
                        for deck in DeckId::BOTH {
                            let view = this.decks.view(deck);
                            if view.stem_files.is_none()
                                && let Some(path) = view.path.clone()
                            {
                                let files = this.decks.stem_library.files(&path);
                                this.decks.view_mut(deck).stem_files = files;
                            }
                        }
                        this.refresh_suggestions();
                        this.refresh_mashup_lineups(cx);
                        cx.notify();
                    }
                    this.decks.stem_library.is_scanning()
                });
                if !matches!(goes_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Puts idea `position` on deck B with the shift it needs and, when
    /// both tracks have stems, the vocals of one over the instrumental of
    /// the other.
    pub(crate) fn load_mashup_idea(&mut self, position: usize, cx: &mut Context<'_, Self>) {
        let Some(idea) = self.decks.ideas.get(position).cloned() else {
            return;
        };
        self.decks.idea_index = Some(position);
        let [reference_levels, candidate_levels] = idea.stem_levels();
        self.load_on_deck_with(
            DeckId::B,
            idea.track_index,
            DeckSetup {
                shift_semitones: idea.key.shift_semitones,
                stem_levels: candidate_levels,
            },
            cx,
        );
        if let Some(levels) = reference_levels {
            self.set_deck_stems(DeckId::A, Some(levels), cx);
        }
        cx.notify();
    }

    /// Steps `step` ideas along, wrapping at either end, and puts that one
    /// on deck B.
    pub(crate) fn step_mashup_idea(&mut self, step: isize, cx: &mut Context<'_, Self>) {
        let count = self.decks.ideas.len();
        if count == 0 {
            return;
        }
        let position = match self.decks.idea_index {
            Some(position) => (position as isize + step).rem_euclid(count as isize) as usize,
            None if step < 0 => count - 1,
            None => 0,
        };
        self.load_mashup_idea(position, cx);
    }

    /// Shifts the pitch of `deck` by `semitones`, within the shifts the
    /// finder suggests and a little more.
    pub(crate) fn set_deck_shift(
        &mut self,
        deck: DeckId,
        semitones: i8,
        cx: &mut Context<'_, Self>,
    ) {
        let limit = euphoria_core::shift::MAXIMUM_SHIFT_SEMITONES;
        let semitones = semitones.clamp(-limit, limit);
        if self.decks.view(deck).shift_semitones == semitones {
            return;
        }
        self.decks.view_mut(deck).shift_semitones = semitones;
        self.decks.send(DeckCommand::SetShift { deck, semitones });
        if deck == DeckId::A && self.decks.mode == DeckMode::Mashup {
            self.refresh_suggestions();
        }
        cx.notify();
    }

    /// Plays the stems of `deck` at `levels`, or the whole track for
    /// `None`. Changing between the two opens the deck's sound again where
    /// it is, so it carries on in time.
    pub(crate) fn set_deck_stems(
        &mut self,
        deck: DeckId,
        levels: Option<[f32; 4]>,
        cx: &mut Context<'_, Self>,
    ) {
        let view = self.decks.view(deck);
        if view.stem_files.is_none() || view.track_index.is_none() {
            return;
        }
        let use_stems = levels.is_some();
        let reopen = view.use_stems != use_stems;
        let playing = view.playing;
        let position = self.decks.position_seconds(deck);
        let view = self.decks.view_mut(deck);
        view.use_stems = use_stems;
        if let Some(levels) = levels {
            view.stem_levels = levels;
            apply_stem_levels(view);
        }
        if reopen {
            self.open_deck_source(deck, position, playing, cx);
        }
        cx.notify();
    }

    /// Sets the level of one stem of `deck`, from 0 to 1.
    pub(crate) fn set_deck_stem_level(
        &mut self,
        deck: DeckId,
        stem: Stem,
        level: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(slot) = Stem::ALL.iter().position(|each| *each == stem) else {
            return;
        };
        let ranked_part = self.reference_part();
        self.decks.pairing.adjust(side_of(deck));
        let view = self.decks.view_mut(deck);
        view.stem_levels[slot] = level.clamp(0.0, 1.0);
        view.stem_mix.set_level(stem, view.stem_levels[slot]);
        if self.decks.mode == DeckMode::Mashup && self.reference_part() != ranked_part {
            self.refresh_suggestions();
        }
        cx.notify();
    }

    /// The layers of the mashup on the decks: each deck from the downbeat
    /// at or before where it is, at its speed, shift, fader and stems.
    pub(crate) fn mashup_layers(&self) -> Option<Vec<MashupLayer>> {
        let mut layers = Vec::with_capacity(2);
        for deck in DeckId::BOTH {
            layers.push(self.mashup_deck(deck)?.layer());
        }
        Some(layers)
    }

    /// One deck as a layer of the mashup: from the downbeat at or before
    /// where it is, at its speed, shift, fader and stems.
    fn mashup_deck(&self, deck: DeckId) -> Option<MashupDeck> {
        let view = self.decks.view(deck);
        let path = view.path.clone()?;
        view.problem.is_none().then_some(())?;
        Some(MashupDeck {
            path,
            stems: view.stem_files.clone(),
            stem_levels: view.use_stems.then_some(view.stem_levels),
            position_seconds: self.decks.position_seconds(deck),
            grid: view
                .grid
                .map(|grid| (grid.first_downbeat_seconds, grid.bpm)),
            rate: view.rate,
            shift_semitones: view.shift_semitones,
            gain: view.volume,
        })
    }

    /// Asks where to save the mashup on the decks, then renders it there
    /// off the main thread.
    pub(crate) fn export_mashup(&mut self, cx: &mut Context<'_, Self>) {
        let Some(layers) = self.mashup_layers() else {
            self.notice = vec!["Load a track on both decks to export a mashup.".to_string()];
            cx.notify();
            return;
        };
        let library = self.session.library();
        let title = |deck: DeckId| {
            self.decks
                .view(deck)
                .track_index
                .and_then(|index| library.track(index))
                .map(|track| track.title().to_string())
                .unwrap_or_default()
        };
        let name = euphoria_core::mashup::suggested_file_name(&title(DeckId::A), &title(DeckId::B));
        let directory = self
            .decks
            .view(DeckId::A)
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let chosen = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn(async move |this, cx| {
            let destination = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| {
                        this.notice = vec![format!("Could not open the save dialog: {error:#}")];
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let running = this
                .update(cx, |this, cx| {
                    this.notice = vec!["Rendering the mashup…".to_string()];
                    this.begin_background_job("Rendering the mashup", cx)
                })
                .ok();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    // The save dialog has already asked whether to replace a
                    // file of that name.
                    write_mashup(&layers, None, &destination, ExistingOutput::Replace)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(running) = running {
                    this.background_jobs.finish(running);
                }
                match outcome {
                    Ok(written) => {
                        if this
                            .notice
                            .first()
                            .is_some_and(|notice| notice.starts_with("Rendering"))
                            && this.notice.len() == 1
                        {
                            this.notice.clear();
                        }
                        let seconds = written.frames as f32
                            / euphoria_core::mashup::MASHUP_SAMPLE_RATE as f32;
                        let turned_down = if written.gain < 1.0 {
                            format!(
                                "Turned down {:.1} dB to keep it from clipping.",
                                -20.0 * written.gain.log10()
                            )
                        } else {
                            String::new()
                        };
                        this.show_toast_with_detail(
                            format!("Saved the mashup, {}", crate::format::duration(seconds)),
                            turned_down,
                            Some(crate::toast::ToastAction::Reveal(written.path.clone())),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.notice =
                            vec![format!("Could not export the mashup: {}", error.chain())];
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Works out where the mashup on the two decks lines up, from their
    /// bars, sections and stem levels, and ranks the lineups. Cached on
    /// the decks like the other mashup state; called when a deck loads or
    /// its stems become known, never from the render path.
    pub(crate) fn refresh_mashup_lineups(&mut self, cx: &mut Context<'_, Self>) {
        self.decks.lineups.clear();
        self.decks.lineup_lanes = None;
        self.decks.selected_lineup = None;
        self.decks.lineup_generation += 1;
        if self.decks.mode != DeckMode::Mashup {
            return;
        }
        let library = self.session.library();
        let input = |deck: DeckId| {
            let view = self.decks.view(deck);
            let track = view.track_index.and_then(|index| library.track(index))?;
            let analysis = track.analysis()?.clone();
            let grid = analysis.beat_grid?;
            let sections = sections_from_cues(&track.cues().cues, &grid);
            Some(LaneInput {
                analysis,
                grid,
                sections,
                stem_files: view.stem_files.clone(),
            })
        };
        let (Some(deck_a), Some(deck_b)) = (input(DeckId::A), input(DeckId::B)) else {
            return;
        };
        let generation = self.decks.lineup_generation;
        cx.spawn(async move |this, cx| {
            let measured = cx
                .background_executor()
                .spawn(async move { rank_lineups(&deck_a, &deck_b) })
                .await;
            this.update(cx, |this, cx| {
                if this.decks.lineup_generation != generation {
                    return;
                }
                let MeasuredLineups {
                    vocal_side,
                    lineups,
                    instrumental,
                    vocal,
                } = measured;
                this.decks.lineup_side = vocal_side;
                this.decks.lineups = lineups;
                this.decks.lineup_lanes = Some(Arc::new((instrumental, vocal)));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The lineups of the pair on the decks, with the lanes they were
    /// measured on, instrumental first.
    pub(crate) fn mashup_lineup_lanes(&self) -> Option<(&TrackLanes, &TrackLanes)> {
        let (instrumental, vocal) = &**self.decks.lineup_lanes.as_ref()?;
        Some((instrumental, vocal))
    }

    /// What the two tracks do in each bar of the shown lineup, one bar
    /// per cell. With no lineup chosen it follows the decks' current
    /// start positions.
    pub(crate) fn mashup_clash_timeline(&self) -> Option<Vec<BarState>> {
        let (instrumental, vocal) = self.mashup_lineup_lanes()?;
        let lineup = self.shown_lineup(instrumental, vocal)?;
        Some(clash_timeline(instrumental, vocal, &lineup))
    }

    /// The chosen lineup, or the one of the decks' current start
    /// positions when none is chosen.
    pub(crate) fn shown_lineup(
        &self,
        instrumental: &TrackLanes,
        vocal: &TrackLanes,
    ) -> Option<Lineup> {
        let lineups = &self.decks.lineups;
        let chosen = self
            .decks
            .selected_lineup
            .and_then(|index| lineups.get(index));
        let lineup = chosen.copied().or_else(|| {
            let bar_of = |deck: DeckId, track: &TrackLanes| {
                let view = self.decks.view(deck);
                let grid = view.grid?;
                let bars = ((self.decks.position_seconds(deck) - grid.first_downbeat_seconds)
                    / grid.bar_seconds())
                .floor()
                .max(0.0) as usize;
                Some(bars.min(track.bars.len().saturating_sub(1)))
            };
            let (vocal_deck, instrumental_deck) = lineup_decks(self.decks.lineup_side);
            let instrumental_start = bar_of(instrumental_deck, instrumental)?;
            let vocal_start = bar_of(vocal_deck, vocal)?;
            let timeline = current_timeline(instrumental, vocal, instrumental_start, vocal_start);
            Some(Lineup {
                vocal_side: self.decks.lineup_side,
                instrumental_start_bar: instrumental_start,
                vocal_start_bar: vocal_start,
                bars: timeline.len(),
                sung_bars: timeline
                    .iter()
                    .filter(|state| matches!(state, BarState::VocalSings | BarState::Both))
                    .count(),
                clash_bars: timeline
                    .iter()
                    .filter(|state| **state == BarState::Both)
                    .count(),
                phrase_aligned: false,
                score: 0.0,
            })
        })?;
        Some(lineup)
    }

    /// Separates the stems of whichever loaded deck has none, the action
    /// behind the line up list when the stems are missing.
    pub(crate) fn request_lineup_stems(&mut self, cx: &mut Context<'_, Self>) {
        for deck in DeckId::BOTH {
            let view = self.decks.view(deck);
            let wants_stems = view.stem_files.is_none();
            let path = view.path.clone();
            if wants_stems && let Some(path) = path {
                self.request_stems_of(path, cx);
            }
        }
        cx.notify();
    }

    /// Chooses lineup `index`: the decks move to its start bars and the
    /// export renders from there.
    pub(crate) fn select_mashup_lineup(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(lineup) = self.decks.lineups.get(index).copied() else {
            return;
        };
        self.decks.selected_lineup = Some(index);
        let (vocal_deck, instrumental_deck) = lineup_decks(self.decks.lineup_side);
        for (deck, bar) in [
            (vocal_deck, lineup.vocal_start_bar),
            (instrumental_deck, lineup.instrumental_start_bar),
        ] {
            let view = self.decks.view(deck);
            let Some(grid) = view.grid else {
                continue;
            };
            let seconds = grid.first_downbeat_seconds + bar as f64 * grid.bar_seconds();
            if view.loading || view.problem.is_some() {
                continue;
            }
            if self.decks.is_finished(deck) {
                self.open_deck_source(deck, seconds, false, cx);
            } else {
                self.decks.view_mut(deck).loop_bars = None;
                self.decks.send(DeckCommand::Seek { deck, seconds });
            }
        }
        cx.notify();
    }

    /// Plays both decks together, deck B's downbeats on deck A's.
    pub(crate) fn play_mashup(&mut self, cx: &mut Context<'_, Self>) {
        for deck in DeckId::BOTH {
            let view = self.decks.view(deck);
            if view.loading || view.track_index.is_none() || view.problem.is_some() {
                return;
            }
        }
        for deck in DeckId::BOTH {
            if self.decks.view(deck).playing {
                continue;
            }
            self.start_deck(deck);
        }
        self.follow_decks(cx);
        cx.notify();
    }
}

/// The decks of the vocal and the instrumental track of lineups whose vocal
/// track is `vocal_side`: deck A holds the reference, deck B the candidate.
fn lineup_decks(vocal_side: Side) -> (DeckId, DeckId) {
    match vocal_side {
        Side::Candidate => (DeckId::B, DeckId::A),
        Side::Reference => (DeckId::A, DeckId::B),
    }
}

/// What the lanes of one mashup deck are built from, taken from the app so
/// the stems can be measured on a background thread.
struct LaneInput {
    analysis: TrackAnalysis,
    grid: BeatGrid,
    sections: Vec<PlanSection>,
    stem_files: Option<StemFiles>,
}

impl LaneInput {
    /// The lanes of the track, with its stems measured when it has them.
    fn lanes(&self) -> TrackLanes {
        let levels = self
            .stem_files
            .as_ref()
            .and_then(|files| measure_stem_levels(files).ok());
        TrackLanes::of(
            &PlanTrack {
                analysis: &self.analysis,
                sections: &self.sections,
                energy: &[],
                stems: levels.as_ref(),
            },
            &self.grid,
        )
    }
}

/// The lineups of the two decks, with the lanes they were ranked on, the
/// instrumental track's first.
struct MeasuredLineups {
    vocal_side: Side,
    lineups: Vec<Lineup>,
    instrumental: TrackLanes,
    vocal: TrackLanes,
}

/// Measures both decks and ranks where the vocal track lines up over the
/// other. The deck whose stems sing more carries the vocals; a tie leaves
/// deck B as the vocal track, as the mashup finder pairs them.
fn rank_lineups(deck_a: &LaneInput, deck_b: &LaneInput) -> MeasuredLineups {
    let lanes_a = deck_a.lanes();
    let lanes_b = deck_b.lanes();
    let sung_bars = |track: &TrackLanes| {
        track
            .bars
            .iter()
            .filter(|bar| bar.vocals == Presence::Present)
            .count()
    };
    let (vocal_side, instrumental, vocal) = if sung_bars(&lanes_a) > sung_bars(&lanes_b) {
        (Side::Reference, lanes_b, lanes_a)
    } else {
        (Side::Candidate, lanes_a, lanes_b)
    };
    let lineups = mashup_lineups(&instrumental, &vocal, vocal_side, LINEUP_LIMIT);
    MeasuredLineups {
        vocal_side,
        lineups,
        instrumental,
        vocal,
    }
}

#[cfg(test)]
mod tests {
    use euphoria_core::harmony::{INSTRUMENTAL_ONLY, VOCALS_ONLY};

    use super::*;

    fn idea(layering: Option<Layering>) -> MashupIdea {
        let key: Key = "8A".parse().unwrap();
        MashupIdea {
            track_index: 0,
            key: KeyFit {
                key,
                shift_semitones: 0,
                shifted_key: key,
                relation: euphoria_core::Relation::Same,
            },
            tempo: TempoFit {
                difference_percent: 0.0,
                scaling: euphoria_core::TempoScaling::Direct,
            },
            layering,
            reasons: Vec::new(),
        }
    }

    #[test]
    fn an_idea_puts_one_tracks_vocals_over_the_others_instrumental() {
        let candidate_vocals = idea(Some(Layering::VocalsOver {
            vocals_from: Side::Candidate,
            collision: 0.1,
            instrumental_has_vocals: true,
        }));
        assert_eq!(
            candidate_vocals.stem_levels(),
            [Some(INSTRUMENTAL_ONLY), Some(VOCALS_ONLY)]
        );
        let reference_vocals = idea(Some(Layering::VocalsOver {
            vocals_from: Side::Reference,
            collision: 0.1,
            instrumental_has_vocals: false,
        }));
        assert_eq!(
            reference_vocals.stem_levels(),
            [Some(VOCALS_ONLY), Some(INSTRUMENTAL_ONLY)]
        );
        assert_eq!(idea(None).stem_levels(), [None, None]);
        assert_eq!(
            idea(Some(Layering::Instrumentals { collision: 0.2 })).stem_levels(),
            [None, None]
        );
    }
}
