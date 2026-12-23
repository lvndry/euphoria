// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ranking the tracks that work layered over a chosen one, playing at the
//! same time rather than one after the other.
//!
//! Two layered tracks sound together for as long as the mashup lasts, so
//! the key has to fit far more closely than for a mix: only keys that share
//! all or six of their seven notes count, possibly after shifting the
//! candidate's pitch by a semitone or two. The candidate's tempo is
//! stretched to the chosen track's, so it has to be close enough to stretch
//! without sounding worked. When both tracks have been separated into
//! stems, the vocals of one are checked against the instruments of the
//! other: a voice over instruments that sit in the same range collides.
//!
//! Following the decks, the chosen track is called A and a candidate B.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::mix::{
    BpmRange, EnergyRange, MixTrack, TempoFit, TempoScaling, TrackFeatures, pool_fits, tempo_fit,
    usable_bpm, usable_energy,
};
use super::relation::Relation;
use crate::key::Key;

/// The furthest [`MashupOptions::default`] shifts a candidate's key, in
/// semitones either way.
pub const DEFAULT_MAX_KEY_SHIFT: i8 = 2;

/// The largest tempo difference, in percent, that
/// [`MashupOptions::default`] stretches a candidate across.
pub const DEFAULT_MASHUP_TEMPO_PERCENT: f32 = 8.0;

/// The frequency bands a [`StemPresence`] measures, an octave each.
pub const STEM_BANDS: usize = 8;

/// The lower edge of each band in hertz, and the upper edge of the last:
/// octaves centred from 63 Hz to 8 kHz.
pub const STEM_BAND_EDGES_HZ: [f32; STEM_BANDS + 1] = [
    44.0, 88.0, 177.0, 355.0, 710.0, 1_420.0, 2_840.0, 5_680.0, 11_360.0,
];

/// The share of the track a stem has to sound in for a track to count as
/// having it.
const PRESENT_FRACTION: f32 = 0.2;

/// The share of the track's energy the drums, bass and other stems need
/// together for its instrumental to carry a mashup.
const FULL_INSTRUMENTAL_SHARE: f32 = 0.4;

/// How one separated stem of a track sounds over the whole track.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StemPresence {
    /// The stem's share of the energy of all four stems, 0 to 1.
    pub share: f32,
    /// The share of the track's length in which the stem is clearly heard,
    /// 0 to 1.
    pub active_fraction: f32,
    /// Where the stem's energy lies, over the octaves of
    /// [`STEM_BAND_EDGES_HZ`], summing to 1, or all 0 for a silent stem.
    pub bands: [f32; STEM_BANDS],
}

impl StemPresence {
    /// True when the stem sounds in a fair part of the track.
    pub fn is_present(&self) -> bool {
        self.active_fraction >= PRESENT_FRACTION
    }
}

/// How the four stems of a separated track sound, enough to tell whether
/// its vocals would collide with another track's instruments.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StemProfile {
    /// The drums and percussion.
    pub drums: StemPresence,
    /// The bass.
    pub bass: StemPresence,
    /// Everything that is not vocals, drums or bass: chords, leads, pads.
    pub other: StemPresence,
    /// The lead and backing vocals.
    pub vocals: StemPresence,
}

impl StemProfile {
    /// True when the track has a vocal worth lifting as an a cappella.
    pub fn has_vocals(&self) -> bool {
        self.vocals.is_present()
    }

    /// The drums, bass and other stems' share of the energy together.
    pub fn instrumental_share(&self) -> f32 {
        self.drums.share + self.bass.share + self.other.share
    }

    /// True when the track without its vocals still carries a mashup.
    pub fn has_full_instrumental(&self) -> bool {
        self.instrumental_share() >= FULL_INSTRUMENTAL_SHARE
    }
}

/// What the finder needs to know about a track: its key, tempo and energy,
/// and the profile of its stems when it has been separated.
pub trait MashupTrack: MixTrack {
    /// The profile of the track's stems, or `None` when it has not been
    /// separated.
    fn stem_profile(&self) -> Option<&StemProfile> {
        None
    }
}

impl<Track: MashupTrack + ?Sized> MashupTrack for &Track {
    fn stem_profile(&self) -> Option<&StemProfile> {
        (**self).stem_profile()
    }
}

impl MashupTrack for TrackFeatures {}

/// Which candidates count as layering over the reference track.
#[derive(Debug, Clone, PartialEq)]
pub struct MashupOptions {
    /// The key relations that count, after any shift. Only relations
    /// between keys that share most of their notes suit layering.
    pub relations: Vec<Relation>,
    /// The furthest the candidate's key may be shifted, in semitones either
    /// way. 0 allows no shift.
    pub max_key_shift: i8,
    /// The largest tempo difference the candidate is stretched across, in
    /// percent of the reference tempo.
    pub max_tempo_difference_percent: f32,
    /// Whether a candidate at about half or double the reference tempo
    /// counts.
    pub allow_half_and_double_tempo: bool,
    /// The tempo of the candidates in beats per minute, or `None` for any
    /// tempo. A candidate's own tempo must lie in the range; one without a
    /// tempo is left out, as it cannot be checked.
    pub bpm_range: Option<BpmRange>,
    /// The energy of the candidates, on the scale the tracks are rated on,
    /// or `None` for any energy. A candidate's energy must lie in the
    /// range; one without an energy is left out of a pool narrowed to one.
    pub energy_range: Option<EnergyRange>,
    /// The part of the reference track the user chose to play, when they
    /// chose its vocals or its instrumental. Candidates whose stems let the
    /// other part go with it rank higher.
    pub reference_part: Option<StemPart>,
}

impl Default for MashupOptions {
    /// Same, relative and adjacent keys, shifting up to two semitones,
    /// within 8 percent of the reference tempo, at half or double too.
    fn default() -> Self {
        Self {
            relations: vec![Relation::Same, Relation::Relative, Relation::Adjacent],
            max_key_shift: DEFAULT_MAX_KEY_SHIFT,
            max_tempo_difference_percent: DEFAULT_MASHUP_TEMPO_PERCENT,
            allow_half_and_double_tempo: true,
            bpm_range: None,
            energy_range: None,
            reference_part: None,
        }
    }
}

