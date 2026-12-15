// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a mashup lines up: the bar of the instrumental track where the
//! vocal track's vocals should start over it. The bars of both tracks come
//! from the transition planner's lanes, and a lineup is scored on where the
//! vocal track sings, where both sing at once, and on phrases.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::mashup::Side;
use super::transition::{BarLane, PHRASE_BARS, Presence, SectionLabel, TrackLanes};

/// The longest a lineup lasts, in bars: a verse and a chorus, no more.
pub const MAX_LINEUP_BARS: usize = 64;

/// The bars counted between two starts of the vocals when a track has no
/// sections to start them on.
pub const LINEUP_PHRASE_BARS: usize = 8;

/// The bars a vocal track sings at once, counted a sung bar.
pub const SUNG_BAR_WEIGHT: f32 = 1.0;
/// A bar where both tracks sing costs three times a sung bar.
pub const CLASH_BAR_WEIGHT: f32 = 3.0;
/// A lineup whose two starts are on phrases gains this much.
pub const PHRASE_ALIGNMENT_BONUS: f32 = 4.0;
/// A lineup starting on the drop or breakdown of the instrumental, where
/// the vocal track starts a main section, gains this much.
pub const SECTION_MATCH_BONUS: f32 = 2.0;

/// Where a mashup starts: the vocal track's bar [`Lineup::vocal_start_bar`]
/// plays at the instrumental track's bar [`Lineup::instrumental_start_bar`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Lineup {
    /// Which deck carries the vocal track.
    pub vocal_side: Side,
    /// The bar of the instrumental track it starts at, counted from 0 at
    /// its first downbeat.
    pub instrumental_start_bar: usize,
    /// The bar of the vocal track it starts at, counted the same way.
    pub vocal_start_bar: usize,
    /// How many bars the lineup lasts, until either track ends or
    /// [`MAX_LINEUP_BARS`] bars are reached.
    pub bars: usize,
    /// The bars where the vocal track sings.
    pub sung_bars: usize,
    /// The bars where both tracks sing at once.
    pub clash_bars: usize,
    /// True when both start bars are a section start or a multiple of
    /// [`LINEUP_PHRASE_BARS`] bars from the first downbeat.
    pub phrase_aligned: bool,
    /// How well the lineup works, higher better.
    pub score: f32,
}

/// What each track does in one bar of the overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarState {
    /// Neither sings.
    Neither,
    /// Only the instrumental track's vocals sound.
    InstrumentalSings,
    /// Only the vocal track sings.
    VocalSings,
    /// Both sing.
    Both,
}

/// What the two tracks do in each bar of `lineup`, in order.
pub fn clash_timeline(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    lineup: &Lineup,
) -> Vec<BarState> {
    (0..lineup.bars)
        .map(|offset| {
            let instrumental_bar = instrumental
                .bars
                .get(lineup.instrumental_start_bar + offset);
            let vocal_bar = vocal.bars.get(lineup.vocal_start_bar + offset);
            bar_state(instrumental_bar, vocal_bar)
        })
        .collect()
}

