// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A key, a tempo or an energy rating the user set by hand, after checking a track by ear.
//!
//! A correction is kept apart from the analysis: the cache stores it in a
//! table of its own, under the content of the file, with no analyzer
//! version, so analyzing again with a newer Euphoria never loses it. It wins
//! over the analysis wherever a key, a tempo or an energy is shown or written.

use crate::analysis::TrackAnalysis;
use crate::detect::BeatGrid;
use crate::error::EuphoriaError;
use crate::key::Key;

/// The beat grid the user set: where the first downbeat is and the tempo
/// every bar is counted at. It replaces the detected grid instead of
/// dropping it, and the cues analysis placed move onto its bars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridCorrection {
    /// Seconds from the start of the track to the first downbeat, from 0
    /// up to the length of one bar.
    pub first_downbeat_seconds: f64,
    /// Tempo of the grid in beats per minute.
    pub bpm: f64,
}

impl GridCorrection {
    /// The beat grid this correction sets: the downbeat and the tempo it
    /// holds, rated as a grid a DJ made. Nothing was measured, so it has
    /// the salience of the highest rating and no drift.
    pub fn grid(&self) -> BeatGrid {
        BeatGrid::imported(self.first_downbeat_seconds, self.bpm)
    }
}

impl BeatGrid {
    /// A grid that moves, at its tempo, so a downbeat falls at `seconds`,
    /// as a grid correction with the earliest downbeat at or after the
    /// start of the track.
    pub fn downbeat_at(&self, seconds: f64) -> GridCorrection {
        GridCorrection {
            first_downbeat_seconds: seconds.max(0.0).rem_euclid(self.bar_seconds()),
            bpm: self.bpm,
        }
    }

    /// A grid that moves its bar start by `beats` whole beats, which puts
    /// another beat of the grid downbeat: a grid whose bars start one, two
    /// or three beats off is set right. The first downbeat stays within
    /// the first bar.
    pub fn shifted_by_beats(&self, beats: i32) -> GridCorrection {
        let shifted = self.first_downbeat_seconds + f64::from(beats) * self.beat_seconds();
        GridCorrection {
            first_downbeat_seconds: shifted.rem_euclid(self.bar_seconds()),
            bpm: self.bpm,
        }
    }

    /// A grid that moves its first downbeat by `milliseconds`, fixing a
    /// grid a few milliseconds early or late. The first downbeat stays
    /// within the first bar.
    pub fn nudged(&self, milliseconds: f64) -> GridCorrection {
        let nudged = self.first_downbeat_seconds + milliseconds / 1000.0;
        GridCorrection {
            first_downbeat_seconds: nudged.rem_euclid(self.bar_seconds()),
            bpm: self.bpm,
        }
    }

    /// The same grid counted at half the tempo, the downbeat kept, for a
    /// track whose bars are counted at half speed.
    pub fn halved(&self) -> GridCorrection {
        GridCorrection {
            first_downbeat_seconds: self.first_downbeat_seconds,
            bpm: self.bpm / 2.0,
        }
    }

    /// The same grid counted at double the tempo, the downbeat kept, or
    /// moved back by whole new bars to stay within the first bar.
    pub fn doubled(&self) -> GridCorrection {
        let bpm = self.bpm * 2.0;
        GridCorrection {
            first_downbeat_seconds: self.first_downbeat_seconds.rem_euclid(240.0 / bpm),
            bpm,
        }
    }
}

/// The values the user set for one track. A field that is `None` keeps the
/// detected value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Correction {
    /// The key the user set.
    pub key: Option<Key>,
    /// The tempo the user set, in beats per minute. It is shown as set,
    /// never moved into a tempo range.
    pub bpm: Option<f32>,
    /// The energy the user set, from 1 (calm) to 10 (intense), the scale the
    /// analysis reports.
    pub energy: Option<u8>,
    /// The beat grid the user set: its first downbeat and its tempo. It
    /// wins over the detected grid and keeps a grid instead of dropping
    /// it, and the cues analysis placed move onto the corrected bars.
    pub grid: Option<GridCorrection>,
    /// The user checked the detected key and found it right, without
    /// setting another. It changes no value; it only ends the doubt about
    /// the key. Setting or resetting the key clears it.
    pub key_confirmed: bool,
    /// The user checked the detected tempo and found it right. As
    /// `key_confirmed`, it keeps the beat grid and the cues, which a set
    /// tempo drops.
    pub bpm_confirmed: bool,
}