/// How the candidate's key fits the reference's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyFit {
    /// The candidate's own key.
    pub key: Key,
    /// Semitones to shift the candidate by, 0 for none.
    pub shift_semitones: i8,
    /// The candidate's key after the shift.
    pub shifted_key: Key,
    /// How the shifted key relates to the reference key.
    pub relation: Relation,
}

/// Which of the two tracks a part comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    /// The reference track, A.
    Reference,
    /// The candidate track, B.
    Candidate,
}

impl Side {
    /// The other track.
    pub fn other(self) -> Side {
        match self {
            Side::Reference => Side::Candidate,
            Side::Candidate => Side::Reference,
        }
    }

    /// The deck letter of the track: A for the reference, B for the
    /// candidate.
    pub fn letter(self) -> &'static str {
        match self {
            Side::Reference => "A",
            Side::Candidate => "B",
        }
    }
}

/// The levels of the stems, in the order drums, bass, other, vocals, that
/// leave only the vocals.
pub const VOCALS_ONLY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// The levels of the stems, in the order drums, bass, other, vocals, that
/// leave everything but the vocals.
pub const INSTRUMENTAL_ONLY: [f32; 4] = [1.0, 1.0, 1.0, 0.0];

/// What a track plays in a mashup: the whole track, its vocals alone or
/// everything but its vocals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StemPart {
    /// The whole track.
    Full,
    /// The vocals stem alone.
    Vocals,
    /// The drums, bass and other stems, without the vocals.
    Instrumental,
}

impl StemPart {
    /// The stem levels the part plays, in the order drums, bass, other,
    /// vocals, or `None` for the whole track.
    pub fn levels(self) -> Option<[f32; 4]> {
        match self {
            StemPart::Full => None,
            StemPart::Vocals => Some(VOCALS_ONLY),
            StemPart::Instrumental => Some(INSTRUMENTAL_ONLY),
        }
    }

    /// The part stem levels play, when they are exactly one of the parts.
    /// Levels set by hand to anything else are no part.
    pub fn of_levels(levels: Option<[f32; 4]>) -> Option<StemPart> {
        match levels {
            None => Some(StemPart::Full),
            Some(VOCALS_ONLY) => Some(StemPart::Vocals),
            Some(INSTRUMENTAL_ONLY) => Some(StemPart::Instrumental),
            Some(_) => None,
        }
    }

    /// The part the other track plays to go with this one: the
    /// instrumental under vocals, vocals over an instrumental. The whole
    /// track asks nothing of the other.
    pub fn partner(self) -> Option<StemPart> {
        match self {
            StemPart::Full => None,
            StemPart::Vocals => Some(StemPart::Instrumental),
            StemPart::Instrumental => Some(StemPart::Vocals),
        }
    }

    /// The lowercase name, as the command line and JSON write it.
    pub fn name(self) -> &'static str {
        match self {
            StemPart::Full => "full",
            StemPart::Vocals => "vocals",
            StemPart::Instrumental => "instrumental",
        }
    }
}

/// The parts of the reference and the candidate when only some were
/// chosen: a side left open takes the partner of the other side's part, so
/// vocals on one track bring the instrumental of the other and the other
/// way round. A side with no chosen part and no partner to take stays
/// `None`.
pub fn pair_parts(
    reference: Option<StemPart>,
    candidate: Option<StemPart>,
) -> [Option<StemPart>; 2] {
    match (reference, candidate) {
        (Some(reference), None) => [Some(reference), reference.partner()],
        (None, Some(candidate)) => [candidate.partner(), Some(candidate)],
        (reference, candidate) => [reference, candidate],
    }
}

/// Keeps the parts of two decks paired: when the user sets one deck to its
/// vocals, the other deck plays its instrumental, and the other way round.
///
/// A deck the user set by hand, its part or one of its stem levels, is
/// never switched automatically, until a new track is loaded on it. So a
/// choice made on the other deck after an automatic switch stays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StemPairing {
    set_by_hand: [bool; 2],
}

impl StemPairing {
    /// Notes that the user set `side` to `part`, and returns the part the
    /// other deck switches to, if any.
    pub fn choose(&mut self, side: Side, part: StemPart) -> Option<StemPart> {
        self.set_by_hand[slot(side)] = true;
        let partner = part.partner()?;
        (!self.set_by_hand[slot(side.other())]).then_some(partner)
    }

    /// Notes that the user changed the sound of `side` by hand some other
    /// way, such as one stem's level.
    pub fn adjust(&mut self, side: Side) {
        self.set_by_hand[slot(side)] = true;
    }

    /// Notes that a new track went on `side`: it may be switched again.
    pub fn load(&mut self, side: Side) {
        self.set_by_hand[slot(side)] = false;
    }

    /// True when the user set `side` by hand since its track was loaded.
    pub fn is_set_by_hand(&self, side: Side) -> bool {
        self.set_by_hand[slot(side)]
    }
}

fn slot(side: Side) -> usize {
    match side {
        Side::Reference => 0,
        Side::Candidate => 1,
    }
}

/// True when `genre` contains `wanted`, ignoring case, or when nothing is
/// wanted. A track without a genre is out of a pool narrowed to one.
pub fn genre_fits(wanted: Option<&str>, genre: Option<&str>) -> bool {
    let Some(wanted) = wanted.map(str::trim).filter(|wanted| !wanted.is_empty()) else {
        return true;
    };
    let wanted = wanted.to_lowercase();
    genre.is_some_and(|genre| genre.to_lowercase().contains(&wanted))
}

/// How two separated tracks layer, from their stems.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layering {
    /// The vocals of one track over the instrumental of the other.
    VocalsOver {
        /// The track whose vocals are on top.
        vocals_from: Side,
        /// How much the vocals share their range with the instrumental's
        /// chords and leads: 0 for not at all, 1 for entirely.
        collision: f32,
        /// True when the instrumental's own vocals have to be muted for
        /// room.
        instrumental_has_vocals: bool,
    },
    /// Neither track has vocals: the instruments of both play together.
    Instrumentals {
        /// How much the two tracks' chords and leads share their range,
        /// 0 to 1.
        collision: f32,
    },
}

