// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ranking the tracks to play next: [`mixes_into`] keeps the candidates
//! whose key and tempo mix with the track playing, and this orders them for
//! where the DJ wants the energy of the set to go.

use std::cmp::Ordering;

use super::mix::{MixMatch, MixOptions, MixTrack, TempoScaling, mixes_into};

/// Where the DJ wants the energy to go with the next track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EnergyDirection {
    /// Lift it: a track one or two points higher fits best.
    Up,
    /// Hold it: a track at the same energy fits best.
    #[default]
    Same,
    /// Bring it down: a track one or two points lower fits best.
    Down,
}

impl EnergyDirection {
    /// Every direction, in the order a control offers them.
    pub const ALL: [EnergyDirection; 3] = [
        EnergyDirection::Down,
        EnergyDirection::Same,
        EnergyDirection::Up,
    ];

    /// The direction's name, as a control shows it.
    pub fn label(self) -> &'static str {
        match self {
            EnergyDirection::Up => "Energy up",
            EnergyDirection::Same => "Same energy",
            EnergyDirection::Down => "Energy down",
        }
    }

    /// How far an energy change of `difference` points is from what this
    /// direction asks for: 0 for no change when holding, and for one or two
    /// points the right way when lifting or bringing down. A change the
    /// wrong way costs more than one too large the right way.
    pub fn distance(self, difference: f32) -> f32 {
        let toward = |change: f32| {
            if change <= 0.0 {
                2.0 + change.abs()
            } else if change < 1.0 {
                1.0 - change
            } else if change <= 2.0 {
                0.0
            } else {
                change - 2.0
            }
        };
        match self {
            EnergyDirection::Same => difference.abs(),
            EnergyDirection::Up => toward(difference),
            EnergyDirection::Down => toward(-difference),
        }
    }
}

/// How much each part weighs in the order of [`next_tracks`]: one step of
/// key relation, from same key to adjacent and so on, weighs as much as two
/// points of tempo difference in percent and one point of energy away from
/// the direction asked for.
const RELATION_STEP: f32 = 2.0;
const TEMPO_PERCENT: f32 = 1.0;
const ENERGY_POINT: f32 = 2.0;
/// The cost of a half or double tempo match over a direct one.
const SCALED_TEMPO: f32 = 1.5;
/// The cost of a candidate whose energy is not known.
const UNKNOWN_ENERGY: f32 = 1.5;
/// What a transition the DJ marked as a favorite takes off its cost: as
/// much as four steps of key relation, so a proven mix comes before a
/// smoother one on paper, unless the tempo or energy is far off.
const FAVORITE_TRANSITION: f32 = 8.0;

/// The candidates that mix into `reference`, as [`mixes_into`] keeps them,
/// ordered best first for playing next with the energy going `direction`.
///
/// The order weighs together how smooth the key move is, how close the tempo
/// is and how well the change of energy fits the direction. Candidates
/// without a tempo come after those with one, as in [`mixes_into`], and
/// candidates that tie keep the order they were given in.
pub fn next_tracks<'candidates, Reference, Candidate>(
    reference: &Reference,
    candidates: impl IntoIterator<Item = &'candidates Candidate>,
    options: &MixOptions,
    direction: EnergyDirection,
) -> Vec<MixMatch<'candidates, Candidate>>
where
    Reference: MixTrack + ?Sized,
    Candidate: MixTrack + 'candidates,
{
    next_tracks_favoring(reference, candidates, options, direction, |_| false)
}

/// The order of [`next_tracks`], with the candidates `is_favorite` picks
/// moved up: those the DJ marked as mixing well after `reference`. A
/// favorite still has to mix in key and tempo to be kept, and one without a
/// tempo still comes after those with one.
pub fn next_tracks_favoring<'candidates, Reference, Candidate>(
    reference: &Reference,
    candidates: impl IntoIterator<Item = &'candidates Candidate>,
    options: &MixOptions,
    direction: EnergyDirection,
    is_favorite: impl Fn(&Candidate) -> bool,
) -> Vec<MixMatch<'candidates, Candidate>>
where
    Reference: MixTrack + ?Sized,
    Candidate: MixTrack + 'candidates,
{
    next_tracks_scored(reference, candidates, options, direction, is_favorite)
        .into_iter()
        .map(|(mix_match, _)| mix_match)
        .collect()
}