impl Correction {
    /// A correction of the key only.
    pub fn of_key(key: Key) -> Self {
        Self {
            key: Some(key),
            ..Self::default()
        }
    }

    /// A correction of the tempo only.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] when `bpm` is not a positive
    /// number no faster than 999.
    pub fn of_bpm(bpm: f32) -> Result<Self, EuphoriaError> {
        Self::default().with_bpm(Some(bpm))
    }

    /// The same correction with the tempo set to `bpm`, or back to the
    /// detected tempo with `None`. A tempo replaces a grid correction,
    /// which carries a tempo of its own.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] when `bpm` is not a positive
    /// number no faster than 999.
    pub fn with_bpm(self, bpm: Option<f32>) -> Result<Self, EuphoriaError> {
        if let Some(bpm) = bpm
            && !(bpm.is_finite() && bpm > 0.0 && bpm <= 999.0)
        {
            return Err(EuphoriaError::InvalidCorrection {
                reason: "a tempo must be a number above 0 and at most 999",
            });
        }
        Ok(Self {
            bpm,
            bpm_confirmed: false,
            grid: if bpm.is_some() { None } else { self.grid },
            ..self
        })
    }

    /// A correction of the energy only.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] when `energy` is not from 1 to
    /// 10.
    pub fn of_energy(energy: u8) -> Result<Self, EuphoriaError> {
        Self::default().with_energy(Some(energy))
    }

    /// The same correction with the energy set to `energy`, or back to the
    /// detected energy with `None`.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] when `energy` is not from 1 to
    /// 10.
    pub fn with_energy(self, energy: Option<u8>) -> Result<Self, EuphoriaError> {
        if let Some(energy) = energy
            && !(1..=10).contains(&energy)
        {
            return Err(EuphoriaError::InvalidCorrection {
                reason: "an energy must be a whole number from 1 to 10",
            });
        }
        Ok(Self { energy, ..self })
    }

    /// A correction of the beat grid only.
    pub fn of_grid(grid: GridCorrection) -> Self {
        Self::default()
            .with_grid(Some(grid))
            .expect("a checked grid")
    }

    /// The same correction with the beat grid set to `grid`, or back to the
    /// detected grid with `None`. A grid replaces a corrected tempo, since
    /// it carries its own.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] when `grid` has a tempo that
    /// is not a positive number no faster than 999, or a first downbeat
    /// that is not a finite number from 0.
    pub fn with_grid(self, grid: Option<GridCorrection>) -> Result<Self, EuphoriaError> {
        if let Some(grid) = grid
            && (!grid.bpm.is_finite()
                || grid.bpm <= 0.0
                || grid.bpm > 999.0
                || !grid.first_downbeat_seconds.is_finite()
                || grid.first_downbeat_seconds < 0.0)
        {
            return Err(EuphoriaError::InvalidCorrection {
                reason: "a grid needs a first downbeat from 0 and a tempo above 0 and at most \
                         999",
            });
        }
        if grid.is_some() {
            return Ok(Self {
                grid,
                bpm: None,
                bpm_confirmed: false,
                ..self
            });
        }
        Ok(Self { grid, ..self })
    }

    /// The same correction, checked: public fields allow values the
    /// constructors refuse.
    ///
    /// # Errors
    ///
    /// [`EuphoriaError::InvalidCorrection`] for a tempo that is not a
    /// positive number no faster than 999, an energy outside 1 to 10, or a
    /// grid whose tempo or first downbeat the constructors refuse.
    pub fn validated(self) -> Result<Self, EuphoriaError> {
        Ok(Self {
            bpm_confirmed: self.bpm_confirmed,
            ..self
                .with_bpm(self.bpm)?
                .with_energy(self.energy)?
                .with_grid(self.grid)?
        })
    }

    /// The same correction with the key set to `key`, or back to the
    /// detected key with `None`.
    pub fn with_key(self, key: Option<Key>) -> Self {
        Self {
            key,
            key_confirmed: false,
            ..self
        }
    }

    /// The same correction with the detected key confirmed as right, and
    /// no key set.
    pub fn confirming_key(self) -> Self {
        Self {
            key: None,
            key_confirmed: true,
            ..self
        }
    }