impl Layering {
    /// The parts the reference and the candidate play, in that order: the
    /// vocals of one over the instrumental of the other, or both whole.
    pub fn parts(&self) -> [StemPart; 2] {
        match self {
            Layering::VocalsOver {
                vocals_from: Side::Candidate,
                ..
            } => [StemPart::Instrumental, StemPart::Vocals],
            Layering::VocalsOver {
                vocals_from: Side::Reference,
                ..
            } => [StemPart::Vocals, StemPart::Instrumental],
            Layering::Instrumentals { .. } => [StemPart::Full, StemPart::Full],
        }
    }

    /// How much the layered parts share their range, 0 to 1.
    pub fn collision(&self) -> f32 {
        match self {
            Layering::VocalsOver { collision, .. } | Layering::Instrumentals { collision } => {
                *collision
            }
        }
    }
}

/// A candidate that layers over the reference track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MashupMatch<'candidates, Track> {
    /// The candidate track.
    pub track: &'candidates Track,
    /// How its key fits, with the shift it needs.
    pub key: KeyFit,
    /// How its tempo is stretched to the reference tempo.
    pub tempo: TempoFit,
    /// The candidate's energy, when known.
    pub energy: Option<f32>,
    /// The candidate's energy minus the reference's, when both are known.
    pub energy_difference: Option<f32>,
    /// How the two layer, when both have been separated into stems.
    pub layering: Option<Layering>,
    /// The cost the ranking orders by, lowest best.
    pub cost: f32,
}

impl<Track> MashupMatch<'_, Track> {
    /// Why the candidate was suggested, one reason per part of the match,
    /// key first.
    pub fn reasons(&self) -> Vec<MashupReason> {
        let mut reasons = vec![MashupReason::Key(self.key), MashupReason::Tempo(self.tempo)];
        reasons.push(match self.layering {
            Some(layering) => MashupReason::Stems(layering),
            None => MashupReason::StemsUnknown,
        });
        if let Some((energy, difference)) = self.energy.zip(self.energy_difference) {
            reasons.push(MashupReason::Energy { energy, difference });
        }
        reasons
    }
}

/// One reason a candidate layers over the reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MashupReason {
    /// The key fits, possibly after a shift.
    Key(KeyFit),
    /// The tempo is close enough to stretch.
    Tempo(TempoFit),
    /// How the stems of the two layer.
    Stems(Layering),
    /// At least one of the tracks has not been separated, so the stems
    /// were not compared.
    StemsUnknown,
    /// How the candidate's energy compares with the reference's.
    Energy {
        /// The candidate's energy.
        energy: f32,
        /// The candidate's energy minus the reference's.
        difference: f32,
    },
}

impl MashupReason {
    /// The reason as a sentence, naming keys with `key_name` so a front end
    /// can use the notation its user chose.
    pub fn describe(&self, key_name: impl Fn(&Key) -> String) -> String {
        match self {
            MashupReason::Key(fit) => {
                let relation = match fit.relation {
                    Relation::Same => "the same key as A".to_string(),
                    Relation::Relative => "A's relative key, with the same notes".to_string(),
                    Relation::Adjacent => "next to A's key, sharing six of seven notes".to_string(),
                    other => format!("{} with A", other.label().to_lowercase()),
                };
                if fit.shift_semitones == 0 {
                    format!("{} is {relation}", key_name(&fit.key))
                } else {
                    let semitones = fit.shift_semitones.unsigned_abs();
                    format!(
                        "Shift B {} {semitones} semitone{}: {} becomes {}, {relation}",
                        if fit.shift_semitones > 0 {
                            "up"
                        } else {
                            "down"
                        },
                        if semitones == 1 { "" } else { "s" },
                        key_name(&fit.key),
                        key_name(&fit.shifted_key),
                    )
                }
            }
            MashupReason::Tempo(fit) => {
                let difference = fit.difference_percent;
                let stretch = if difference.abs() < 0.05 {
                    "same tempo, no stretch".to_string()
                } else {
                    format!(
                        "stretched {:.1}% {} to A's tempo",
                        difference.abs(),
                        if difference > 0.0 { "down" } else { "up" }
                    )
                };
                match fit.scaling {
                    TempoScaling::Direct => capitalised(&stretch),
                    TempoScaling::HalfTempo => format!("Half tempo, counted double: {stretch}"),
                    TempoScaling::DoubleTempo => format!("Double tempo, counted half: {stretch}"),
                }
            }
            MashupReason::Stems(Layering::VocalsOver {
                vocals_from,
                collision,
                instrumental_has_vocals,
            }) => {
                let instrumental = vocals_from.other().letter();
                let overlap = describe_overlap(*collision);
                let muted = if *instrumental_has_vocals {
                    format!(", with {instrumental}'s own vocals muted")
                } else {
                    format!(", and {instrumental} has no vocals of its own")
                };
                format!(
                    "Vocals of {} over the instrumental of {instrumental}{muted}; {overlap}",
                    vocals_from.letter()
                )
            }
            MashupReason::Stems(Layering::Instrumentals { collision }) => format!(
                "Neither has vocals, so the instruments layer; {}",
                describe_overlap(*collision)
            ),
            MashupReason::StemsUnknown => {
                "Stems not compared: separate both tracks to check vocals against instruments"
                    .to_string()
            }
            MashupReason::Energy { energy, difference } => {
                format!(
                    "Energy {} against A",
                    super::energy_move(*energy, *difference)
                )
            }
        }
    }
}

impl fmt::Display for MashupReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.describe(Key::camelot))
    }
}

fn describe_overlap(collision: f32) -> String {
    let percent = (collision * 100.0).round();
    if collision < 0.35 {
        format!("they sit in different ranges ({percent:.0}% overlap)")
    } else if collision < 0.6 {
        format!("their ranges overlap in part ({percent:.0}%)")
    } else {
        format!("their ranges collide ({percent:.0}% overlap)")
    }
}

