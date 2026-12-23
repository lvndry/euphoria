// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The mashups kept as favorites: saving the pair on the decks keeps its
//! shifts and stem levels, opening a saved one from the Mashups section of
//! the favorites puts the pair back on the decks the way it was, and the
//! Shuffle button reorders the ideas while keeping the same ones.

use euphoria_core::stems::StemFiles;
use gpui::test::TestWindowExt;
use gpui::{AppContext as _, Entity, TestAppContext};

use crate::app::EuphoriaApp;
use crate::deck_audio::DeckId;
use crate::favorites::Mashup;
use crate::playback::testing::SilentOutput;
use crate::tag_writing::testing::ScratchFolder;
use crate::ui_tests::{click, deck_tracks, index_of_track, open_window_on, open_window_with};
use crate::views::decks::deck_part;

/// The id of a deck's part button: Full 0, Vocals 1, Instrumental 2.
fn part_button(deck: DeckId, position: usize) -> (&'static str, usize) {
    let deck_number = match deck {
        DeckId::A => 0,
        DeckId::B => 1,
    };
    ("deck-stem-preset", deck_number * 10 + position)
}

const VOCALS: usize = 1;

/// Puts the track at `index` on `deck`, with its stems found in `folder`
/// as if it had been separated.
fn load_separated(
    folder: &ScratchFolder,
    view: &Entity<EuphoriaApp>,
    deck: DeckId,
    index: usize,
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        view.update(cx, |app, cx| {
            let path = app.session.library().track(index).unwrap().path.clone();
            let files = stem_files_in(folder);
            app.stems.mark_ready(&path, files);
            app.load_on_deck(deck, index, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
}

fn saved_mashups(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Vec<Mashup> {
    cx.update(|cx| view.read(cx).session.favorites().mashups().to_vec())
}

fn idea_order(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Vec<usize> {
    cx.update(|cx| {
        view.read(cx)
            .decks
            .ideas
            .iter()
            .map(|idea| idea.track_index)
            .collect()
    })
}

#[gpui::test]
fn saving_keeps_the_shifts_and_stem_levels_and_opening_the_saved_mashup_restores_them(
    cx: &mut TestAppContext,
) {
    let folder = ScratchFolder::new("saved-mashup-restore");
    let tall_enough = gpui::size(gpui::px(1440.0), gpui::px(2400.0));
    let (window, view) = open_window_with(
        deck_tracks(),
        Box::new(SilentOutput),
        Default::default(),
        None,
        tall_enough,
        cx,
    );
    click(window, "toggle-decks", cx);
    let flac = index_of_track(&view, "sine-440hz-mono.flac", cx);
    let mp3 = index_of_track(&view, "sine-440hz-mono.mp3", cx);
    let wav = index_of_track(&view, "sine-440hz-stereo.wav", cx);
    load_separated(&folder, &view, DeckId::A, flac, cx);
    load_separated(&folder, &view, DeckId::B, wav, cx);
    click(window, ("deck-mode", 1_usize), cx);
    click(window, part_button(DeckId::A, VOCALS), cx);
    click(window, deck_part("deck-shift-up", DeckId::A), cx);
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| view.read(cx).decks.view(DeckId::A).shift_semitones),
        1
    );

    click(window, "mashup-save", cx);
    let saved = saved_mashups(&view, cx);
    assert_eq!(
        saved.len(),
        1,
        "the mashup was saved, notice: {:?}",
        cx.update(|cx| view.read(cx).notice.clone())
    );
    assert_eq!(saved[0].a_deck.shift_semitones, 1, "the shift was kept");
    assert_eq!(saved[0].b_deck.shift_semitones, 0);
    assert_eq!(
        saved[0].a_deck.stem_levels,
        Some(euphoria_core::harmony::VOCALS_ONLY),
        "deck A's part and levels are kept"
    );
    assert_eq!(
        saved[0].b_deck.stem_levels,
        Some(euphoria_core::harmony::INSTRUMENTAL_ONLY),
        "deck B follows with its instrumental, and that too is kept"
    );

    // Take the pair apart: other tracks on the decks, no shift, no stems.
    cx.update(|cx| {
        view.update(cx, |app, cx| {
            app.load_on_deck(DeckId::A, mp3, cx);
            app.load_on_deck(DeckId::B, flac, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| view.read(cx).decks.view(DeckId::A).shift_semitones),
        0,
        "the pair is no longer as it was saved"
    );

    click(window, "favorites", cx);
    let shown = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(("saved-mashup", 0_usize)).is_some()
        })
        .unwrap();
    assert!(shown, "the saved mashup row shows in the favorites");
    click(window, ("saved-mashup", 0_usize), cx);
    cx.run_until_parked();
    cx.update(|cx| {
        let decks = &view.read(cx).decks;
        assert_eq!(decks.mode, crate::decks::DeckMode::Mashup);
        let a = decks.view(DeckId::A);
        assert_eq!(a.track_index, Some(flac), "the saved pair is back");
        assert_eq!(a.shift_semitones, 1, "the shift was restored");
        assert!(a.use_stems, "deck A plays its stems again");
        let b = decks.view(DeckId::B);
        assert_eq!(b.track_index, Some(wav));
        assert_eq!(b.shift_semitones, 0);
    });
}

#[gpui::test]
fn shuffling_keeps_the_same_ideas_in_another_order(cx: &mut TestAppContext) {
    let (window, view) = open_window_on(deck_tracks(), Box::new(SilentOutput), cx);
    click(window, "toggle-decks", cx);
    let flac = index_of_track(&view, "sine-440hz-mono.flac", cx);
    cx.update(|cx| view.update(cx, |app, cx| app.load_on_deck(DeckId::A, flac, cx)));
    cx.run_until_parked();
    click(window, ("deck-mode", 1_usize), cx);
    let ranked = idea_order(&view, cx);
    assert_eq!(ranked.len(), 2, "the mp3 and the wav layer over the flac");
    assert_eq!(cx.update(|cx| view.read(cx).decks.idea_seed), 0);

    click(window, "mashup-shuffle", cx);
    assert_ne!(
        cx.update(|cx| view.read(cx).decks.idea_seed),
        0,
        "the ideas have a new seed"
    );
    let shuffled = idea_order(&view, cx);
    assert_ne!(shuffled, ranked, "the order changed");
    let mut sorted_shuffled = shuffled.clone();
    sorted_shuffled.sort();
    let mut sorted_ranked = ranked.clone();
    sorted_ranked.sort();
    assert_eq!(sorted_shuffled, sorted_ranked, "the same ideas");

    cx.update(|cx| {
        view.update(cx, |app, cx| {
            app.load_mashup_idea(0, cx);
            app.refresh_mashup_ideas();
            assert_eq!(app.decks.idea_index, Some(0));
            assert_eq!(app.decks.view(DeckId::B).track_index, Some(shuffled[0]));
        })
    });
}

/// Four copies of a stereo test file in `folder`, standing for separated
/// stems.
fn stem_files_in(folder: &ScratchFolder) -> StemFiles {
    let stereo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/euphoria-core/tests/fixtures/sine-440hz-stereo.wav");
    let files = StemFiles::in_directory(folder.0.join("stems"));
    std::fs::create_dir_all(files.directory()).unwrap();
    for stem in euphoria_core::stems::Stem::ALL {
        std::fs::copy(&stereo, files.path(stem)).unwrap();
    }
    files
}