    /// The same correction with the detected tempo confirmed as right, and
    /// no tempo set.
    pub fn confirming_bpm(self) -> Self {
        Self {
            bpm: None,
            bpm_confirmed: true,
            ..self
        }
    }

    /// True when nothing is corrected or confirmed.
    pub fn is_empty(&self) -> bool {
        self.key.is_none()
            && self.bpm.is_none()
            && self.energy.is_none()
            && self.grid.is_none()
            && !self.key_confirmed
            && !self.bpm_confirmed
    }

    /// The beat grid this correction sets, or `None` when it corrects no
    /// grid. A corrected grid is rated as a grid a DJ made, so every
    /// export writes it like the detected ones.
    pub fn corrected_grid(&self) -> Option<BeatGrid> {
        self.grid.map(|grid| grid.grid())
    }

    /// The cues analysis placed in `analysis`, moved onto the bars of the
    /// corrected grid: each cue that sat on a bar of the track's grid
    /// keeps its bar number, and a cue that would land past the end of
    /// the track is dropped. Without a grid correction the cues are as
    /// they are. A cue that would land before the start is put at the
    /// start.
    pub fn moved_cues(&self, analysis: &TrackAnalysis) -> Vec<crate::detect::SectionCue> {
        let Some(grid) = self.corrected_grid() else {
            return analysis.cues.clone();
        };
        let Some(old) = analysis.beat_grid else {
            return analysis.cues.clone();
        };
        let end = f64::from(analysis.duration_seconds);
        analysis
            .cues
            .iter()
            .map(|cue| {
                let bar = ((cue.seconds - old.first_downbeat_seconds) / old.bar_seconds()).round();
                crate::detect::SectionCue {
                    seconds: (grid.first_downbeat_seconds + bar * grid.bar_seconds()).max(0.0),
                    section: cue.section,
                    energy: cue.energy,
                }
            })
            .filter(|cue| end <= 0.0 || cue.seconds <= end)
            .collect()
    }