fn capitalised(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// How much each part weighs in the ranking. One step of key relation, from
/// same to relative to adjacent, weighs as much as two points of tempo
/// difference in percent; a semitone of shift costs a little more, since
/// shifting changes the sound.
const RELATION_STEP: f32 = 2.0;
const SHIFT_SEMITONE: f32 = 2.5;
const TEMPO_PERCENT: f32 = 1.0;
const SCALED_TEMPO: f32 = 1.5;
const ENERGY_POINT: f32 = 0.5;
const UNKNOWN_ENERGY: f32 = 0.75;
/// A full collision of the layered ranges costs this much.
const COLLISION: f32 = 6.0;
/// Muting a track's vocals leaves traces of them behind.
const MUTED_VOCALS: f32 = 1.0;
/// Two instrumentals layered also double their drums and bass.
const INSTRUMENTALS: f32 = 2.0;
/// The cost of not knowing how the stems layer: between a good and a poor
/// layering.
const UNKNOWN_LAYERING: f32 = 3.0;
/// The cost of a candidate whose stems cannot go with the part the user
/// chose for the reference.
const UNPAIRED_PART: f32 = 4.0;

/// The candidates that layer over `reference`, best first, with the reasons
/// each one was kept in [`MashupMatch::reasons`].
///
/// A candidate is kept when its key, shifted by at most
/// [`MashupOptions::max_key_shift`] semitones, has one of
/// [`MashupOptions::relations`] to the reference key, and its tempo is
/// within [`MashupOptions::max_tempo_difference_percent`] of the reference
/// tempo. Layered tracks have to be beatmatched, so candidates without a
/// tempo are left out, as is everything when the reference has no key or
/// no tempo. Of the shifts that fit, the one with the smoothest relation
/// for the least shift is chosen.
///
/// The order weighs the key relation and shift, the stretch, how the stems
/// layer when both tracks have a [`StemProfile`], and the energy
/// difference. Candidates that tie keep the order they were given in.
/// A caller ranking a library against one of its own tracks leaves that
/// track out of `candidates`.
pub fn mashups_for<'candidates, Reference, Candidate>(
    reference: &Reference,
    candidates: impl IntoIterator<Item = &'candidates Candidate>,
    options: &MashupOptions,
) -> Vec<MashupMatch<'candidates, Candidate>>
where
    Reference: MashupTrack + ?Sized,
    Candidate: MashupTrack + 'candidates,
{
    let Some(reference_key) = reference.key() else {
        return Vec::new();
    };
    let Some(reference_bpm) = usable_bpm(reference.bpm()) else {
        return Vec::new();
    };
    let reference_energy = usable_energy(reference.energy());
    let reference_profile = reference.stem_profile();

    let mut ranked: Vec<MashupMatch<'candidates, Candidate>> = candidates
        .into_iter()
        .filter(|candidate| pool_fits(candidate, options.bpm_range, options.energy_range))
        .filter_map(|candidate| {
            let key = key_fit(&reference_key, &candidate.key()?, options)?;
            let tempo = tempo_fit(
                reference_bpm,
                usable_bpm(candidate.bpm())?,
                options.max_tempo_difference_percent,
                options.allow_half_and_double_tempo,
            )?;
            let energy = usable_energy(candidate.energy());
            let energy_difference = energy
                .zip(reference_energy)
                .map(|(candidate_energy, reference_energy)| candidate_energy - reference_energy);
            let layered = reference_profile.zip(candidate.stem_profile()).map(
                |(reference_profile, candidate_profile)| {
                    layering_with(reference_profile, candidate_profile, options.reference_part)
                },
            );
            let mut found = MashupMatch {
                track: candidate,
                key,
                tempo,
                energy,
                energy_difference,
                layering: layered.map(|(layering, _)| layering),
                cost: 0.0,
            };
            let keeps_part = layered.is_none_or(|(_, keeps_part)| keeps_part);
            found.cost = cost(&found) + if keeps_part { 0.0 } else { UNPAIRED_PART };
            Some(found)
        })
        .collect();
    ranked.retain(|found| found.cost.is_finite());
    ranked.sort_by(|first, second| first.cost.total_cmp(&second.cost));
    ranked
}

/// What an idea has to say for its order to be spread over the key shifts:
/// the shift it asks for, in semitones.
pub trait IdeaShift {
    /// The key shift the idea asks for.
    fn key_shift_semitones(&self) -> i8;
}

impl<Track> IdeaShift for MashupMatch<'_, Track> {
    fn key_shift_semitones(&self) -> i8 {
        self.key.shift_semitones
    }
}

/// The furthest key shift the idea order spreads over, in semitones: the
/// bucket of a shift further out is that of this many.
const SHUFFLE_SHIFT_BUCKETS: i8 = 2;

/// The next value of a splitmix64 generator: a small mixing function that
/// turns a counter into a well spread number.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mixed = *state;
    let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mixed ^ (mixed >> 31)
}

/// The seed to shuffle the ideas with after `seed`: one step of the same
/// generator the shuffle draws its order from, so a front end can ask for a
/// new order without a clock.
pub fn next_idea_seed(seed: u64) -> u64 {
    let mut state = seed;
    splitmix64(&mut state)
}

/// Shuffles `ideas` into a new order from `seed`, keeping the ranked order
/// when `seed` is 0.
///
/// The ideas are split into buckets by the key shift they ask for, none,
/// one or two semitones, and a shift further out counts as two. The ideas
/// inside a bucket are shuffled, and the buckets are then emptied one idea
/// each in turn, the smallest shift first, so a shuffle spreads the shifts
/// evenly instead of clustering them. The same seed always gives the same
/// order, and no idea is lost or kept twice.
pub fn shuffle_ideas<Match: IdeaShift>(ideas: &mut Vec<Match>, seed: u64) {
    if seed == 0 {
        return;
    }
    let buckets_limit = SHUFFLE_SHIFT_BUCKETS as usize;
    let mut buckets: Vec<Vec<Match>> = (0..=buckets_limit).map(|_| Vec::new()).collect();
    for idea in std::mem::take(ideas) {
        let shift = idea.key_shift_semitones().unsigned_abs();
        let bucket = (shift as usize).min(buckets_limit);
        buckets[bucket].push(idea);
    }
    let mut state = seed;
    for bucket in &mut buckets {
        for position in (1..bucket.len()).rev() {
            let chosen = (splitmix64(&mut state) % (position as u64 + 1)) as usize;
            bucket.swap(position, chosen);
        }
    }
    let mut shuffled = Vec::with_capacity(buckets.iter().map(Vec::len).sum());
    let mut left = buckets.len();
    while left > 0 {
        left = 0;
        for bucket in &mut buckets {
            if let Some(idea) = bucket.pop() {
                shuffled.push(idea);
                left += 1;
            }
        }
    }
    *ideas = shuffled;
}

