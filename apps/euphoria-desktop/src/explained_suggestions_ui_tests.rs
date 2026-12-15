// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fit number on the suggestion rows and the line under a short list
//! naming the filter that hides tracks, used through the real root view in
//! a headless window.
//!
//! On deck A is the FLAC fixture: 8A, 120 BPM, energy 6. The MP3 is 9A,
//! 125 BPM, energy 7, and the WAV is 8B, 118 BPM, energy 5.

use euphoria_core::{Key, Mode, TrackAnalysis};

use gpui::test::TestWindowExt;
use gpui::{AnyWindowHandle, AppContext as _, Entity, SharedString, TestAppContext, px, size};

use crate::app::EuphoriaApp;
use crate::deck_audio::DeckId;
use crate::decks::{DeckMode, SuggestionFilter, SuggestionScope};
use crate::demo::DemoTrack;
use crate::inspector_sections::SectionKind;
use crate::mixes::MixSuggestion;
use crate::next_rail::NextRow;
use crate::playback::testing::SilentOutput;
use crate::settings::Settings;
use crate::suggestion_hints::{FilterBarField, FilterControl, FilterHint, FilterToggle};
use crate::track_filters::TrackFilters;
use crate::ui_tests::{
    click, deck_tracks, index_of_track, is_shown, open_window_on, open_window_with,
};

/// One analyzed track in 8A at a fixed tempo and energy, for the hint
/// counts through the real ranking.
fn genre_track(name: &str, bpm: f32, energy: u8) -> DemoTrack {
    DemoTrack {
        path: std::path::PathBuf::from(format!("/Demo/{name}")),
        outcome: Ok(TrackAnalysis {
            duration_seconds: 240.0,
            key: Some(Key::new(8, Mode::Minor)),
            bpm: Some(bpm),
            energy: Some(energy),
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
    }
}

/// Twelve tracks in 8A near 124 BPM: six named "house-*" and six
/// "techno-*", the tags following the names. The "Mixes well with" list
/// holds at most eight rows, so the house list is short and the genre
/// filter is the only thing that explains it.
fn genre_count_tracks() -> Vec<DemoTrack> {
    let mut tracks: Vec<DemoTrack> = (0..6)
        .map(|number| genre_track(&format!("house-{number}.flac"), 124.0, 6))
        .collect();
    for number in 0..6 {
        tracks.push(genre_track(&format!("techno-{number}.flac"), 124.0, 6));
    }
    tracks
}

/// The made up library with the genres set, house-* tagged House and
/// techno-* tagged Techno, in a window tall enough to show the lines
/// under the lists.
fn open_genre_counts(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    open_genre_counts_sized(size(px(1440.0), px(2400.0)), cx)
}

/// As [`open_genre_counts`], in a window of `window_size`.
fn open_genre_counts_sized(
    window_size: gpui::Size<gpui::Pixels>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    let (window, view) = open_window_with(
        genre_count_tracks(),
        Box::new(SilentOutput),
        Settings::default(),
        None,
        window_size,
        cx,
    );
    cx.update(|cx| {
        view.update(cx, |app, _| {
            let library = app.session.library();
            let names = library
                .tracks()
                .iter()
                .map(|track| {
                    (
                        track.path.clone(),
                        euphoria_core::TrackName {
                            title: None,
                            artist: None,
                            album: None,
                            genre: Some(if track.path.to_string_lossy().contains("techno") {
                                "Techno".to_string()
                            } else {
                                "House".to_string()
                            }),
                            key: None,
                        },
                    )
                })
                .collect();
            app.session.set_track_names(names);
        })
    });
    (window, view)
}

fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

/// Scrolls the registered scroll container `scroll_id` until the element
/// `id` is inside it, so a line under a long list is clickable.
fn scroll_into_view(
    window: AnyWindowHandle,
    scroll_id: &'static str,
    id: impl Into<gpui::ElementId>,
    cx: &mut TestAppContext,
) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let target = window.find(id).bounds();
        let container = window.find(scroll_id).bounds();
        if target.bottom() > container.bottom() {
            window.scroll(
                scroll_id,
                gpui::ScrollDelta::Pixels(gpui::point(
                    px(0.0),
                    target.bottom() - container.bottom(),
                )),
                cx,
            );
        }
        if target.right() > container.right() {
            window.scroll(
                scroll_id,
                gpui::ScrollDelta::Pixels(gpui::point(target.right() - container.right(), px(0.0))),
                cx,
            );
        }
    })
    .unwrap();
    cx.run_until_parked();
}

