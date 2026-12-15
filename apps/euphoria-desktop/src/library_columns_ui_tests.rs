// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The optional columns of the track table in a headless window: the column
//! picker showing and hiding a column and the choice being remembered, the
//! old Stage switch opening with Stage shown, the new columns sorting, and
//! the Recently added view and the search by label.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::*;
use gpui::test::TestWindowExt;
use gpui::{AnyWindowHandle, Entity, TestAppContext};

use crate::app::EuphoriaApp;
use crate::columns::{ColumnChoices, ColumnId};
use crate::demo;
use crate::library::{LibraryFilter, SortColumn, SortOrder};
use crate::playback::testing::SilentOutput;
use crate::settings::Settings;
use crate::ui_tests::{click, is_shown, open_window_on, open_window_with, type_into};
use crate::views::track_table::header_id;

/// The made up library of 40 tracks, with no sound.
fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    open_window_on(demo::tracks(40), Box::new(SilentOutput), cx)
}

/// The made up library in a window wide enough to show every column,
/// saving to a settings file at `settings_path`.
fn open_wide(
    settings: Settings,
    settings_path: Option<PathBuf>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    open_window_with(
        demo::tracks(40),
        Box::new(SilentOutput),
        settings,
        settings_path,
        gpui::size(gpui::px(2400.0), gpui::px(900.0)),
        cx,
    )
}

fn tag_track(
    view: &Entity<EuphoriaApp>,
    position: usize,
    name: euphoria_core::TrackName,
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        view.update(cx, |app, _| {
            let path = app.session.library().tracks()[position].path.clone();
            app.session.set_track_names(vec![(path, name)]);
        })
    });
}