/// The best fit of `candidate` to `reference` within the shifts allowed:
/// the smoothest relation for the least shift, no shift and downward shifts
/// first among equals.
fn key_fit(reference: &Key, candidate: &Key, options: &MashupOptions) -> Option<KeyFit> {
    let reach = options.max_key_shift.clamp(0, 6);
    let mut shifts = vec![0_i8];
    for step in 1..=reach {
        shifts.push(-step);
        shifts.push(step);
    }
    shifts
        .into_iter()
        .filter_map(|shift| {
            let shifted_key = candidate.transposed(shift);
            let relation = layering_relation(reference, &shifted_key)?;
            options.relations.contains(&relation).then_some(KeyFit {
                key: *candidate,
                shift_semitones: shift,
                shifted_key,
                relation,
            })
        })
        .min_by(|first, second| key_cost(first).total_cmp(&key_cost(second)))
}

/// How two keys relate for layering, where neither comes after the other:
/// the smoother of the two directions.
fn layering_relation(first: &Key, second: &Key) -> Option<Relation> {
    match (first.relation_to(second), second.relation_to(first)) {
        (Some(forward), Some(backward)) => Some(forward.min(backward)),
        (forward, backward) => forward.or(backward),
    }
}

fn relation_rank(relation: Relation) -> f32 {
    match relation {
        Relation::Same => 0.0,
        Relation::Relative => 1.0,
        Relation::Adjacent => 2.0,
        Relation::Diagonal => 3.0,
        Relation::EnergyBoost => 4.0,
        Relation::MoodChange => 5.0,
        Relation::SemitoneBoost => 6.0,
    }
}

fn key_cost(fit: &KeyFit) -> f32 {
    relation_rank(fit.relation) * RELATION_STEP
        + f32::from(fit.shift_semitones.unsigned_abs()) * SHIFT_SEMITONE
}

/// How the two separated tracks layer best with the reference playing
/// `reference_part`, and whether that part could be kept: vocals on the
/// reference ask for the candidate's instrumental, an instrumental for its
/// vocals. When the part cannot be kept the best layering is given anyway.
fn layering_with(
    reference: &StemProfile,
    candidate: &StemProfile,
    reference_part: Option<StemPart>,
) -> (Layering, bool) {
    let best = layering(reference, candidate);
    let vocals_from = match reference_part {
        Some(StemPart::Vocals) => Side::Reference,
        Some(StemPart::Instrumental) => Side::Candidate,
        Some(StemPart::Full) | None => return (best, true),
    };
    match vocals_over(reference, candidate, vocals_from) {
        Some(paired) => (paired, true),
        None => (best, false),
    }
}

/// The vocals of `vocals_from` over the instrumental of the other track,
/// when the one has vocals and the other a full instrumental.
fn vocals_over(
    reference: &StemProfile,
    candidate: &StemProfile,
    vocals_from: Side,
) -> Option<Layering> {
    let (vocal, instrumental) = match vocals_from {
        Side::Candidate => (candidate, reference),
        Side::Reference => (reference, candidate),
    };
    (vocal.has_vocals() && instrumental.has_full_instrumental()).then(|| Layering::VocalsOver {
        vocals_from,
        collision: overlap(&vocal.vocals.bands, &instrumental.other.bands),
        instrumental_has_vocals: instrumental.has_vocals(),
    })
}

/// How the two separated tracks layer best.
fn layering(reference: &StemProfile, candidate: &StemProfile) -> Layering {
    [Side::Candidate, Side::Reference]
        .into_iter()
        .filter_map(|vocals_from| vocals_over(reference, candidate, vocals_from))
        .min_by(|first, second| layering_cost(first).total_cmp(&layering_cost(second)))
        .unwrap_or_else(|| Layering::Instrumentals {
            collision: overlap(&reference.other.bands, &candidate.other.bands),
        })
}

/// The share of two band distributions they have in common, 0 to 1.
fn overlap(first: &[f32; STEM_BANDS], second: &[f32; STEM_BANDS]) -> f32 {
    first
        .iter()
        .zip(second)
        .map(|(first, second)| first.min(*second))
        .sum::<f32>()
        .clamp(0.0, 1.0)
}

fn layering_cost(layering: &Layering) -> f32 {
    match layering {
        Layering::VocalsOver {
            collision,
            instrumental_has_vocals,
            ..
        } => {
            collision * COLLISION
                + if *instrumental_has_vocals {
                    MUTED_VOCALS
                } else {
                    0.0
                }
        }
        Layering::Instrumentals { collision } => INSTRUMENTALS + collision * COLLISION,
    }
}