/// The ranked places the vocals of the vocal track can start over the
/// instrumental track, best first.
///
/// A vocal start is the first bar of a section where the vocal track sings;
/// with no sections to start on, it is any 8th bar where the vocals come in
/// after silence. Every instrumental start is an 8 bar phrase boundary.
/// A lineup is scored on its sung bars, minus its clash bars at three
/// times, plus bonuses for phrase alignment and for the instrumental
/// starting on a drop or breakdown while the vocal track starts a main
/// section. At most `limit` are returned. The list is empty when
/// neither track's stems were measured.
pub fn mashup_lineups(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    vocal_side: Side,
    limit: usize,
) -> Vec<Lineup> {
    if !instrumental.stems_known && !vocal.stems_known {
        return Vec::new();
    }
    let mut lineups: Vec<Lineup> = vocal_start_bars(vocal)
        .into_iter()
        .flat_map(|vocal_start| {
            (0..instrumental.bars.len())
                .step_by(PHRASE_BARS)
                .map(move |instrumental_start| {
                    evaluate(
                        instrumental,
                        vocal,
                        vocal_start,
                        instrumental_start,
                        vocal_side,
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    lineups.sort_by(|first, second| {
        second
            .score
            .total_cmp(&first.score)
            .then_with(|| {
                first
                    .instrumental_start_bar
                    .cmp(&second.instrumental_start_bar)
            })
            .then_with(|| first.vocal_start_bar.cmp(&second.vocal_start_bar))
    });
    lineups.truncate(limit);
    lineups
}

fn evaluate(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    vocal_start: usize,
    instrumental_start: usize,
    vocal_side: Side,
) -> Lineup {
    let bars = overlap_bars(instrumental, vocal, instrumental_start, vocal_start);
    let mut sung_bars = 0;
    let mut clash_bars = 0;
    for offset in 0..bars {
        let sings = |bar: Option<&BarLane>| bar.is_some_and(|bar| bar.vocals == Presence::Present);
        let (vocal_sings, instrumental_sings) = (
            sings(vocal.bars.get(vocal_start + offset)),
            sings(instrumental.bars.get(instrumental_start + offset)),
        );
        sung_bars += vocal_sings as usize;
        clash_bars += (vocal_sings && instrumental_sings) as usize;
    }
    let phrase_aligned =
        phrase_start(vocal, vocal_start) && phrase_start(instrumental, instrumental_start);
    let score = sung_bars as f32 * SUNG_BAR_WEIGHT - clash_bars as f32 * CLASH_BAR_WEIGHT
        + phrase_aligned as usize as f32 * PHRASE_ALIGNMENT_BONUS
        + section_bonus(instrumental, vocal, instrumental_start, vocal_start) as usize as f32
            * SECTION_MATCH_BONUS;
    Lineup {
        vocal_side,
        instrumental_start_bar: instrumental_start,
        vocal_start_bar: vocal_start,
        bars,
        sung_bars,
        clash_bars,
        phrase_aligned,
        score,
    }
}

/// How many bars the overlap of the two starts lasts: until either track
/// ends, and never more than [`MAX_LINEUP_BARS`].
fn overlap_bars(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    instrumental_start: usize,
    vocal_start: usize,
) -> usize {
    (instrumental.bars.len().saturating_sub(instrumental_start))
        .min(vocal.bars.len().saturating_sub(vocal_start))
        .min(MAX_LINEUP_BARS)
}

/// The bars of the vocal track the vocals can start on: the first bar of
/// each section where vocals sound, or, with no sections, every 8th bar
/// where the vocals come in after silence.
fn vocal_start_bars(vocal: &TrackLanes) -> Vec<usize> {
    let section_starts: Vec<usize> = vocal
        .sections
        .iter()
        .filter(|section| {
            section.start_bar < vocal.bars.len()
                && vocal
                    .bars
                    .get(section.start_bar)
                    .is_some_and(|bar| bar.vocals == Presence::Present)
        })
        .map(|section| section.start_bar)
        .collect();
    if !section_starts.is_empty() {
        return section_starts;
    }
    vocal
        .bars
        .iter()
        .enumerate()
        .filter(|(bar, lane)| {
            lane.vocals == Presence::Present
                && bar.is_multiple_of(LINEUP_PHRASE_BARS)
                && vocal
                    .bars
                    .get(bar.saturating_sub(1))
                    .is_none_or(|previous| previous.vocals != Presence::Present)
        })
        .map(|(bar, _)| bar)
        .collect()
}

/// True when `bar` is a section start or a multiple of [`PHRASE_BARS`]
/// bars from the first downbeat.
fn phrase_start(lanes: &TrackLanes, bar: usize) -> bool {
    bar.is_multiple_of(PHRASE_BARS)
        || lanes
            .sections
            .iter()
            .any(|section| section.start_bar == bar)
}

/// True when the instrumental starts on a drop or a breakdown, where the
/// vocal track starts a main section: where a vocal over an instrumental
/// usually lands.
fn section_bonus(
    instrumental: &TrackLanes,
    vocal: &TrackLanes,
    instrumental_start: usize,
    vocal_start: usize,
) -> bool {
    let instrumental_label = |lanes: &TrackLanes, bar: usize| {
        lanes
            .sections
            .iter()
            .filter(|section| section.start_bar <= bar)
            .max_by_key(|section| section.start_bar)
            .map(|section| section.label)
            .or_else(|| lanes.bars.get(bar).and_then(|lane| lane.section))
    };
    let drops = matches!(
        instrumental_label(instrumental, instrumental_start),
        Some(SectionLabel::Drop) | Some(SectionLabel::Breakdown)
    );
    let sings = matches!(
        instrumental_label(vocal, vocal_start),
        Some(SectionLabel::Main) | Some(SectionLabel::Section)
    );
    drops && sings
}

fn bar_state(instrumental: Option<&BarLane>, vocal: Option<&BarLane>) -> BarState {
    let sings = |bar: Option<&BarLane>| bar.is_some_and(|bar| bar.vocals == Presence::Present);
    match (sings(instrumental), sings(vocal)) {
        (true, true) => BarState::Both,
        (true, false) => BarState::InstrumentalSings,
        (false, true) => BarState::VocalSings,
        (false, false) => BarState::Neither,
    }
}

/// The line a list of lineups shows for one of them, with the deck letters
/// of each side.
pub fn lineup_line(lineup: &Lineup) -> String {
    let vocal_letter = lineup.vocal_side.letter();
    let instrumental_letter = lineup.vocal_side.other().letter();
    let clash = match lineup.clash_bars {
        0 => "no clash".to_string(),
        1 => "1 bar clash".to_string(),
        bars => format!("{bars} bars clash"),
    };
    format!(
        "{vocal_letter}'s vocal from bar {} over {instrumental_letter} from bar {} \u{b7} {} bars sung \u{b7} {clash}",
        lineup.vocal_start_bar + 1,
        lineup.instrumental_start_bar + 1,
        lineup.sung_bars,
    )
}

impl fmt::Display for BarState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words = match self {
            Self::Neither => "neither sings",
            Self::InstrumentalSings => "only the instrumental sings",
            Self::VocalSings => "only the vocals sing",
            Self::Both => "both sing",
        };
        formatter.write_str(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harmony::transition::{BarLane, PlanSection, SectionLabel, TrackLanes};

    const BAR_SECONDS: f64 = 2.0;

    fn lanes(
        bar_count: usize,
        vocals: impl Fn(usize) -> bool,
        sections: &[(usize, SectionLabel)],
    ) -> TrackLanes {
        TrackLanes {
            bar_seconds: BAR_SECONDS,
            bars: (0..bar_count)
                .map(|bar| BarLane {
                    bar,
                    start_seconds: bar as f64 * BAR_SECONDS,
                    section: sections
                        .iter()
                        .filter(|(start, _)| *start <= bar)
                        .map(|(_, label)| *label)
                        .next_back(),
                    energy: None,
                    vocals: if vocals(bar) {
                        Presence::Present
                    } else {
                        Presence::Absent
                    },
                    bass: Presence::Absent,
                    drums: Presence::Absent,
                })
                .collect(),
            stems_known: true,
            sections: sections
                .iter()
                .map(|(start_bar, label)| PlanSection {
                    start_bar: *start_bar,
                    label: *label,
                })
                .collect(),
        }
    }

    /// 128 bars: a vocal from bar 32 (its "chorus"), then silence.
    fn singer() -> TrackLanes {
        lanes(
            128,
            |bar| (32..64).contains(&bar),
            &[
                (0, SectionLabel::Start),
                (32, SectionLabel::Main),
                (64, SectionLabel::Breakdown),
                (80, SectionLabel::Drop),
            ],
        )
    }

    /// 128 bars: vocals in 8 bars, from 48 to 56.
    fn bed() -> TrackLanes {
        lanes(
            128,
            |bar| (48..56).contains(&bar),
            &[
                (0, SectionLabel::Start),
                (16, SectionLabel::Main),
                (40, SectionLabel::Breakdown),
                (56, SectionLabel::Drop),
            ],
        )
    }

    #[test]
    fn a_vocal_starting_at_a_chorus_over_a_break_ranks_first() {
        let instrumental = bed();
        let vocal = singer();
        // The drop of the instrumental at bar 56 sits under the vocal
        // section at 32, but the breakdown at 40 sits at a phrase: the
        // ranking leads with the phrase-aligned, clash-free start.
        let ranked = mashup_lineups(&instrumental, &vocal, Side::Reference, 10);
        assert!(!ranked.is_empty());
        let best = ranked.first().unwrap();
        assert_eq!(best.vocal_start_bar, 32, "the start of the singing");
        assert_eq!(best.clash_bars, 0);
        assert_eq!(best.sung_bars, 32, "the whole verse, no clash");
    }

    #[test]
    fn a_lineup_with_clashes_ranks_below_one_without() {
        // Two instrumental tracks of the same singing, started on the
        // same bar, the same phrase and the same section shape: one has
        // its own vocals under the vocal track, the other does not.
        let vocal = singer();
        let clashing = lanes(
            128,
            |bar| (32..64).contains(&bar),
            &[(0, SectionLabel::Start), (32, SectionLabel::Main)],
        );
        let clean = lanes(
            128,
            |_| false,
            &[(0, SectionLabel::Start), (32, SectionLabel::Main)],
        );
        let clashy = evaluate(&clashing, &vocal, 32, 32, Side::Reference);
        let clear = evaluate(&clean, &vocal, 32, 32, Side::Reference);
        assert!(clashy.clash_bars > 0 && clear.clash_bars == 0);
        assert!(clashy.score < clear.score);
    }

    #[test]
    fn phrase_alignment_beats_misalignment_at_equal_sung_bars() {
        // One vocal start over two instrumentals that sing the same
        // bars: one is started on a phrase, the other a bar off it.
        let vocal = singer();
        let singing = |bar: usize| (32..64).contains(&bar);
        let aligned = lanes(
            128,
            singing,
            &[(0, SectionLabel::Start), (32, SectionLabel::Main)],
        );
        let mut misaligned = aligned.clone();
        misaligned.sections.clear();
        let on_phrase = evaluate(&aligned, &vocal, 32, 32, Side::Reference);
        let off_phrase = evaluate(&misaligned, &vocal, 32, 33, Side::Reference);
        assert_eq!(on_phrase.sung_bars, off_phrase.sung_bars);
        assert!(on_phrase.phrase_aligned);
        assert!(!off_phrase.phrase_aligned);
        assert!(on_phrase.score > off_phrase.score);
    }

    #[test]
    fn without_stems_there_are_no_lineups() {
        let mut instrumental = bed();
        instrumental.stems_known = false;
        let mut vocal = singer();
        vocal.stems_known = false;
        assert!(mashup_lineups(&instrumental, &vocal, Side::Reference, 5).is_empty());
    }

    #[test]
    fn the_timeline_marks_both_exactly_at_the_clash_bars() {
        let instrumental = bed();
        let vocal = singer();
        // Started at bar 48 of each, the singing of the two overlaps in
        // bars 48 to 56.
        let lineup = Lineup {
            vocal_side: Side::Reference,
            instrumental_start_bar: 48,
            vocal_start_bar: 48,
            bars: 16,
            sung_bars: 16,
            clash_bars: 8,
            phrase_aligned: true,
            score: 0.0,
        };
        let timeline = clash_timeline(&instrumental, &vocal, &lineup);
        assert_eq!(timeline.len(), lineup.bars);
        assert_eq!(
            timeline
                .iter()
                .filter(|state| **state == BarState::Both)
                .count(),
            lineup.clash_bars
        );
        assert_eq!(timeline[0], BarState::Both);
        assert_eq!(timeline[7], BarState::Both);
        assert_eq!(timeline[8], BarState::VocalSings);
        assert_eq!(timeline[15], BarState::VocalSings);
    }

    #[test]
    fn a_lineup_stops_at_the_end_of_a_track_or_at_64_bars() {
        // Both tracks are 40 bars long. The 64 bar cap holds every
        // lineup of the vocal track's first bar to 40 bars, to the end
        // of both tracks, and a lineup of a later section start stops
        // at the end too.
        let both_singing =
            |sections: &[(usize, SectionLabel)]| -> TrackLanes { lanes(40, |_| true, sections) };
        let vocal = both_singing(&[(0, SectionLabel::Start), (8, SectionLabel::Section)]);
        let instrumental = both_singing(&[(0, SectionLabel::Start), (16, SectionLabel::Main)]);
        let ranked = mashup_lineups(&instrumental, &vocal, Side::Reference, usize::MAX);
        for lineup in &ranked {
            assert!(lineup.bars <= MAX_LINEUP_BARS);
            assert!(
                lineup.vocal_start_bar + lineup.bars <= vocal.bars.len()
                    && lineup.instrumental_start_bar + lineup.bars <= instrumental.bars.len()
            );
        }
        let bars_of = |vocal_start: usize, instrumental_start: usize| {
            ranked
                .iter()
                .find(|lineup| {
                    lineup.vocal_start_bar == vocal_start
                        && lineup.instrumental_start_bar == instrumental_start
                })
                .unwrap()
                .bars
        };
        assert_eq!(bars_of(8, 0), 32, "to the end of the tracks");
        assert_eq!(bars_of(8, 32), 8, "the instrumental ends first");
        assert_eq!(bars_of(0, 0), 40, "to the end of the tracks");
    }

    #[test]
    fn the_line_names_the_decks_the_bars_the_singing_and_the_clash() {
        let instrumental = bed();
        let vocal = singer();
        let mut lineup = mashup_lineups(&instrumental, &vocal, Side::Candidate, 1).remove(0);
        assert_eq!(
            lineup_line(&lineup),
            format!(
                "B's vocal from bar {} over A from bar {} \u{b7} {} bars sung \u{b7} no clash",
                lineup.vocal_start_bar + 1,
                lineup.instrumental_start_bar + 1,
                lineup.sung_bars
            )
        );
        lineup.clash_bars = 2;
        assert!(lineup_line(&lineup).ends_with("2 bars clash"));
    }

    #[test]
    fn the_drop_under_a_chorus_gains_the_section_bonus() {
        // The vocal starts on Main at 32; the instrumental starts on its
        // Drop at 56 with its own vocals only to 56.
        let instrumental = bed();
        let vocal = singer();
        let at_drop = evaluate(&instrumental, &vocal, 32, 56, Side::Reference);
        let at_break = evaluate(&instrumental, &vocal, 32, 40, Side::Reference);
        assert!(at_drop.score > at_break.score - 1.0);
        // The section bonus itself: same everything, one starts on the
        // drop of the instrumental and the other on its main.
        let plain = lanes(
            128,
            |_| true,
            &[(0, SectionLabel::Start), (56, SectionLabel::Main)],
        );
        let dropping = lanes(
            128,
            |_| true,
            &[(0, SectionLabel::Start), (56, SectionLabel::Drop)],
        );
        let with_bonus = evaluate(&dropping, &vocal, 32, 56, Side::Reference);
        let without_bonus = evaluate(&plain, &vocal, 32, 56, Side::Reference);
        assert!(
            (with_bonus.score - without_bonus.score - SECTION_MATCH_BONUS).abs() < 1e-6,
            "{with_bonus:?} against {without_bonus:?}"
        );
    }
}
