// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which filter hides the most tracks from a short suggestion list: the
//! ranking is run again with each active filter turned off in turn, and the
//! one that would add the most tracks is named, with a line to turn it off.
//! The counts are worked out when a list is ranked, not on every frame.

use std::path::PathBuf;

use crate::decks::{SuggestionFilter, SuggestionScope};
use crate::favorites::Favorites;
use crate::library::Library;
use crate::next_rail::{EnergyChoice, NextQuery, NextRow, rank_after};
use crate::track_filters::TrackFilters;

/// A short list has fewer rows than this, or than its own limit when that
/// is lower: a list that is full is never short.
pub(crate) const HINT_ROW_LIMIT: usize = 10;

/// The control "Turn it off" clears: one saved suggestion filter, the key
/// moves back to the default moves, one field of the filter bar, or the
/// pool back to the whole library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FilterControl {
    Genre,
    TempoRange,
    EnergyRange,
    KeyMoves,
    Pool,
    /// One of the filter bar's fields: its tempo, energy or quality chips.
    FilterBar(FilterBarField),
}

/// One field of the filter bar of the track list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FilterBarField {
    Tempo,
    Energy,
    Quality,
}

/// One filter of a suggestion list, active or not, with the control that
/// clears it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FilterToggle {
    pub(crate) control: FilterControl,
    /// The name the hint uses, such as "genre filter".
    pub(crate) name: &'static str,
    /// True while the filter is on.
    pub(crate) is_active: bool,
}

/// Which filter of a suggestion list hides the most tracks, with how many
/// more would be listed without it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FilterHint {
    pub(crate) control: FilterControl,
    /// The name the hint says, such as "genre filter".
    pub(crate) name: &'static str,
    /// How many more tracks would be listed with it turned off.
    pub(crate) more: usize,
}

impl FilterHint {
    /// The line under a short list: "Without the genre filter, 44 more
    /// would fit".
    pub(crate) fn line(&self) -> String {
        format!("Without the {}, {} more would fit", self.name, self.more)
    }
}

/// The candidate filters of the saved suggestion pool and the pool itself,
/// each with the control that clears it. The tempo window is never a
/// candidate, since the core's window always applies.
pub(crate) fn suggestion_toggles(
    filter: &SuggestionFilter,
    scope: SuggestionScope,
) -> Vec<FilterToggle> {
    vec![
        FilterToggle {
            control: FilterControl::Genre,
            name: "genre filter",
            is_active: filter
                .genre
                .as_deref()
                .is_some_and(|genre| !genre.trim().is_empty()),
        },
        FilterToggle {
            control: FilterControl::EnergyRange,
            name: "energy range",
            is_active: filter.energy_min.is_some() || filter.energy_max.is_some(),
        },
        FilterToggle {
            control: FilterControl::TempoRange,
            name: "tempo range",
            is_active: filter.bpm_min.is_some() || filter.bpm_max.is_some(),
        },
        FilterToggle {
            control: FilterControl::KeyMoves,
            name: "key moves",
            is_active: filter.relations.is_some(),
        },
        FilterToggle {
            control: FilterControl::Pool,
            name: "pool",
            is_active: scope != SuggestionScope::Library,
        },
    ]
}

/// The filter bar's tempo, energy and quality filters, each named for the
/// line under the list.
pub(crate) fn track_filter_toggles(filters: &TrackFilters) -> Vec<FilterToggle> {
    vec![
        FilterToggle {
            control: FilterControl::FilterBar(FilterBarField::Tempo),
            name: "tempo filter",
            is_active: filters.bpm_min.is_some() || filters.bpm_max.is_some(),
        },
        FilterToggle {
            control: FilterControl::FilterBar(FilterBarField::Energy),
            name: "energy filter",
            is_active: filters.energy_min.is_some() || filters.energy_max.is_some(),
        },
        FilterToggle {
            control: FilterControl::FilterBar(FilterBarField::Quality),
            name: "quality filter",
            is_active: !filters.qualities.is_empty(),
        },
    ]
}

/// True when any candidate filter is on.
pub(crate) fn any_active(toggles: &[FilterToggle]) -> bool {
    toggles.iter().any(|toggle| toggle.is_active)
}

