// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The line up list under the decks in mashup mode, used through the real
//! root view in a headless window: the list appears once both decks hold
//! separated tracks, a click moves both decks to a lineup's start bars,
//! the clash timeline shows a cell for every bar of the overlap, and
//! missing stems show the line that separates them.

use euphoria_core::stems::StemFiles;
use gpui::{AnyWindowHandle, Entity, TestAppContext};

use crate::app::EuphoriaApp;
use crate::deck_audio::DeckId;
use crate::playback::testing::SilentOutput;
use crate::settings::Settings;
use crate::tag_writing::testing::ScratchFolder;
use crate::ui_tests::{click, deck_tracks, index_of_track, is_shown, open_window_with};

/// Four stems of 60 seconds of a 120 BPM track, measured the way the
/// lineup measures them: every stem sounds throughout, so both tracks
/// sing in every bar and the list has lineups to show.
fn stem_files_in(folder: &ScratchFolder) -> StemFiles {
    let files = StemFiles::in_directory(folder.0.join(format!("stems-{}", stem_stamp())));
    std::fs::create_dir_all(files.directory()).unwrap();
    let rate = euphoria_core::stems::STEMS_SAMPLE_RATE as usize;
    let frames = 60 * rate;
    for stem in euphoria_core::stems::Stem::ALL {
        let hertz = match stem {
            euphoria_core::stems::Stem::Drums => 120.0,
            euphoria_core::stems::Stem::Bass => 60.0,
            euphoria_core::stems::Stem::Other => 500.0,
            euphoria_core::stems::Stem::Vocals => 2_000.0,
        };
        let samples: Vec<i16> = (0..frames)
            .map(|frame| {
                let seconds = frame as f64 / rate as f64;
                let phase = std::f64::consts::TAU * hertz * seconds;
                ((0.3 * phase.sin()) * i16::MAX as f64) as i16
            })
            .collect();
        let mut writer = hound::WavWriter::create(
            files.path(stem),
            hound::WavSpec {
                channels: 1,
                sample_rate: euphoria_core::stems::STEMS_SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
    }
    files
}

/// A name no other test writes to, so each test measures its own stems.
fn stem_stamp() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Opens the fixture library in a tall window, so the decks have the
/// room their lists take in a real one.
fn open_tall(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    open_window_with(
        deck_tracks(),
        Box::new(SilentOutput),
        Settings::default(),
        None,
        gpui::size(gpui::px(1440.0), gpui::px(1600.0)),
        cx,
    )
}

/// Opens the decks in mashup mode with both tracks loaded.
fn mashup_mode(
    window: AnyWindowHandle,
    view: &Entity<EuphoriaApp>,
    folder: &ScratchFolder,
    separated: bool,
    cx: &mut TestAppContext,
) {
    click(window, "toggle-decks", cx);
    let flac = index_of_track(view, "sine-440hz-mono.flac", cx);
    let wav = index_of_track(view, "sine-440hz-stereo.wav", cx);
    for (deck, index) in [(DeckId::A, flac), (DeckId::B, wav)] {
        cx.update(|cx| {
            view.update(cx, |app, cx| {
                app.load_on_deck(deck, index, cx);
                cx.notify();
            })
        });
        if separated {
            let files = stem_files_in(folder);
            cx.update(|cx| {
                view.update(cx, |app, cx| {
                    app.decks.view_mut(deck).stem_files = Some(files);
                    app.refresh_mashup_lineups(cx);
                })
            });
        }
    }
    cx.run_until_parked();
    click(window, ("deck-mode", 1_usize), cx);
    cx.run_until_parked();
}

fn selected_lineup(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Option<usize> {
    cx.update(|cx| view.read(cx).decks.selected_lineup)
}

#[gpui::test]
fn the_lineup_list_appears_with_two_loaded_tracks_that_have_activity(cx: &mut TestAppContext) {
    let folder = ScratchFolder::new("mashup-lineup-list");
    let (window, view) = open_tall(cx);
    mashup_mode(window, &view, &folder, true, cx);

    assert!(
        is_shown(window, ("mashup-lineup", 0_usize), cx),
        "the list shows the best lineups"
    );
    assert!(
        !is_shown(window, "mashup-separate-stems", cx),
        "no separate line when both tracks have stems"
    );
    let lineups = cx.update(|cx| view.read(cx).decks.lineups.len());
    assert!(lineups > 0 && lineups <= 5);
}

#[gpui::test]
fn clicking_a_lineup_moves_both_decks_to_its_start_bars(cx: &mut TestAppContext) {
    let folder = ScratchFolder::new("mashup-lineup-click");
    let (window, view) = open_tall(cx);
    mashup_mode(window, &view, &folder, true, cx);

    let starts = cx.update(|cx| {
        let lineups = &view.read(cx).decks.lineups;
        let lineup = lineups[1];
        (lineup.vocal_start_bar, lineup.instrumental_start_bar)
    });
    click(window, ("mashup-lineup", 1_usize), cx);

    assert_eq!(selected_lineup(&view, cx), Some(1));
    let seeks = cx.update(|cx| {
        view.read(cx)
            .decks
            .sent
            .borrow()
            .iter()
            .filter_map(|command| match command {
                crate::decks::SentCommand::Seek { deck, seconds } => Some((*deck, *seconds)),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    for deck in DeckId::BOTH {
        let bar = if deck == DeckId::B {
            starts.0
        } else {
            starts.1
        };
        assert!(
            seeks
                .iter()
                .any(|(seeked, seconds)| *seeked == deck && *seconds >= bar as f64),
            "deck {} moved to its start bar {bar}, seeks: {seeks:?}",
            deck.letter()
        );
    }
}

#[gpui::test]
fn the_timeline_shows_a_cell_for_every_bar_of_the_overlap(cx: &mut TestAppContext) {
    let folder = ScratchFolder::new("mashup-lineup-timeline");
    let (window, view) = open_tall(cx);
    mashup_mode(window, &view, &folder, true, cx);

    click(window, ("mashup-lineup", 0_usize), cx);
    let cells = (0..64)
        .filter(|offset| is_shown(window, ("mashup-clash-cell", *offset as usize), cx))
        .count();
    let timeline = cx.update(|cx| {
        view.read(cx)
            .mashup_clash_timeline()
            .map(|states| states.len())
    });
    assert_eq!(timeline, Some(cells), "one cell per bar of the overlap");
    assert!(cells > 0, "the overlap has bars to show");
    assert!(is_shown(window, "mashup-clash-row", cx));
}

#[gpui::test]
fn missing_stems_show_the_line_that_separates_them(cx: &mut TestAppContext) {
    let folder = ScratchFolder::new("mashup-lineup-missing");
    let (window, view) = open_tall(cx);
    mashup_mode(window, &view, &folder, false, cx);

    assert!(is_shown(window, "mashup-separate-stems", cx));
    assert!(!is_shown(window, ("mashup-lineup", 0_usize), cx));
    let lineups = cx.update(|cx| view.read(cx).decks.lineups.len());
    assert_eq!(lineups, 0, "no lineups without stems");
}