fn cost<Track>(found: &MashupMatch<'_, Track>) -> f32 {
    let tempo = found.tempo.difference_percent.abs() * TEMPO_PERCENT
        + if found.tempo.scaling == TempoScaling::Direct {
            0.0
        } else {
            SCALED_TEMPO
        };
    let energy = found
        .energy_difference
        .map_or(UNKNOWN_ENERGY, |difference| difference.abs() * ENERGY_POINT);
    let layering = found
        .layering
        .as_ref()
        .map_or(UNKNOWN_LAYERING, layering_cost);
    key_cost(&found.key) + tempo + energy + layering
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Default)]
    struct Separated {
        features: TrackFeatures,
        profile: Option<StemProfile>,
    }

    impl MixTrack for Separated {
        fn key(&self) -> Option<Key> {
            self.features.key
        }

        fn bpm(&self) -> Option<f32> {
            self.features.bpm
        }

        fn energy(&self) -> Option<f32> {
            self.features.energy
        }
    }

    impl MashupTrack for Separated {
        fn stem_profile(&self) -> Option<&StemProfile> {
            self.profile.as_ref()
        }
    }

    fn track(code: &str, bpm: f32) -> Separated {
        Separated {
            features: TrackFeatures {
                key: Some(code.parse().unwrap()),
                bpm: Some(bpm),
                energy: Some(6.0),
            },
            profile: None,
        }
    }

    fn band(index: usize) -> [f32; STEM_BANDS] {
        let mut bands = [0.0; STEM_BANDS];
        bands[index] = 1.0;
        bands
    }

    fn presence(share: f32, active_fraction: f32, centre_band: usize) -> StemPresence {
        StemPresence {
            share,
            active_fraction,
            bands: band(centre_band),
        }
    }

    /// A track whose chords and leads sit in `other_band`, with a vocal in
    /// `vocal_band` or none.
    fn profile(other_band: usize, vocal_band: Option<usize>) -> StemProfile {
        let vocals = match vocal_band {
            Some(band) => presence(0.3, 0.6, band),
            None => presence(0.0, 0.0, 0),
        };
        StemProfile {
            drums: presence(0.3, 0.9, 1),
            bass: presence(0.2, 0.9, 0),
            other: presence(0.2, 0.9, other_band),
            vocals,
        }
    }

    /// One idea for the track at `track`, asking for `shift` semitones,
    /// costing `cost` so the order is the one given.
    fn idea(shift: i8, cost: usize) -> MashupMatch<'static, Separated> {
        let candidate: &'static Separated = Box::leak(Box::new(track("8A", 124.0)));
        let key: Key = "8A".parse().unwrap();
        MashupMatch {
            track: candidate,
            key: KeyFit {
                key,
                shift_semitones: shift,
                shifted_key: key.transposed(shift),
                relation: Relation::Same,
            },
            tempo: TempoFit {
                difference_percent: 0.0,
                scaling: TempoScaling::Direct,
            },
            energy: None,
            energy_difference: None,
            layering: None,
            cost: cost as f32,
        }
    }

    /// Twelve ideas asking for none, one and two semitones, four each, in a
    /// known order.
    fn spread() -> Vec<MashupMatch<'static, Separated>> {
        let shifts = [0_i8, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2];
        shifts
            .into_iter()
            .enumerate()
            .map(|(position, shift)| idea(shift, position))
            .collect()
    }

    fn spread_shifts(ideas: &[MashupMatch<'_, Separated>]) -> Vec<i8> {
        ideas
            .iter()
            .map(|found| found.key.shift_semitones)
            .collect()
    }

    /// Which ideas came in what order, by the cost they were ranked with.
    fn spread_order(ideas: &[MashupMatch<'_, Separated>]) -> Vec<usize> {
        ideas.iter().map(|found| found.cost as usize).collect()
    }

    #[test]
    fn no_seed_leaves_the_ranked_order_alone() {
        let mut ideas = spread();
        let ranked = spread_shifts(&ideas);
        shuffle_ideas(&mut ideas, 0);
        assert_eq!(spread_shifts(&ideas), ranked);
    }

    #[test]
    fn the_same_seed_always_gives_the_same_order() {
        let mut first = spread();
        let mut second = spread();
        shuffle_ideas(&mut first, 7);
        shuffle_ideas(&mut second, 7);
        assert_eq!(spread_shifts(&first), spread_shifts(&second));
    }

    #[test]
    fn another_seed_orders_the_ideas_differently() {
        let mut first = spread();
        let mut second = spread();
        shuffle_ideas(&mut first, 1);
        shuffle_ideas(&mut second, 99);
        assert_ne!(spread_order(&first), spread_order(&second));
    }

    #[test]
    fn a_shuffle_keeps_every_idea_and_spreads_the_shifts_evenly() {
        let mut ideas = spread();
        let mut every = spread_shifts(&ideas);
        every.sort();
        shuffle_ideas(&mut ideas, 5);
        let shuffled = spread_shifts(&ideas);
        let mut sorted = shuffled.clone();
        sorted.sort();
        assert_eq!(sorted, every, "the same ideas, in another order");
        assert_eq!(
            shuffled[0..3],
            [0, 1, 2],
            "the smallest shift of each idea goes first: {shuffled:?}"
        );
        for shift in [0_i8, 1, 2] {
            assert_eq!(
                shuffled.iter().filter(|found| **found == shift).count(),
                4,
                "every idea is kept"
            );
        }
    }

    fn keys(ranked: &[MashupMatch<'_, Separated>]) -> Vec<(String, i8)> {
        ranked
            .iter()
            .map(|found| (found.key.key.camelot(), found.key.shift_semitones))
            .collect()
    }

    #[test]
    fn a_key_two_semitones_away_is_shifted_and_says_by_how_much() {
        let chosen = track("8A", 124.0);
        // 10A is A minor raised a whole tone: B minor. Down two is A minor.
        let candidates = [track("10A", 124.0)];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        assert_eq!(keys(&ranked), [("10A".to_string(), -2)]);
        assert_eq!(ranked[0].key.relation, Relation::Same);
        assert_eq!(ranked[0].key.shifted_key.camelot(), "8A");
        let reason = ranked[0].reasons()[0].to_string();
        assert_eq!(
            reason,
            "Shift B down 2 semitones: 10A becomes 8A, the same key as A"
        );
    }

    #[test]
    fn a_tritone_is_one_semitone_from_an_adjacent_key_and_out_of_reach_unshifted() {
        let chosen = track("8A", 124.0);
        // 2A, E flat minor, is a tritone from A minor. One semitone down is
        // D minor, 7A, next to 8A on the wheel.
        let candidates = [track("2A", 124.0)];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        assert_eq!(keys(&ranked), [("2A".to_string(), -1)]);
        assert_eq!(ranked[0].key.relation, Relation::Adjacent);
        let no_shift = MashupOptions {
            max_key_shift: 0,
            ..MashupOptions::default()
        };
        assert!(mashups_for(&chosen, &candidates, &no_shift).is_empty());
    }

    #[test]
    fn the_same_key_unshifted_beats_a_shifted_match() {
        let chosen = track("8A", 124.0);
        let candidates = [track("10A", 124.0), track("8A", 124.0), track("8B", 124.0)];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        assert_eq!(
            keys(&ranked),
            [
                ("8A".to_string(), 0),
                ("8B".to_string(), 0),
                ("10A".to_string(), -2)
            ]
        );
        assert_eq!(ranked[1].key.relation, Relation::Relative);
    }

    #[test]
    fn layering_is_judged_both_ways_round() {
        // 7A over 8A is adjacent going down the wheel; the mix relation
        // names only one direction of some moves, but adjacent is both.
        let chosen = track("8A", 124.0);
        let candidates = [track("7A", 124.0)];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        assert_eq!(ranked[0].key.shift_semitones, 0);
        assert_eq!(ranked[0].key.relation, Relation::Adjacent);
    }

    #[test]
    fn the_tempo_has_to_be_close_enough_to_stretch() {
        let chosen = track("8A", 124.0);
        let candidates = [
            track("8A", 140.0),
            track("8A", 130.0),
            track("8A", 63.0),
            Separated {
                features: TrackFeatures {
                    bpm: None,
                    ..track("8A", 0.0).features
                },
                profile: None,
            },
        ];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        let tempos: Vec<f32> = ranked
            .iter()
            .map(|found| found.track.features.bpm.unwrap())
            .collect();
        assert_eq!(
            tempos,
            [63.0, 130.0],
            "140 is 13% off and no tempo is unusable"
        );
        assert_eq!(ranked[0].tempo.scaling, TempoScaling::HalfTempo);
        assert_eq!(
            ranked[1].reasons()[1].to_string(),
            "Stretched 4.8% down to A's tempo"
        );
        assert!(mashups_for(&track("8A", 0.0), &candidates, &MashupOptions::default()).is_empty());
    }

    #[test]
    fn a_vocal_over_an_instrumental_in_another_range_ranks_first() {
        let mut chosen = track("8A", 124.0);
        // Chosen: an instrumental whose chords sit around 355 to 710 Hz.
        chosen.profile = Some(profile(3, None));
        let mut clashing = track("8A", 124.0);
        clashing.profile = Some(profile(5, Some(3)));
        let mut clear = track("8A", 124.0);
        clear.profile = Some(profile(5, Some(5)));
        let unknown = track("8A", 124.0);
        let candidates = [clashing, unknown, clear];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        let order: Vec<Option<usize>> = ranked
            .iter()
            .map(|found| {
                found
                    .track
                    .profile
                    .map(|profile| profile.vocals.bands.iter().position(|band| *band > 0.5))
                    .unwrap_or(None)
            })
            .collect();
        assert_eq!(order, [Some(5), None, Some(3)], "unknown sits between");
        let best = ranked[0].layering.unwrap();
        assert_eq!(
            best,
            Layering::VocalsOver {
                vocals_from: Side::Candidate,
                collision: 0.0,
                instrumental_has_vocals: false,
            }
        );
        assert_eq!(
            ranked[0].reasons()[2].to_string(),
            "Vocals of B over the instrumental of A, and A has no vocals of its own; they sit in different ranges (0% overlap)"
        );
        assert_eq!(
            ranked[1].reasons()[2],
            MashupReason::StemsUnknown,
            "a track without stems says so"
        );
    }

    #[test]
    fn the_vocal_can_come_from_the_chosen_track() {
        let mut chosen = track("8A", 124.0);
        chosen.profile = Some(profile(3, Some(6)));
        let mut instrumental = track("8A", 124.0);
        instrumental.profile = Some(profile(2, None));
        let candidates = [instrumental];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        match ranked[0].layering {
            Some(Layering::VocalsOver {
                vocals_from,
                instrumental_has_vocals,
                ..
            }) => {
                assert_eq!(vocals_from, Side::Reference);
                assert!(!instrumental_has_vocals);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn two_instrumentals_layer_but_cost_more_than_a_vocal() {
        let mut chosen = track("8A", 124.0);
        chosen.profile = Some(profile(3, None));
        let mut instrumental = track("8A", 124.0);
        instrumental.profile = Some(profile(5, None));
        let mut vocal = track("8A", 124.0);
        vocal.profile = Some(profile(5, Some(5)));
        let candidates = [instrumental, vocal];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        assert!(matches!(
            ranked[0].layering,
            Some(Layering::VocalsOver { .. })
        ));
        assert!(matches!(
            ranked[1].layering,
            Some(Layering::Instrumentals { collision }) if collision == 0.0
        ));
    }

    #[test]
    fn the_part_chosen_for_the_reference_ranks_the_candidates_that_go_with_it_first() {
        let mut chosen = track("8A", 124.0);
        chosen.profile = Some(profile(3, Some(6)));
        let mut singer = track("8A", 124.0);
        singer.profile = Some(profile(5, Some(4)));
        let mut bed = track("8A", 124.0);
        bed.profile = Some(profile(2, None));
        let candidates = [singer, bed];
        let order = |reference_part: Option<StemPart>| {
            let options = MashupOptions {
                reference_part,
                ..MashupOptions::default()
            };
            mashups_for(&chosen, &candidates, &options)
                .iter()
                .map(|found| {
                    (
                        found.track.profile.unwrap().has_vocals(),
                        found.layering.unwrap().parts(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let vocals_over_bed = (false, [StemPart::Vocals, StemPart::Instrumental]);
        assert_eq!(
            order(None),
            [
                vocals_over_bed,
                (true, [StemPart::Instrumental, StemPart::Vocals])
            ],
            "the bed has no vocals of its own to mute"
        );
        assert_eq!(
            order(Some(StemPart::Instrumental)),
            [
                (true, [StemPart::Instrumental, StemPart::Vocals]),
                vocals_over_bed
            ],
            "A's instrumental wants B's vocals, which the bed does not have"
        );
        assert_eq!(
            order(Some(StemPart::Vocals)),
            [
                vocals_over_bed,
                (true, [StemPart::Vocals, StemPart::Instrumental])
            ],
            "A's vocals go over the singer's instrumental too"
        );
        assert_eq!(order(Some(StemPart::Full)), order(None));
    }

    #[test]
    fn a_layering_names_the_part_each_track_plays() {
        let vocals_of_b = Layering::VocalsOver {
            vocals_from: Side::Candidate,
            collision: 0.1,
            instrumental_has_vocals: true,
        };
        assert_eq!(
            vocals_of_b.parts(),
            [StemPart::Instrumental, StemPart::Vocals]
        );
        let vocals_of_a = Layering::VocalsOver {
            vocals_from: Side::Reference,
            collision: 0.1,
            instrumental_has_vocals: false,
        };
        assert_eq!(
            vocals_of_a.parts(),
            [StemPart::Vocals, StemPart::Instrumental]
        );
        assert_eq!(
            Layering::Instrumentals { collision: 0.2 }.parts(),
            [StemPart::Full, StemPart::Full]
        );
    }

    #[test]
    fn a_part_has_its_levels_and_its_partner() {
        for part in [StemPart::Full, StemPart::Vocals, StemPart::Instrumental] {
            assert_eq!(StemPart::of_levels(part.levels()), Some(part));
        }
        assert_eq!(StemPart::Vocals.levels(), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(StemPart::of_levels(Some([0.5, 1.0, 1.0, 0.0])), None);
        assert_eq!(StemPart::Vocals.partner(), Some(StemPart::Instrumental));
        assert_eq!(StemPart::Instrumental.partner(), Some(StemPart::Vocals));
        assert_eq!(StemPart::Full.partner(), None);
    }

    #[test]
    fn one_chosen_part_brings_its_partner_to_the_other_track() {
        use StemPart::{Full, Instrumental, Vocals};
        assert_eq!(
            pair_parts(Some(Vocals), None),
            [Some(Vocals), Some(Instrumental)]
        );
        assert_eq!(
            pair_parts(Some(Instrumental), None),
            [Some(Instrumental), Some(Vocals)]
        );
        assert_eq!(
            pair_parts(None, Some(Vocals)),
            [Some(Instrumental), Some(Vocals)]
        );
        assert_eq!(pair_parts(Some(Full), None), [Some(Full), None]);
        assert_eq!(
            pair_parts(Some(Vocals), Some(Full)),
            [Some(Vocals), Some(Full)]
        );
        assert_eq!(pair_parts(None, None), [None, None]);
    }

    #[test]
    fn the_automatic_switch_never_overrides_a_deck_set_by_hand() {
        use StemPart::{Full, Instrumental, Vocals};
        let mut pairing = StemPairing::default();
        assert_eq!(pairing.choose(Side::Reference, Vocals), Some(Instrumental));
        assert_eq!(
            pairing.choose(Side::Reference, Instrumental),
            Some(Vocals),
            "the other way round, while B was never set by hand"
        );
        assert_eq!(pairing.choose(Side::Reference, Full), None);

        assert_eq!(
            pairing.choose(Side::Candidate, Full),
            None,
            "B set by hand after the switch"
        );
        assert_eq!(
            pairing.choose(Side::Reference, Vocals),
            None,
            "B keeps the part chosen for it"
        );
        assert_eq!(
            pairing.choose(Side::Candidate, Vocals),
            None,
            "A was set by hand too"
        );

        pairing.load(Side::Candidate);
        assert!(!pairing.is_set_by_hand(Side::Candidate));
        assert_eq!(pairing.choose(Side::Reference, Vocals), Some(Instrumental));
        pairing.adjust(Side::Candidate);
        assert_eq!(
            pairing.choose(Side::Reference, Vocals),
            None,
            "moving one stem's fader counts as setting the deck by hand"
        );
    }

    #[test]
    fn a_genre_fits_when_it_contains_the_one_wanted() {
        assert!(genre_fits(None, None));
        assert!(genre_fits(Some("  "), None));
        assert!(genre_fits(Some("house"), Some("Deep House")));
        assert!(!genre_fits(Some("house"), Some("Techno")));
        assert!(!genre_fits(Some("house"), None));
    }

    #[test]
    fn overlap_is_the_shared_part_of_two_distributions() {
        let half = [0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let shifted = [0.0, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!((overlap(&half, &shifted) - 0.5).abs() < 1e-6);
        assert!((overlap(&half, &half) - 1.0).abs() < 1e-6);
        assert_eq!(overlap(&band(0), &band(7)), 0.0);
    }

    #[test]
    fn reasons_use_the_key_notation_asked_for() {
        let chosen = track("8A", 124.0);
        let candidates = [track("9A", 124.0)];
        let ranked = mashups_for(&chosen, &candidates, &MashupOptions::default());
        // 9A is E minor; down one semitone is Eb minor, 2A, which does not
        // fit, and down seven would be A minor. Unshifted it is adjacent.
        assert_eq!(ranked[0].key.shift_semitones, 0);
        let reason = ranked[0].reasons()[0].describe(Key::open_key);
        assert_eq!(reason, "2m is next to A's key, sharing six of seven notes");
    }

    fn separated(code: &str, bpm: Option<f32>, energy: Option<f32>) -> Separated {
        Separated {
            features: TrackFeatures {
                key: Some(code.parse().unwrap()),
                bpm,
                energy,
            },
            profile: None,
        }
    }

    #[test]
    fn a_tempo_range_keeps_only_the_candidates_in_it() {
        let chosen = track("8A", 124.0);
        let candidates = [
            separated("8A", Some(118.0), Some(6.0)),
            separated("8A", Some(126.0), Some(6.0)),
            separated("8A", Some(140.0), Some(6.0)),
        ];
        let options = MashupOptions {
            bpm_range: Some(BpmRange::new(115.0, 130.0).unwrap()),
            ..MashupOptions::default()
        };
        let ranked = mashups_for(&chosen, &candidates, &options);
        assert_eq!(
            keys(&ranked),
            [("8A".to_string(), 0), ("8A".to_string(), 0)]
        );
    }

    #[test]
    fn an_energy_range_keeps_only_the_candidates_in_it() {
        let chosen = separated("8A", Some(124.0), Some(6.0));
        let candidates = [
            separated("8A", Some(124.0), Some(4.0)),
            separated("8A", Some(124.0), Some(8.0)),
            separated("8A", Some(124.0), None),
        ];
        let options = MashupOptions {
            energy_range: Some(EnergyRange::new(5.0, 10.0).unwrap()),
            ..MashupOptions::default()
        };
        let ranked = mashups_for(&chosen, &candidates, &options);
        assert_eq!(keys(&ranked), [("8A".to_string(), 0)]);
    }

    #[test]
    fn the_pool_ranges_are_open_when_the_options_do_not_name_them() {
        let chosen = separated("8A", Some(124.0), None);
        let candidates = [separated("8A", Some(124.0), None)];
        let options = MashupOptions::default();
        assert!(options.bpm_range.is_none());
        assert!(options.energy_range.is_none());
        let ranked = mashups_for(&chosen, &candidates, &options);
        assert_eq!(keys(&ranked), [("8A".to_string(), 0)]);
    }
}