/// Every active candidate filter, key moves against the default moves and
/// the pool against the whole library. Empty when no candidate is on.
pub(crate) fn active_toggles(
    filter: &SuggestionFilter,
    scope: SuggestionScope,
    track_filters: &TrackFilters,
) -> Vec<FilterToggle> {
    suggestion_toggles(filter, scope)
        .into_iter()
        .chain(track_filter_toggles(track_filters))
        .filter(|toggle| toggle.is_active)
        .collect()
}

/// Picks the filter that hides the most tracks from a short list:
/// `count` returns how many more tracks a filter lists when it is the only
/// one cleared. Keeps the filters that add at least one track, best first;
/// ties keep the order the candidates were listed in.
pub(crate) fn pick_best_hint(
    toggles: &[FilterToggle],
    count: impl Fn(FilterToggle) -> usize,
) -> Option<FilterHint> {
    let mut hints: Vec<FilterHint> = toggles
        .iter()
        .copied()
        .map(|toggle| FilterHint {
            control: toggle.control,
            name: toggle.name,
            more: count(toggle),
        })
        .filter(|hint| hint.more >= 1)
        .collect();
    hints.sort_by_key(|hint| std::cmp::Reverse(hint.more));
    hints.into_iter().next()
}

/// Clears a filter of its control: one saved suggestion field, the key
/// moves back to the default moves, one field of the filter bar, or the
/// pool back to the whole library.
pub(crate) fn clear_filter(
    control: FilterControl,
    filter: &mut SuggestionFilter,
    scope: &mut SuggestionScope,
    track_filters: &mut TrackFilters,
) {
    match control {
        FilterControl::Genre => filter.genre = None,
        FilterControl::TempoRange => {
            filter.bpm_min = None;
            filter.bpm_max = None;
        }
        FilterControl::EnergyRange => {
            filter.energy_min = None;
            filter.energy_max = None;
        }
        FilterControl::KeyMoves => filter.relations = None,
        FilterControl::FilterBar(FilterBarField::Tempo) => {
            track_filters.bpm_min = None;
            track_filters.bpm_max = None;
        }
        FilterControl::FilterBar(FilterBarField::Energy) => {
            track_filters.energy_min = None;
            track_filters.energy_max = None;
        }
        FilterControl::FilterBar(FilterBarField::Quality) => track_filters.qualities.clear(),
        FilterControl::Pool => *scope = SuggestionScope::Library,
    }
}

/// The element id of the "Turn it off" control of the filter a hint names,
/// keyed on the list's id prefix and the filter's name.
pub(crate) fn turn_off_id(prefix: &str, name: &str) -> gpui::SharedString {
    gpui::SharedString::from(format!("{prefix}-{}", name.replace(' ', "-")))
}

/// What one suggestion list holds after it was ranked: its rows and the
/// filter that hides the most tracks from it, when it is short. The hint is
/// worked out here, once per ranking, not on every frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RankedSuggestions {
    pub(crate) rows: Vec<NextRow>,
    pub(crate) hint: Option<FilterHint>,
}

/// What one suggestion list ranks from.
#[derive(Debug, Clone)]
pub(crate) struct ListQuery {
    /// The track the list follows: the playing track for "Next after" and
    /// the inspector's list, deck A's for "Next on deck B".
    pub(crate) reference_index: usize,
    pub(crate) energy: EnergyChoice,
    pub(crate) track_filters: TrackFilters,
    pub(crate) suggestion_filter: SuggestionFilter,
    /// Which pool the suggestions come from, and its tracks as library
    /// indexes, so a hint can rerun the ranking with the pool cleared.
    pub(crate) pool: (SuggestionScope, Vec<usize>),
    /// Tracks already played this session; the lists under the decks pass
    /// none.
    pub(crate) played: Vec<PathBuf>,
    pub(crate) limit: usize,
}

impl ListQuery {
    /// The rows and the hint of the list, ranked over `library` and
    /// `favorites`.
    pub(crate) fn rank(&self, library: &Library, favorites: &Favorites) -> RankedSuggestions {
        let rows = self.rank_rows(library, favorites);
        let listed = rows.len();
        let hint = if listed >= HINT_ROW_LIMIT.min(self.limit) {
            None
        } else {
            self.best_hint(library, favorites)
        };
        RankedSuggestions { rows, hint }
    }