#[gpui::test]
fn the_picker_shows_and_hides_a_column_and_the_choice_is_remembered(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("euphoria-ui-columns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let settings_path = folder.join("settings.json");
    let (window, view) = open_wide(Settings::default(), Some(settings_path.clone()), cx);
    cx.update(|cx| {
        let app = view.read(cx);
        assert!(
            !app.table_layout.shows(ColumnId::Genre),
            "hidden by default"
        );
        assert!(
            app.table_layout.shows(ColumnId::MusicalKey),
            "shown by default"
        );
    });

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(header_id(ColumnId::Key), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        is_shown(window, "column-picker", cx),
        "a header click opens it"
    );
    click(window, ("column-choice", ColumnId::Genre.position()), cx);
    cx.update(|cx| {
        assert!(
            view.read(cx).table_layout.shows(ColumnId::Genre),
            "the picker shows the column"
        );
    });
    click(window, ("column-choice", ColumnId::Genre.position()), cx);
    cx.update(|cx| {
        assert!(!view.read(cx).table_layout.shows(ColumnId::Genre));
        view.update(cx, |app, cx| app.save_settings(cx));
    });
    click(window, ("column-choice", ColumnId::Genre.position()), cx);
    for _ in 0..10 {
        cx.run_until_parked();
    }
    let saved = Settings::load(&settings_path).unwrap();
    assert!(
        saved.column_choices.shows(ColumnId::Genre),
        "the choice is written to the settings file"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

#[gpui::test]
fn a_file_from_before_the_column_choices_opens_with_stage_shown(cx: &mut TestAppContext) {
    let (window, view) = open_wide(
        Settings {
            column_choices: {
                let mut choices = ColumnChoices::default();
                choices.toggle(ColumnId::Stage);
                choices
            },
            ..Settings::default()
        },
        None,
        cx,
    );
    cx.update(|cx| {
        assert!(view.read(cx).table_layout.shows(ColumnId::Stage));
    });
    assert!(is_shown(window, header_id(ColumnId::Stage), cx));
}

#[gpui::test]
fn clicking_the_genre_header_sorts_and_puts_empty_genres_last(cx: &mut TestAppContext) {
    let (window, view) = open_wide(
        Settings {
            column_choices: {
                let mut choices = ColumnChoices::default();
                choices.toggle(ColumnId::Genre);
                choices
            },
            ..Settings::default()
        },
        None,
        cx,
    );
    tag_track(
        &view,
        0,
        euphoria_core::TrackName {
            genre: Some("techno".to_string()),
            ..euphoria_core::TrackName::default()
        },
        cx,
    );
    tag_track(
        &view,
        1,
        euphoria_core::TrackName {
            genre: Some("afro house".to_string()),
            ..euphoria_core::TrackName::default()
        },
        cx,
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(header_id(ColumnId::Genre), cx);
    })
    .unwrap();
    cx.update(|cx| {
        let app = view.read(cx);
        assert_eq!(
            app.sort_order,
            Some(SortOrder {
                column: SortColumn::Genre,
                descending: false
            })
        );
    });
    let genres = cx.update(|cx| {
        let app = view.read(cx);
        app.visible
            .iter()
            .map(|index| {
                app.session
                    .library()
                    .track(*index)
                    .unwrap()
                    .genre()
                    .map(str::to_string)
            })
            .collect::<Vec<Option<String>>>()
    });
    let with_genres: Vec<String> = genres.iter().flatten().cloned().collect();
    assert!(
        with_genres
            .windows(2)
            .all(|pair| pair[0].to_lowercase() <= pair[1].to_lowercase()),
        "{with_genres:?}"
    );
    assert!(genres.last().unwrap().is_none(), "an empty genre is last");
}

#[gpui::test]
fn sorting_by_year_is_numeric(cx: &mut TestAppContext) {
    let (_, view) = open(cx);
    cx.update(|cx| {
        view.update(cx, |app, _| {
            let paths: Vec<PathBuf> = app
                .session
                .library()
                .tracks()
                .iter()
                .take(3)
                .map(|track| track.path.clone())
                .collect();
            let names = [(paths[0].clone(), 2005_u16), (paths[1].clone(), 999)]
                .into_iter()
                .map(|(path, year)| {
                    (
                        path,
                        euphoria_core::TrackName {
                            year: Some(year),
                            ..euphoria_core::TrackName::default()
                        },
                    )
                })
                .collect();
            app.session.set_track_names(names);
        })
    });
    cx.update(|cx| view.update(cx, |app, cx| app.sort_by(SortColumn::Year, cx)));
    let years = cx.update(|cx| {
        let app = view.read(cx);
        app.visible
            .iter()
            .filter_map(|index| app.session.library().track(*index).unwrap().year)
            .collect::<Vec<u16>>()
    });
    let mut sorted = years.clone();
    sorted.sort_unstable();
    assert_eq!(years, sorted, "{years:?}");
    assert_eq!(years[0], 999, "999 sorts before 2005, not after it");
}

#[gpui::test]
fn recently_added_lists_only_the_last_30_days_newest_first(cx: &mut TestAppContext) {
    let (window, view) = open(cx);
    cx.update(|cx| {
        view.update(cx, |app, _| {
            let now = std::time::SystemTime::now();
            let added: HashMap<_, _> = app
                .session
                .library()
                .tracks()
                .iter()
                .enumerate()
                .map(|(index, track)| {
                    let days_ago = if index == 39 { 45 } else { index as u64 % 20 };
                    (
                        track.path.clone(),
                        now - Duration::from_secs(days_ago * 24 * 60 * 60 + index as u64),
                    )
                })
                .collect();
            app.session.library_mut().set_added_times(&added);
        })
    });
    click(window, "recently-added", cx);
    cx.update(|cx| {
        let app = view.read(cx);
        assert_eq!(app.filter, LibraryFilter::RecentlyAdded);
        assert_eq!(
            app.sort_order,
            Some(SortOrder {
                column: SortColumn::Added,
                descending: true
            })
        );
        assert_eq!(app.visible.len(), 39, "the 45 day old track is out");
        let dates: Vec<std::time::SystemTime> = app
            .visible
            .iter()
            .filter_map(|index| app.session.library().track(*index).unwrap().added)
            .collect();
        assert!(
            dates.windows(2).all(|pair| pair[0] >= pair[1]),
            "the newest track is first"
        );
    });
}

#[gpui::test]
fn search_finds_a_track_by_its_label(cx: &mut TestAppContext) {
    let (window, view) = open(cx);
    tag_track(
        &view,
        0,
        euphoria_core::TrackName {
            label: Some("Night Waves".to_string()),
            ..euphoria_core::TrackName::default()
        },
        cx,
    );
    type_into(window, "search", "night waves", cx);
    cx.update(|cx| {
        let app = view.read(cx);
        assert_eq!(app.visible.len(), 1, "the labelled track is the only one");
    });
}