/// The order of [`next_tracks_favoring`], each candidate kept with the
/// [`MatchScore`] that ranked it, best first. The pairs are in the same
/// order [`next_tracks_favoring`] gives.
pub fn next_tracks_scored<'candidates, Reference, Candidate>(
    reference: &Reference,
    candidates: impl IntoIterator<Item = &'candidates Candidate>,
    options: &MixOptions,
    direction: EnergyDirection,
    is_favorite: impl Fn(&Candidate) -> bool,
) -> Vec<(MixMatch<'candidates, Candidate>, MatchScore)>
where
    Reference: MixTrack + ?Sized,
    Candidate: MixTrack + 'candidates,
{
    let mut ranked: Vec<(bool, MatchScore, MixMatch<'candidates, Candidate>)> =
        mixes_into(reference, candidates, options)
            .into_iter()
            .map(|mix_match| {
                let favorite = if is_favorite(mix_match.track) {
                    -FAVORITE_TRANSITION
                } else {
                    0.0
                };
                (
                    mix_match.tempo.is_none(),
                    MatchScore::of(&mix_match, direction, favorite),
                    mix_match,
                )
            })
            .collect();
    ranked.sort_by(|first, second| {
        first.0.cmp(&second.0).then_with(|| {
            first
                .1
                .total
                .partial_cmp(&second.1.total)
                .unwrap_or(Ordering::Equal)
        })
    });
    ranked
        .into_iter()
        .map(|(_, match_score, mix_match)| (mix_match, match_score))
        .collect()
}

/// How a candidate scored against the reference track, every part already
/// weighted the way the order weighs them and `total` the sum of the parts.
/// Lower `total` is better.
///
/// `relation`, `tempo` and `energy` are never negative. `favorite` is the
/// part a transition the DJ marked as a favorite adds to the total, so it
/// is negative or zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchScore {
    /// The steps of the key relation from the same key, times
    /// [`RELATION_STEP`].
    pub relation: f32,
    /// How far the tempo is, in percent of the reference tempo, plus the
    /// cost of a half or double tempo match.
    pub tempo: f32,
    /// How far the change of energy is from what the direction asks for,
    /// times [`ENERGY_POINT`]. An unknown energy costs
    /// [`UNKNOWN_ENERGY`].
    pub energy: f32,
    /// What a transition the DJ marked as a favorite takes off the total,
    /// negative or zero.
    pub favorite: f32,
    /// The sum of the four parts.
    pub total: f32,
}

impl MatchScore {
    /// How well the match fits, from 0 to 100: a perfect one is 100 and
    /// each point of cost takes 5, so 88 is a cost of 2.4. Same key, same
    /// tempo and the energy the direction asked for give 100.
    pub fn fit(&self) -> u8 {
        (100.0 - 5.0 * self.total).round().clamp(0.0, 100.0) as u8
    }

    /// The cost of playing `mix_match` next, lowest best, with `favorite`
    /// the part a marked transition adds, negative or zero.
    pub fn of<Track: ?Sized>(
        mix_match: &MixMatch<'_, Track>,
        direction: EnergyDirection,
        favorite: f32,
    ) -> MatchScore {
        let relation = f32::from(mix_match.relation as u8) * RELATION_STEP;
        let tempo = mix_match.tempo.map_or(0.0, |fit| {
            fit.difference_percent.abs() * TEMPO_PERCENT
                + if fit.scaling == TempoScaling::Direct {
                    0.0
                } else {
                    SCALED_TEMPO
                }
        });
        let energy = mix_match
            .energy_difference
            .map_or(UNKNOWN_ENERGY, |difference| direction.distance(difference))
            * ENERGY_POINT;
        MatchScore {
            relation,
            tempo,
            energy,
            favorite,
            total: relation + tempo + energy + favorite,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harmony::Relation;
    use crate::harmony::TrackFeatures;

    fn track(code: &str, bpm: f32, energy: f32) -> TrackFeatures {
        TrackFeatures {
            key: Some(code.parse().unwrap()),
            bpm: Some(bpm),
            energy: Some(energy),
        }
    }

    #[test]
    fn the_direction_decides_between_otherwise_equal_candidates() {
        let playing = track("8A", 124.0, 6.0);
        let calmer = track("8A", 124.0, 5.0);
        let same = track("8A", 124.0, 6.0);
        let lifted = track("8A", 124.0, 7.0);
        let candidates = [calmer, same, lifted];
        let order = |direction| -> Vec<f32> {
            next_tracks(&playing, &candidates, &MixOptions::default(), direction)
                .iter()
                .map(|mix| mix.track.energy.unwrap())
                .collect()
        };
        assert_eq!(order(EnergyDirection::Up), [7.0, 6.0, 5.0]);
        assert_eq!(
            order(EnergyDirection::Same),
            [6.0, 5.0, 7.0],
            "one point either way costs the same, so the two keep their order"
        );
        assert_eq!(order(EnergyDirection::Down), [5.0, 6.0, 7.0]);
    }

    #[test]
    fn key_tempo_and_energy_are_weighed_together() {
        let playing = track("8A", 124.0, 6.0);
        let same_key_far_tempo = track("8A", 130.0, 7.0);
        let adjacent_close = track("9A", 124.5, 7.0);
        let clashing = track("3B", 124.0, 7.0);
        let candidates = [same_key_far_tempo, adjacent_close, clashing];
        let ranked = next_tracks(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Up,
        );
        assert_eq!(ranked.len(), 2, "a key that does not mix is left out");
        assert_eq!(ranked[0].track.key, adjacent_close.key);
    }

    #[test]
    fn a_favorite_transition_comes_before_a_smoother_mix_but_must_still_mix() {
        let playing = track("8A", 124.0, 6.0);
        let same_key = track("8A", 124.0, 6.0);
        let favorite_adjacent = track("9A", 125.0, 6.0);
        let favorite_clashing = track("3B", 124.0, 6.0);
        let candidates = [same_key, favorite_adjacent, favorite_clashing];
        let is_favorite = |candidate: &TrackFeatures| candidate.key != same_key.key;
        let plain = next_tracks(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
        );
        assert_eq!(plain[0].track.key, same_key.key);
        let favoring = next_tracks_favoring(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
            is_favorite,
        );
        let keys: Vec<_> = favoring.iter().map(|mix| mix.track.key).collect();
        assert_eq!(
            keys,
            [favorite_adjacent.key, same_key.key],
            "the favorite moves up, and a favorite whose key clashes is still left out"
        );
    }

    #[test]
    fn a_favorite_without_a_tempo_stays_behind_those_with_one() {
        let playing = track("8A", 124.0, 6.0);
        let with_tempo = track("9A", 124.0, 6.0);
        let mut favorite_without_tempo = track("8A", 124.0, 6.0);
        favorite_without_tempo.bpm = None;
        let candidates = [favorite_without_tempo, with_tempo];
        let ranked = next_tracks_favoring(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
            |candidate| candidate.bpm.is_none(),
        );
        assert_eq!(ranked[0].track.bpm, Some(124.0));
        assert_eq!(ranked[1].track.bpm, None);
    }

    #[test]
    fn the_parts_of_a_match_score_add_up_to_the_total() {
        let playing = track("8A", 124.0, 6.0);
        let adjacent = track("9A", 124.5, 7.0);
        let candidates = [adjacent];
        let ranked = next_tracks_scored(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Up,
            |_| false,
        );
        let (mix_match, match_score) = &ranked[0];
        assert_eq!(mix_match.relation, Relation::Adjacent);
        assert_eq!(match_score.relation, 1.0 * 2.0);
        assert!((match_score.tempo - 0.5 / 124.0 * 100.0).abs() < 1e-6);
        assert_eq!(match_score.energy, 0.0);
        assert_eq!(match_score.favorite, 0.0);
        let parts =
            match_score.relation + match_score.tempo + match_score.energy + match_score.favorite;
        assert!((parts - match_score.total).abs() < 1e-6);
    }

    #[test]
    fn a_perfect_match_fits_100_and_every_cost_point_takes_5() {
        let perfect = MatchScore {
            relation: 0.0,
            tempo: 0.0,
            energy: 0.0,
            favorite: 0.0,
            total: 0.0,
        };
        assert_eq!(perfect.fit(), 100);
        for (cost, fit) in [(1.0, 95), (2.4, 88), (10.0, 50), (20.0, 0), (30.0, 0)] {
            let scored = MatchScore {
                relation: cost,
                tempo: 0.0,
                energy: 0.0,
                favorite: 0.0,
                total: cost,
            };
            assert_eq!(scored.fit(), fit, "a cost of {cost}");
        }
    }

    #[test]
    fn a_favorite_shows_its_negative_part_and_the_fit_stays_at_most_100() {
        let playing = track("8A", 124.0, 6.0);
        let favorite_adjacent = track("9A", 124.0, 6.0);
        let candidates = [favorite_adjacent];
        let ranked = next_tracks_scored(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
            |_| true,
        );
        let (_, match_score) = &ranked[0];
        assert_eq!(match_score.favorite, -8.0);
        assert!((match_score.total - (2.0 - 8.0)).abs() < 1e-6);
        assert_eq!(match_score.fit(), 100, "the fit is capped at 100");
    }

    #[test]
    fn next_tracks_scored_keeps_the_order_of_next_tracks_favoring() {
        let playing = track("8A", 124.0, 6.0);
        let same_key = track("8A", 124.0, 6.0);
        let favorite_adjacent = track("9A", 125.0, 6.0);
        let clashing = track("3B", 124.0, 6.0);
        let candidates = [same_key, favorite_adjacent, clashing];
        let is_favorite = |candidate: &TrackFeatures| candidate.key != same_key.key;
        let expected = next_tracks_favoring(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
            is_favorite,
        );
        let scored = next_tracks_scored(
            &playing,
            &candidates,
            &MixOptions::default(),
            EnergyDirection::Same,
            is_favorite,
        );
        assert_eq!(scored.len(), expected.len());
        for ((mix_match, _), wanted) in scored.iter().zip(expected.iter()) {
            assert_eq!(mix_match.track.key, wanted.track.key);
        }
        let totals: Vec<f32> = scored
            .iter()
            .map(|(_, match_score)| match_score.total)
            .collect();
        for pair in totals.windows(2) {
            assert!(pair[0] <= pair[1], "{totals:?}");
        }
    }
    #[test]
    fn a_change_the_wrong_way_costs_more_than_a_large_one_the_right_way() {
        assert!(EnergyDirection::Up.distance(3.0) < EnergyDirection::Up.distance(-1.0));
        assert!(EnergyDirection::Down.distance(-3.0) < EnergyDirection::Down.distance(1.0));
        assert_eq!(EnergyDirection::Up.distance(1.0), 0.0);
        assert_eq!(EnergyDirection::Down.distance(-1.0), 0.0);
        assert_eq!(EnergyDirection::Same.distance(0.0), 0.0);
    }
}