    /// The rows the query ranks, best first.
    pub(crate) fn rank_rows(&self, library: &Library, favorites: &Favorites) -> Vec<NextRow> {
        let Some(reference) = library.track(self.reference_index) else {
            return Vec::new();
        };
        let (pool, indexes) = &self.pool;
        let indexes = match pool {
            SuggestionScope::Library => (0..library.tracks().len()).collect(),
            _ => indexes.clone(),
        };
        rank_after(
            reference,
            Some(&reference.path),
            |candidate| {
                favorites
                    .transition(&reference.path, &candidate.path)
                    .is_some()
            },
            &NextQuery {
                library,
                favorites,
                playing_index: self.reference_index,
                energy: self.energy,
                track_filters: &self.track_filters,
                suggestion_filter: &self.suggestion_filter,
                pool: &indexes,
                played: &self.played,
                limit: self.limit,
            },
        )
    }

    /// Which active filter hides the most tracks from the ranked list: the
    /// ranking is run again with each one cleared in turn, and with and
    /// without every reranking done without the list's limit, so the limit
    /// itself hides nothing, and the one that would list the most more
    /// tracks is named.
    fn best_hint(&self, library: &Library, favorites: &Favorites) -> Option<FilterHint> {
        let candidates = active_toggles(&self.suggestion_filter, self.pool.0, &self.track_filters);
        if !any_active(&candidates) {
            return None;
        }
        let listed_all = self.count_with(library, favorites, None);
        let count = move |toggle: FilterToggle| {
            self.count_with(library, favorites, Some(toggle.control))
                .saturating_sub(listed_all)
        };
        pick_best_hint(&candidates, count)
    }