    /// `analysis` with the corrected values in place of the detected ones.
    ///
    /// A corrected key has no runner up and no score margin, and a corrected
    /// tempo no estimate and no margin, so neither is rated for confidence:
    /// the user decided it. A corrected tempo also drops the beat grid,
    /// which was fitted to the detected tempo, and the cues, which sit on its
    /// bars; a corrected grid, which wins over a corrected tempo, instead
    /// sets the beat grid to the corrected
    /// downbeat and tempo, and the cues analysis placed move onto its bars,
    /// dropping the ones that would land past the end of the track. Place
    /// the analysis in a tempo range before applying a correction, since a
    /// corrected tempo is not moved into a range.
    pub fn apply(&self, mut analysis: TrackAnalysis) -> TrackAnalysis {
        if let Some(key) = self.key {
            analysis.key = Some(key);
            analysis.key_runner_up = None;
            analysis.key_score_margin = None;
        }
        if let Some(grid) = self.corrected_grid() {
            analysis.bpm = Some(grid.bpm as f32);
            analysis.tempo_estimate = None;
            analysis.tempo_score_margin = None;
            analysis.tempo_octave_evidence = None;
            analysis.cues = self.moved_cues(&analysis);
            analysis.beat_grid = Some(grid);
        } else if let Some(bpm) = self.bpm {
            analysis.bpm = Some(bpm);
            analysis.tempo_estimate = None;
            analysis.tempo_score_margin = None;
            analysis.tempo_octave_evidence = None;
            // A grid fitted to the detected tempo would put its beats where
            // the corrected tempo has none; a DJ program builds its own.
            analysis.beat_grid = None;
            analysis.cues.clear();
        }
        if let Some(energy) = self.energy {
            analysis.energy = Some(energy);
        }
        analysis
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confidence::Confidence;
    use crate::key::Mode;
    use crate::tempo_range::TempoRange;

    fn doubtful() -> TrackAnalysis {
        TrackAnalysis {
            duration_seconds: 120.0,
            key: Some(Key::new(9, Mode::Minor)),
            bpm: Some(174.0),
            energy: Some(6),
            tuning_cents: None,
            key_timeline: Vec::new(),
            quality: None,
            key_runner_up: Some(Key::new(4, Mode::Minor)),
            key_score_margin: Some(0.001),
            key_source: None,
            loudness_range_lu: None,
            pitch_class_profile: None,
            tempo_estimate: Some(87.0),
            tempo_score_margin: Some(0.01),
            tempo_octave_evidence: None,
            beat_grid: None,
            cues: Vec::new(),
        }
    }

    #[test]
    fn a_corrected_tempo_drops_the_beat_grid_and_its_cues_and_a_corrected_key_keeps_them() {
        let grid = BeatGrid {
            first_downbeat_seconds: 0.1,
            bpm: 174.0,
            salience: 2.0,
            drift_seconds: Some(0.01),
        };
        let cues = vec![crate::detect::SectionCue {
            seconds: 0.1,
            section: crate::detect::CueSection::Start,
            energy: None,
        }];
        let with_grid = TrackAnalysis {
            beat_grid: Some(grid),
            cues: cues.clone(),
            ..doubtful()
        };
        let key_only = Correction::of_key(Key::new(4, Mode::Minor)).apply(with_grid.clone());
        assert_eq!(key_only.beat_grid, Some(grid));
        assert_eq!(key_only.cues, cues);
        let tempo = Correction::of_bpm(87.0).unwrap().apply(with_grid);
        assert_eq!(tempo.beat_grid, None);
        assert!(tempo.cues.is_empty());
    }

    #[test]
    fn the_grid_helpers_move_the_downbeat_and_double_and_halve_the_tempo() {
        let grid = BeatGrid {
            first_downbeat_seconds: 0.25,
            bpm: 120.0,
            salience: 10.0,
            drift_seconds: Some(0.001),
        };
        let at = grid.downbeat_at(7.3);
        assert!((at.first_downbeat_seconds - 1.3).abs() < 1e-9);
        assert_eq!(at.bpm, 120.0);
        assert_eq!(
            grid.downbeat_at(-1.0).first_downbeat_seconds,
            0.0,
            "a downbeat before the start is the first one at or after it"
        );
        let shifted = grid.shifted_by_beats(1);
        assert!((shifted.first_downbeat_seconds - 0.75).abs() < 1e-9);
        assert!((grid.shifted_by_beats(-1).first_downbeat_seconds - 1.75).abs() < 1e-9);
        assert_eq!(
            grid.shifted_by_beats(8).first_downbeat_seconds,
            0.25,
            "eight beats is two whole bars"
        );
        let nudged = grid.nudged(10.0);
        assert!((nudged.first_downbeat_seconds - 0.26).abs() < 1e-9);
        let halved = grid.halved();
        assert_eq!(halved.bpm, 60.0);
        assert_eq!(halved.first_downbeat_seconds, 0.25);
        let doubled = grid.doubled();
        assert_eq!(doubled.bpm, 240.0);
        assert_eq!(doubled.first_downbeat_seconds, 0.25);
        let late = BeatGrid {
            first_downbeat_seconds: 1.8,
            ..grid
        };
        assert_eq!(late.doubled().first_downbeat_seconds, 1.8 - 1.0);
    }

    #[test]
    fn a_grid_correction_sets_the_grid_keeps_the_cues_and_moves_them() {
        let grid = BeatGrid {
            first_downbeat_seconds: 0.0,
            bpm: 120.0,
            salience: 10.0,
            drift_seconds: Some(0.001),
        };
        let mut analysis = doubtful();
        analysis.duration_seconds = 40.0;
        analysis.beat_grid = Some(grid);
        analysis.cues = vec![
            crate::detect::SectionCue {
                seconds: 0.0,
                section: crate::detect::CueSection::Start,
                energy: None,
            },
            crate::detect::SectionCue {
                seconds: 16.0,
                section: crate::detect::CueSection::Drop,
                energy: None,
            },
        ];
        let correction = Correction::of_grid(grid.downbeat_at(0.5));
        assert!(!correction.is_empty());
        let corrected = correction.apply(analysis.clone());
        let grid = corrected.beat_grid.expect("the corrected grid stays");
        assert_eq!(grid.first_downbeat_seconds, 0.5);
        assert_eq!(grid.bpm, 120.0);
        assert_eq!(grid.confidence(), Confidence::High);
        assert_eq!(corrected.bpm, Some(120.0));
        assert_eq!(
            corrected
                .cues
                .iter()
                .map(|cue| cue.seconds)
                .collect::<Vec<_>>(),
            vec![0.5, 16.5]
        );
    }

    #[test]
    fn a_cue_past_the_end_after_moving_is_dropped() {
        let grid = BeatGrid {
            first_downbeat_seconds: 0.0,
            bpm: 120.0,
            salience: 10.0,
            drift_seconds: Some(0.001),
        };
        let mut analysis = doubtful();
        analysis.duration_seconds = 20.0;
        analysis.beat_grid = Some(grid);
        analysis.cues = vec![crate::detect::SectionCue {
            seconds: 16.0,
            section: crate::detect::CueSection::Drop,
            energy: None,
        }];
        let correction = Correction::of_grid(grid.doubled());
        let corrected = correction.apply(analysis.clone());
        assert_eq!(
            corrected.cues.len(),
            1,
            "the doubled grid keeps every bar within a shorter track"
        );
        let correction = Correction::of_grid(grid.halved());
        let corrected = correction.apply(analysis);
        assert!(
            corrected.cues.is_empty(),
            "the halved grid moves the cue past the end: {:?}",
            corrected.cues
        );
    }

    #[test]
    fn a_grid_and_a_tempo_correction_replace_each_other_and_the_grid_wins() {
        let grid = GridCorrection {
            first_downbeat_seconds: 0.5,
            bpm: 120.0,
        };
        let tempo = Correction::of_bpm(87.0).unwrap();
        let with_grid = tempo.with_grid(Some(grid)).unwrap();
        assert_eq!(with_grid.bpm, None);
        assert_eq!(with_grid.grid, Some(grid));
        let back_to_tempo = with_grid.with_bpm(Some(87.0)).unwrap();
        assert_eq!(back_to_tempo.grid, None);
        assert_eq!(
            with_grid.with_bpm(None).unwrap().grid,
            Some(grid),
            "resetting a tempo that is not set keeps the grid"
        );

        let both = Correction {
            bpm: Some(87.0),
            grid: Some(grid),
            ..Correction::default()
        };
        assert_eq!(both.validated().unwrap(), Correction::of_grid(grid));
        let mut analysis = doubtful();
        analysis.duration_seconds = 40.0;
        analysis.beat_grid = Some(BeatGrid {
            first_downbeat_seconds: 0.0,
            bpm: 120.0,
            salience: 10.0,
            drift_seconds: Some(0.001),
        });
        analysis.cues = vec![crate::detect::SectionCue {
            seconds: 16.0,
            section: crate::detect::CueSection::Drop,
            energy: None,
        }];
        let corrected = both.apply(analysis);
        assert_eq!(corrected.bpm, Some(120.0));
        assert_eq!(corrected.beat_grid.unwrap().first_downbeat_seconds, 0.5);
        assert_eq!(
            corrected
                .cues
                .iter()
                .map(|cue| cue.seconds)
                .collect::<Vec<_>>(),
            vec![16.5]
        );
    }

    #[test]
    fn a_cue_before_the_first_downbeat_stays_at_the_start() {
        let mut analysis = doubtful();
        analysis.duration_seconds = 40.0;
        let grid = BeatGrid {
            first_downbeat_seconds: 1.9,
            bpm: 120.0,
            salience: 10.0,
            drift_seconds: Some(0.001),
        };
        analysis.beat_grid = Some(grid);
        analysis.cues = vec![crate::detect::SectionCue {
            seconds: 0.0,
            section: crate::detect::CueSection::Start,
            energy: None,
        }];
        let corrected = Correction::of_grid(grid.downbeat_at(0.2)).apply(analysis);
        assert_eq!(
            corrected
                .cues
                .iter()
                .map(|cue| cue.seconds)
                .collect::<Vec<_>>(),
            vec![0.0]
        );
    }

    #[test]
    fn an_invalid_grid_is_refused_by_its_constructors() {
        for bpm in [0.0, -120.0, f64::NAN, f64::INFINITY, 1000.0] {
            let invalid = GridCorrection {
                first_downbeat_seconds: 0.1,
                bpm,
            };
            assert!(
                matches!(
                    Correction::default().with_grid(Some(invalid)),
                    Err(EuphoriaError::InvalidCorrection { .. })
                ),
                "{bpm}"
            );
        }
        for downbeat in [-0.1, f64::NAN, f64::INFINITY] {
            let invalid = GridCorrection {
                first_downbeat_seconds: downbeat,
                bpm: 120.0,
            };
            assert!(
                matches!(
                    Correction::default().with_grid(Some(invalid)),
                    Err(EuphoriaError::InvalidCorrection { .. })
                ),
                "{downbeat}"
            );
        }
        let grid = GridCorrection {
            first_downbeat_seconds: 0.1,
            bpm: 124.0,
        };
        assert_eq!(Correction::of_grid(grid).grid, Some(grid));
        assert!(
            Correction::of_grid(grid)
                .with_grid(None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_correction_wins_and_is_no_longer_rated_or_listed_for_review() {
        let analysis = doubtful();
        assert!(analysis.needs_review(TempoRange::DEFAULT));
        let corrected = Correction::of_key(Key::new(4, Mode::Minor))
            .with_bpm(Some(87.0))
            .unwrap()
            .apply(analysis);
        assert_eq!(corrected.key, Some(Key::new(4, Mode::Minor)));
        assert_eq!(corrected.bpm, Some(87.0));
        assert_eq!(corrected.key_runner_up, None);
        assert_eq!(corrected.key_confidence(), None);
        assert_eq!(corrected.tempo_confidence(), None);
        assert!(!corrected.needs_review(TempoRange::DEFAULT));
        assert_eq!(corrected.energy, Some(6), "the rest of the analysis stays");
    }

    #[test]
    fn correcting_only_the_key_keeps_the_detected_tempo_and_its_rating() {
        let corrected = Correction::of_key(Key::new(4, Mode::Minor)).apply(doubtful());
        assert_eq!(corrected.bpm, Some(174.0));
        assert_eq!(corrected.tempo_confidence(), Some(Confidence::Low));
        assert!(
            corrected.needs_review(TempoRange::DEFAULT),
            "the tempo is still doubtful"
        );
    }

    #[test]
    fn a_corrected_energy_sets_only_the_energy() {
        let grid = BeatGrid {
            first_downbeat_seconds: 0.1,
            bpm: 174.0,
            salience: 2.0,
            drift_seconds: Some(0.01),
        };
        let analysis = TrackAnalysis {
            beat_grid: Some(grid),
            ..doubtful()
        };
        let corrected = Correction::of_energy(9).unwrap().apply(analysis.clone());
        assert_eq!(corrected.energy, Some(9));
        assert_eq!(
            corrected,
            TrackAnalysis {
                energy: Some(9),
                ..analysis
            }
        );
        assert!(!Correction::of_energy(9).unwrap().is_empty());
    }

    #[test]
    fn an_energy_outside_one_to_ten_is_refused() {
        for energy in [0, 11, 255] {
            assert!(
                matches!(
                    Correction::of_energy(energy),
                    Err(EuphoriaError::InvalidCorrection { .. })
                ),
                "{energy}"
            );
        }
        assert_eq!(Correction::of_energy(1).unwrap().energy, Some(1));
        assert_eq!(Correction::of_energy(10).unwrap().energy, Some(10));
        assert_eq!(
            Correction::of_energy(4).unwrap().with_energy(None).unwrap(),
            Correction::default()
        );
    }

    #[test]
    fn an_empty_correction_changes_nothing() {
        assert!(Correction::default().is_empty());
        assert_eq!(Correction::default().apply(doubtful()), doubtful());
    }

    #[test]
    fn a_tempo_that_is_not_a_positive_number_is_refused() {
        for bpm in [0.0, -120.0, f32::NAN, f32::INFINITY, 1000.0] {
            assert!(
                matches!(
                    Correction::of_bpm(bpm),
                    Err(EuphoriaError::InvalidCorrection { .. })
                ),
                "{bpm}"
            );
        }
        assert_eq!(Correction::of_bpm(87.5).unwrap().bpm, Some(87.5));
        assert_eq!(
            Correction::of_bpm(87.5).unwrap().with_bpm(None).unwrap(),
            Correction::default()
        );
    }

    #[test]
    fn the_set_stage_reads_the_corrected_tempo_and_otherwise_the_default_range() {
        let detected = doubtful();
        assert_eq!(detected.stage_features().tempo, Some(174.0));
        let in_other_range = doubtful().with_tempo_range(TempoRange::new(70.0, 140.0).unwrap());
        assert_eq!(in_other_range.bpm, Some(87.0));
        assert_eq!(in_other_range.stage_features().tempo, Some(174.0));
        let corrected = Correction::of_bpm(120.0).unwrap().apply(in_other_range);
        assert_eq!(corrected.stage_features().tempo, Some(120.0));
    }
}
