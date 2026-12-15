// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the grid controls in the focus view, in the real root view in
//! a headless window: the Grid control group, its keys, and the toast
//! with Undo that every change ends with.

use gpui::test::TestWindowExt;
use gpui::{AnyWindowHandle, AppContext, Entity, TestAppContext, px};

use euphoria_core::GridCorrection;

use crate::app::EuphoriaApp;
use crate::ui_tests::{click, is_shown, open_cued_library, selected_cues};

fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

fn press(window: AnyWindowHandle, key: &str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press(key, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The cued library in the focus view with its track selected.
fn focus_on_cued_track(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EuphoriaApp>) {
    let (window, view) = open_cued_library(cx);
    click(window, "focus-open", cx);
    settle(window, cx);
    assert!(
        !is_shown(window, "focus-grid-controls", cx),
        "the grid controls stay folded until asked for"
    );
    click(window, "grid-edit", cx);
    settle(window, cx);
    assert!(is_shown(window, "focus-grid-controls", cx));
    (window, view)
}

/// The playhead in seconds after a seek, so the tests check against
/// where the click really landed.
fn playhead(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> f64 {
    cx.update(|cx| f64::from(view.read(cx).player.position_seconds()))
}

/// The selected track's grid correction.
fn grid_correction(view: &Entity<EuphoriaApp>, cx: &mut TestAppContext) -> Option<GridCorrection> {
    cx.update(|cx| view.read(cx).selected_track().unwrap().correction.grid)
}

/// Clicks the detail waveform at `fraction` of its width, which seeks
/// the playhead there.
fn seek_to(window: AnyWindowHandle, fraction: f32, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let detail = window.find("focus-detail").bounds();
        window.click_at(
            "focus-detail",
            gpui::point(detail.size.width * fraction, px(10.0)),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn downbeat_here_moves_the_first_downbeat_to_the_playhead(cx: &mut TestAppContext) {
    let (window, view) = focus_on_cued_track(cx);
    seek_to(window, 0.3, cx);
    let at = playhead(&view, cx);
    click(window, "grid-downbeat-here", cx);
    let grid = grid_correction(&view, cx).expect("the grid correction is saved");
    assert!(
        (grid.first_downbeat_seconds - (at - at.div_euclid(2.0) * 2.0)).abs() < 1e-9,
        "the playhead at {at} s puts a downbeat within its first bar, got {}",
        grid.first_downbeat_seconds
    );
    assert_eq!(grid.bpm, 120.0, "the tempo is kept");
    assert!(is_shown(window, "focus-chip-grid", cx));
}

#[gpui::test]
fn beat_forward_moves_the_bar_start_by_one_beat_and_moves_the_automatic_cues(
    cx: &mut TestAppContext,
) {
    let (window, view) = focus_on_cued_track(cx);
    click(window, "grid-beat-forward", cx);
    let grid = grid_correction(&view, cx).expect("the grid correction is saved");
    assert!(
        (grid.first_downbeat_seconds - 0.5).abs() < 1e-9,
        "one beat at 120 BPM is 0.5 s, got {}",
        grid.first_downbeat_seconds
    );
    let (cues, _) = selected_cues(&view, cx);
    assert_eq!(
        cues.iter().map(|cue| cue.0).collect::<Vec<_>>(),
        vec![0.5, 16.5],
        "each automatic cue keeps its bar number"
    );
    let shown = cx.update(|cx| view.read(cx).selected_track().unwrap().beat_grid());
    assert_eq!(
        shown.map(|grid| grid.first_downbeat_seconds),
        Some(0.5),
        "the waveform, the metronome and the loops use the corrected grid"
    );
}

#[gpui::test]
fn doubling_counts_the_grid_at_twice_the_tempo_and_keeps_the_downbeat(cx: &mut TestAppContext) {
    let (window, view) = focus_on_cued_track(cx);
    click(window, "grid-double", cx);
    let grid = grid_correction(&view, cx).expect("the grid correction is saved");
    assert_eq!(grid.bpm, 240.0);
    assert_eq!(grid.first_downbeat_seconds, 0.0);
    assert_eq!(
        cx.update(|cx| view.read(cx).selected_track().unwrap().bpm()),
        Some(240.0),
        "the grid's tempo is the track's tempo"
    );
}

#[gpui::test]
fn undo_restores_the_previous_grid_and_reset_grid_returns_to_the_analysed_one(
    cx: &mut TestAppContext,
) {
    let (window, view) = focus_on_cued_track(cx);
    click(window, "grid-beat-forward", cx);
    assert!(grid_correction(&view, cx).is_some());
    settle(window, cx);
    click(window, "toast-action", cx);
    assert_eq!(grid_correction(&view, cx), None, "Undo puts the grid back");

    press(window, "]", cx);
    let forward = grid_correction(&view, cx).expect("] moves the bars");
    assert!(forward.first_downbeat_seconds > 0.0);
    press(window, "[", cx);
    let grid = grid_correction(&view, cx).expect("the grid is still saved");
    assert!(
        (grid.first_downbeat_seconds - forward.first_downbeat_seconds + 0.5).abs() < 1e-9,
        "beat back undoes beat forward"
    );

    click(window, "grid-double", cx);
    assert!(is_shown(window, "grid-reset", cx));
    click(window, "grid-reset", cx);
    assert_eq!(
        grid_correction(&view, cx),
        None,
        "the analysed grid returns"
    );
    assert!(!is_shown(window, "grid-reset", cx));
}

#[gpui::test]
fn the_grid_keys_work_in_the_focus_view(cx: &mut TestAppContext) {
    let (window, view) = focus_on_cued_track(cx);
    seek_to(window, 0.3, cx);
    let at = playhead(&view, cx);
    press(window, "d", cx);
    let grid = grid_correction(&view, cx).expect("D puts a downbeat at the playhead");
    assert!(
        (grid.first_downbeat_seconds - (at - at.div_euclid(2.0) * 2.0)).abs() < 1e-9,
        "D puts a downbeat within the first bar at the playhead {at} s"
    );

    let before = grid_correction(&view, cx).expect("D set the grid");
    press(window, "]", cx);
    let after = grid_correction(&view, cx).expect("] moves the bars forward");
    let expected = (before.first_downbeat_seconds + 0.5).rem_euclid(2.0);
    assert!(
        (after.first_downbeat_seconds - expected).abs() < 1e-9,
        "one beat forward lands one beat further along the bar, expected {expected}, got {}",
        after.first_downbeat_seconds
    );

    press(window, ".", cx);
    let nudged = grid_correction(&view, cx).expect(". nudges the downbeat");
    assert!(
        (nudged.first_downbeat_seconds - (after.first_downbeat_seconds + 0.01).rem_euclid(2.0))
            .abs()
            < 1e-9,
        ". nudges 10 ms forward"
    );
    press(window, ",", cx);
    let back = grid_correction(&view, cx).expect(", nudges the downbeat");
    assert!(
        (back.first_downbeat_seconds - after.first_downbeat_seconds).abs() < 1e-9,
        ", nudges 10 ms back"
    );
}