    /// How many tracks this query would list, with every filter it holds,
    /// minus the one `cleared` names when given, ranked without the limit.
    fn count_with(
        &self,
        library: &Library,
        favorites: &Favorites,
        cleared: Option<FilterControl>,
    ) -> usize {
        let mut filters = self.suggestion_filter.clone();
        let mut scope = self.pool.0;
        let mut track_filters = self.track_filters.clone();
        if let Some(control) = cleared {
            clear_filter(control, &mut filters, &mut scope, &mut track_filters);
        }
        ListQuery {
            reference_index: self.reference_index,
            energy: self.energy,
            track_filters,
            suggestion_filter: filters,
            pool: (scope, self.pool.1.clone()),
            played: self.played.clone(),
            limit: usize::MAX,
        }
        .rank_rows(library, favorites)
        .len()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use euphoria_core::TrackAnalysis;

    use super::*;

    /// One analyzed track at a fixed key, tempo and energy.
    fn analyzed(path: &'static str) -> (&'static str, &'static str, f32, u8) {
        (path, "8A", 124.0, 6)
    }

    /// A library of `tracks` with the genres given for the paths, read as
    /// tags would be.
    fn library_of(
        tracks: &[(&'static str, &'static str, f32, u8)],
        genres: &[(&'static str, &str)],
    ) -> Library {
        let mut library = Library::default();
        for (name, key, bpm, energy) in tracks {
            let path = PathBuf::from(name);
            library.add_files(vec![path.clone()]);
            library.record_outcome(
                &path,
                Ok(TrackAnalysis {
                    duration_seconds: 300.0,
                    key: Some(key.parse().unwrap()),
                    bpm: Some(*bpm),
                    energy: Some(*energy),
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
        for (path, genre) in genres {
            library.set_names(
                Path::new(path),
                euphoria_core::TrackName {
                    title: None,
                    artist: None,
                    album: None,
                    genre: Some(genre.to_string()),
                    key: None,
                },
            );
        }
        library
    }

    #[test]
    fn a_short_list_names_the_genre_filter_and_counts_what_it_hides() {
        let library = library_of(
            &[
                analyzed("/music/playing.flac"),
                analyzed("/music/house-1.flac"),
                analyzed("/music/house-2.flac"),
                analyzed("/music/techno-1.flac"),
                analyzed("/music/techno-2.flac"),
                analyzed("/music/techno-3.flac"),
                analyzed("/music/techno-4.flac"),
            ],
            &[
                ("/music/house-1.flac", "Deep House"),
                ("/music/house-2.flac", "House"),
                ("/music/techno-1.flac", "Techno"),
                ("/music/techno-2.flac", "Techno"),
                ("/music/techno-3.flac", "Techno"),
                ("/music/techno-4.flac", "Techno"),
            ],
        );
        let query = ListQuery {
            reference_index: 0,
            energy: EnergyChoice::Keep,
            track_filters: TrackFilters::default(),
            suggestion_filter: SuggestionFilter {
                genre: Some("house".to_string()),
                ..SuggestionFilter::default()
            },
            pool: (SuggestionScope::Library, Vec::new()),
            played: Vec::new(),
            limit: 40,
        };
        let ranked = query.rank(&library, &Favorites::default());
        assert_eq!(ranked.rows.len(), 2);
        let hint = ranked.hint.as_ref().unwrap();
        assert_eq!(hint.name, "genre filter");
        assert_eq!(
            hint.more, 4,
            "six tracks in all, two under the genre filter"
        );
        assert_eq!(hint.line(), "Without the genre filter, 4 more would fit");
    }

    #[test]
    fn a_long_list_has_no_hint_even_with_a_filter_on() {
        let library = library_of(
            &[
                analyzed("/music/playing.flac"),
                analyzed("/music/house-1.flac"),
                analyzed("/music/house-2.flac"),
                analyzed("/music/house-3.flac"),
                analyzed("/music/house-4.flac"),
                analyzed("/music/house-5.flac"),
                analyzed("/music/house-6.flac"),
                analyzed("/music/house-7.flac"),
                analyzed("/music/house-8.flac"),
                analyzed("/music/house-9.flac"),
                analyzed("/music/house-10.flac"),
                analyzed("/music/techno-1.flac"),
            ],
            &[
                ("/music/playing.flac", "House"),
                ("/music/house-1.flac", "House"),
                ("/music/house-2.flac", "House"),
                ("/music/house-3.flac", "House"),
                ("/music/house-4.flac", "House"),
                ("/music/house-5.flac", "House"),
                ("/music/house-6.flac", "House"),
                ("/music/house-7.flac", "House"),
                ("/music/house-8.flac", "House"),
                ("/music/house-9.flac", "House"),
                ("/music/house-10.flac", "House"),
                ("/music/techno-1.flac", "Techno"),
            ],
        );
        let query = ListQuery {
            reference_index: 0,
            energy: EnergyChoice::Keep,
            track_filters: TrackFilters::default(),
            suggestion_filter: SuggestionFilter {
                genre: Some("house".to_string()),
                ..SuggestionFilter::default()
            },
            pool: (SuggestionScope::Library, Vec::new()),
            played: Vec::new(),
            limit: 40,
        };
        let ranked = query.rank(&library, &Favorites::default());
        assert_eq!(ranked.rows.len(), 10);
        assert_eq!(ranked.hint, None, "ten rows is not short");
    }

    #[test]
    fn a_list_that_fills_its_limit_has_no_hint() {
        let library = library_of(
            &[
                analyzed("/music/playing.flac"),
                analyzed("/music/house-1.flac"),
                analyzed("/music/house-2.flac"),
                analyzed("/music/house-3.flac"),
                analyzed("/music/techno-1.flac"),
            ],
            &[
                ("/music/playing.flac", "House"),
                ("/music/house-1.flac", "House"),
                ("/music/house-2.flac", "House"),
                ("/music/house-3.flac", "House"),
                ("/music/techno-1.flac", "Techno"),
            ],
        );
        let query = ListQuery {
            reference_index: 0,
            energy: EnergyChoice::Keep,
            track_filters: TrackFilters::default(),
            suggestion_filter: SuggestionFilter {
                genre: Some("house".to_string()),
                ..SuggestionFilter::default()
            },
            pool: (SuggestionScope::Library, Vec::new()),
            played: Vec::new(),
            limit: 3,
        };
        let ranked = query.rank(&library, &Favorites::default());
        assert_eq!(ranked.rows.len(), 3);
        assert_eq!(ranked.hint, None, "a full list is not short");
    }

    #[test]
    fn a_short_list_with_no_active_filter_has_no_hint() {
        let library = library_of(
            &[
                analyzed("/music/playing.flac"),
                analyzed("/music/level.flac"),
            ],
            &[
                ("/music/playing.flac", "House"),
                ("/music/level.flac", "House"),
            ],
        );
        let query = ListQuery {
            reference_index: 0,
            energy: EnergyChoice::Keep,
            track_filters: TrackFilters::default(),
            suggestion_filter: SuggestionFilter::default(),
            pool: (SuggestionScope::Library, Vec::new()),
            played: Vec::new(),
            limit: 40,
        };
        let ranked = query.rank(&library, &Favorites::default());
        assert_eq!(ranked.rows.len(), 1);
        assert_eq!(ranked.hint, None);
    }

    #[test]
    fn the_hint_sentence_names_the_filter_and_the_count() {
        let hint = FilterHint {
            control: FilterControl::Genre,
            name: "genre filter",
            more: 44,
        };
        assert_eq!(hint.line(), "Without the genre filter, 44 more would fit");
    }

    #[test]
    fn only_active_filters_are_candidates() {
        let filters = SuggestionFilter {
            genre: Some("house".to_string()),
            ..SuggestionFilter::default()
        };
        let toggles = suggestion_toggles(&filters, SuggestionScope::Library);
        let active = |name: &str| {
            toggles
                .iter()
                .find(|toggle| toggle.name == name)
                .unwrap()
                .is_active
        };
        assert!(active("genre filter"));
        assert!(!active("energy range"));
        assert!(!active("pool"));
        assert!(any_active(&toggles));
        let plain = suggestion_toggles(&SuggestionFilter::default(), SuggestionScope::Library);
        assert!(!any_active(&plain));
    }

    #[test]
    fn the_best_filter_is_the_one_that_adds_the_most_tracks() {
        let toggles = suggestion_toggles(
            &SuggestionFilter {
                genre: Some("house".to_string()),
                bpm_min: Some(120.0),
                bpm_max: Some(126.0),
                ..SuggestionFilter::default()
            },
            SuggestionScope::Library,
        );
        let count = |toggle: FilterToggle| match toggle.name {
            "genre filter" => 5,
            "tempo range" => 3,
            _ => 0,
        };
        let hint = pick_best_hint(&toggles, count).unwrap();
        assert_eq!(hint.name, "genre filter");
        assert_eq!(hint.more, 5);
        let nothing_helps = pick_best_hint(&toggles, |_| 0);
        assert!(nothing_helps.is_none());
    }

    #[test]
    fn clearing_a_filter_touches_only_its_own_field() {
        let mut filter = SuggestionFilter {
            genre: Some("house".to_string()),
            bpm_min: Some(120.0),
            bpm_max: Some(126.0),
            ..SuggestionFilter::default()
        };
        let mut scope = SuggestionScope::Favorites;
        let mut track_filters = TrackFilters {
            bpm_min: Some(110.0),
            ..TrackFilters::default()
        };
        clear_filter(
            FilterControl::Genre,
            &mut filter,
            &mut scope,
            &mut track_filters,
        );
        assert_eq!(filter.genre, None);
        assert_eq!(filter.bpm_min, Some(120.0));
        assert_eq!(scope, SuggestionScope::Favorites);
        clear_filter(
            FilterControl::Pool,
            &mut filter,
            &mut scope,
            &mut track_filters,
        );
        assert_eq!(scope, SuggestionScope::Library);
        assert_eq!(filter.bpm_min, Some(120.0));
        clear_filter(
            FilterControl::FilterBar(FilterBarField::Tempo),
            &mut filter,
            &mut scope,
            &mut track_filters,
        );
        assert_eq!(track_filters.bpm_min, None);
    }

    #[test]
    fn the_turn_off_id_keys_on_the_prefix_and_the_filter_name() {
        assert_eq!(
            turn_off_id("next-hint", "genre filter"),
            "next-hint-genre-filter"
        );
        assert_eq!(
            turn_off_id("deck-hint", "quality filter"),
            "deck-hint-quality-filter"
        );
    }
}