fn select_track(view: &Entity<EuphoriaApp>, index: usize, cx: &mut TestAppContext) {
    cx.update(|cx| {
        view.update(cx, |app, cx| {
            app.select(index, cx);
            app.inspector_sections.choices.set(SectionKind::Mixes, true);
            cx.notify();
        })
    });
}

fn mixes_of(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Vec<MixSuggestion> {
    cx.update(|cx| view.read(cx).mixes.clone())
}

fn next_rows_of(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Vec<NextRow> {
    cx.update(|cx| view.read(cx).next_rows.clone())
}

fn mix_hint(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Option<FilterHint> {
    cx.update(|cx| view.read(cx).mix_hint.clone())
}

fn deck_suggestions(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Vec<usize> {
    cx.update(|cx| {
        view.read(cx)
            .decks
            .suggestions
            .iter()
            .map(|suggestion| suggestion.track_index)
            .collect()
    })
}

fn play_fixture_track(view: &Entity<EuphoriaApp>, name: &str, cx: &mut TestAppContext) {
    let index = index_of_track(view, name, cx);
    cx.update(|cx| {
        view.update(cx, |app, cx| {
            app.select(index, cx);
            app.play_selection(cx);
        })
    });
}

/// Turns the genre filter on and ranks the lists with it, the way the
/// controls do.
fn set_genre_filter(view: &Entity<EuphoriaApp>, genre: Option<&str>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        view.update(cx, |app, _| {
            app.decks.filter.genre = genre.map(str::to_string);
            app.refresh_mixes();
            app.refresh_suggestions();
        })
    });
}

#[gpui::test]
fn a_row_carries_its_fit_and_its_tooltip_names_the_key_move(cx: &mut TestAppContext) {
    let (window, view) = open_window_on(deck_tracks(), Box::new(SilentOutput), cx);
    let mp3 = index_of_track(&view, "sine-440hz-mono.mp3", cx);
    play_fixture_track(&view, "sine-440hz-mono.flac", cx);
    settle(window, cx);

    let rows = next_rows_of(&view, cx);
    let row = rows.iter().find(|row| row.track_index == mp3).unwrap();
    let fit = row.score.fit();
    assert!(fit < 100, "the tempo gap costs: {fit}");
    assert!(is_shown(window, ("next-fit", mp3), cx));

    let tooltip = row.fit_tooltip();
    assert!(tooltip.starts_with(&format!("Fit {fit}\n")), "{tooltip}");
    assert!(
        tooltip.contains("Key: One step on the wheel (2.0)"),
        "{tooltip}"
    );
    assert!(tooltip.contains("faster"), "{tooltip}");
    assert!(tooltip.ends_with("Lower cost ranks first."), "{tooltip}");
}

#[gpui::test]
fn the_mix_rows_show_their_fit_too(cx: &mut TestAppContext) {
    let (window, view) = open_window_on(deck_tracks(), Box::new(SilentOutput), cx);
    let flac = index_of_track(&view, "sine-440hz-mono.flac", cx);
    let mp3 = index_of_track(&view, "sine-440hz-mono.mp3", cx);
    select_track(&view, flac, cx);
    settle(window, cx);

    let mixes = mixes_of(&view, cx);
    assert!(mixes.iter().any(|mix| mix.track_index == mp3));
    assert!(is_shown(window, ("mix-fit", mp3), cx));
    let mix = mixes.iter().find(|mix| mix.track_index == mp3).unwrap();
    let tooltip = crate::next_rail::fit_tooltip(
        &mix.score,
        mix.relation,
        mix.tempo_difference_percent,
        None,
        mix.is_favorite,
    );
    assert!(tooltip.starts_with("Fit "), "{tooltip}");
    assert!(
        tooltip.contains("Key: One step on the wheel (2.0)"),
        "{tooltip}"
    );
}

#[gpui::test]
fn a_genre_filter_that_hides_tracks_produces_the_hint(cx: &mut TestAppContext) {
    let (window, view) = open_genre_counts(cx);
    let flac = index_of_track(&view, "house-0.flac", cx);
    select_track(&view, flac, cx);
    settle(window, cx);

    assert!(mix_hint(&view, cx).is_none(), "no filter is on");

    click(window, "toggle-decks", cx);
    set_genre_filter(&view, Some("house"), cx);
    settle(window, cx);

    let hint = mix_hint(&view, cx).expect("the genre filter hides tracks");
    assert_eq!(hint.control, FilterControl::Genre);
    assert_eq!(hint.name, "genre filter");
    assert_eq!(hint.more, 6);
    assert_eq!(hint.line(), "Without the genre filter, 6 more would fit");
    assert!(is_shown(window, "mixes-hint-line", cx));
    assert!(is_shown(window, "mixes-hint-genre-filter", cx));
}

#[gpui::test]
fn turn_it_off_clears_the_genre_filter_and_the_list_grows(cx: &mut TestAppContext) {
    let (window, view) = open_genre_counts(cx);
    let flac = index_of_track(&view, "house-0.flac", cx);
    let techno = index_of_track(&view, "techno-0.flac", cx);
    select_track(&view, flac, cx);
    click(window, "toggle-decks", cx);
    set_genre_filter(&view, Some("house"), cx);
    settle(window, cx);

    let before = mixes_of(&view, cx);
    assert!(mix_hint(&view, cx).is_some());
    scroll_into_view(window, "inspector", "mixes-hint-genre-filter", cx);
    click(window, "mixes-hint-genre-filter", cx);
    settle(window, cx);

    cx.update(|cx| assert_eq!(view.read(cx).decks.filter.genre, None));
    let after = mixes_of(&view, cx);
    assert!(
        after.len() > before.len(),
        "the Techno tracks come back: {:?} against {:?}",
        before.iter().map(|mix| mix.track_index).collect::<Vec<_>>(),
        after.iter().map(|mix| mix.track_index).collect::<Vec<_>>()
    );
    assert!(
        after.iter().any(|mix| mix.track_index == techno),
        "a Techno track is listed"
    );
    assert!(mix_hint(&view, cx).is_none(), "no filter is on any more");
    assert!(!is_shown(window, "mixes-hint-line", cx));
}

#[gpui::test]
fn a_list_of_ten_or_more_rows_gets_no_hint(cx: &mut TestAppContext) {
    let (window, view) = open_genre_counts(cx);
    let flac = index_of_track(&view, "house-0.flac", cx);
    click(window, "toggle-decks", cx);
    cx.update(|cx| view.update(cx, |app, cx| app.load_on_deck(DeckId::A, flac, cx)));
    let suggestions = deck_suggestions(&view, cx);
    assert!(
        suggestions.len() >= 10,
        "the decks' list is long enough: {suggestions:?}"
    );
    cx.update(|cx| assert!(view.read(cx).decks.suggestion_hint.is_none()));
    assert!(!is_shown(window, "deck-hint-line", cx));
}

#[gpui::test]
fn the_decks_hint_turns_its_filter_off_from_under_the_deck_list(cx: &mut TestAppContext) {
    let (window, view) = open_genre_counts(cx);
    let flac = index_of_track(&view, "house-0.flac", cx);
    let techno = index_of_track(&view, "techno-0.flac", cx);
    click(window, "toggle-decks", cx);
    cx.update(|cx| view.update(cx, |app, cx| app.load_on_deck(DeckId::A, flac, cx)));
    cx.update(|cx| {
        view.update(cx, |app, _| {
            assert_eq!(app.decks.mode, DeckMode::NextTrack);
        })
    });
    set_genre_filter(&view, Some("house"), cx);
    settle(window, cx);

    let hint = cx
        .update(|cx| view.read(cx).decks.suggestion_hint.clone())
        .expect("the genre filter hides tracks");
    assert_eq!(hint.control, FilterControl::Genre);

    let before = deck_suggestions(&view, cx);
    scroll_into_view(window, "decks-scroll", "deck-hint-genre-filter", cx);
    click(window, "deck-hint-genre-filter", cx);
    settle(window, cx);

    cx.update(|cx| assert_eq!(view.read(cx).decks.filter.genre, None));
    let after = deck_suggestions(&view, cx);
    assert!(after.len() > before.len(), "{before:?} against {after:?}");
    assert!(after.contains(&techno));
    cx.update(|cx| assert!(view.read(cx).decks.suggestion_hint.is_none()));
}

#[gpui::test]
fn the_next_after_list_names_the_filter_bar_that_hides_tracks(cx: &mut TestAppContext) {
    let (window, view) = open_window_with(
        deck_tracks(),
        Box::new(SilentOutput),
        Settings {
            track_filters: TrackFilters {
                bpm_min: Some(119.0),
                bpm_max: Some(130.0),
                ..TrackFilters::default()
            },
            ..Settings::default()
        },
        None,
        size(px(1440.0), px(2400.0)),
        cx,
    );
    play_fixture_track(&view, "sine-440hz-mono.flac", cx);
    settle(window, cx);

    let rows = next_rows_of(&view, cx);
    assert_eq!(rows.len(), 1, "118 BPM is filtered out");
    let hint = cx
        .update(|cx| view.read(cx).next_hint.clone())
        .expect("the filter bar hides the 118 BPM track");
    assert_eq!(
        hint.control,
        FilterControl::FilterBar(FilterBarField::Tempo)
    );
    assert_eq!(hint.name, "tempo filter");
    assert_eq!(hint.more, 1);
    assert!(is_shown(window, "next-hint-line", cx));
    assert!(is_shown(window, "next-hint-tempo-filter", cx));

    scroll_into_view(window, "inspector", "next-hint-tempo-filter", cx);
    click(window, "next-hint-tempo-filter", cx);
    settle(window, cx);
    cx.update(|cx| {
        let app = view.read(cx);
        assert_eq!(app.track_filters.bpm_min, None);
        assert_eq!(app.track_filters.bpm_max, None);
        assert_eq!(app.next_rows.len(), 2);
        assert!(app.next_hint.is_none());
    });
}

#[gpui::test]
fn the_toggles_and_the_toggle_state_follow_the_saved_filters(_cx: &mut TestAppContext) {
    let filter = SuggestionFilter {
        genre: Some("house".to_string()),
        ..SuggestionFilter::default()
    };
    let toggles = crate::suggestion_hints::suggestion_toggles(&filter, SuggestionScope::Library);
    let active: Vec<&str> = toggles
        .iter()
        .filter(|toggle| toggle.is_active)
        .map(|toggle| toggle.name)
        .collect();
    assert_eq!(active, ["genre filter"]);

    let off = FilterToggle {
        control: FilterControl::Genre,
        name: "genre filter",
        is_active: false,
    };
    assert!(!crate::suggestion_hints::any_active(&[off]));

    let id: SharedString = crate::suggestion_hints::turn_off_id("mixes-hint", "genre filter");
    assert_eq!(id, "mixes-hint-genre-filter");
}
