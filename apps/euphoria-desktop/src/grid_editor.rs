// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The beat grid corrections of the selected track: move its first
//! downbeat to the playhead, shift its bars by whole beats, nudge it by
//! milliseconds, count it at half or double tempo, or take it back. Every
//! change is a grid correction saved like the tempo and key corrections,
//! with the same Undo toast, and the cues analysis placed move with the
//! grid while the cues the user edited stay where they are.

use std::path::PathBuf;

use euphoria_core::{BeatGrid, Correction};
use gpui::Context;

use crate::app::EuphoriaApp;
use crate::library::Track;
use crate::toast::ToastAction;

/// How far one nudge moves the downbeat, in milliseconds.
pub(crate) const NUDGE_MILLISECONDS: f64 = 10.0;

/// The beat grid of the track the grid controls work on: the corrected
/// grid when the user set one, otherwise the analyzed one. A track
/// without either has no grid to edit.
pub(crate) fn shown_grid(track: &Track) -> Option<BeatGrid> {
    track.beat_grid()
}

impl EuphoriaApp {
    /// Puts a downbeat at the playhead: the grid keeps its tempo and moves
    /// so the first downbeat is the earliest one at or after the start.
    pub(crate) fn grid_downbeat_at_playhead(&mut self, cx: &mut Context<'_, Self>) {
        let seconds = f64::from(self.player.position_seconds());
        self.correct_grid(
            |grid| grid.downbeat_at(seconds),
            "First downbeat moved to the playhead",
            cx,
        );
    }

    /// Moves the bar start by one whole beat, backward or forward with a
    /// `direction` below or above zero, which sets a grid whose bars
    /// start one beat off right.
    pub(crate) fn grid_shift_beats(&mut self, direction: i32, cx: &mut Context<'_, Self>) {
        let words = if direction < 0 { "back" } else { "forward" };
        self.correct_grid(
            |grid| grid.shifted_by_beats(direction),
            &format!("Bars start one beat {words}"),
            cx,
        );
    }

    /// Moves the downbeat by `milliseconds`, fixing a grid a few
    /// milliseconds early or late.
    pub(crate) fn grid_nudge(&mut self, milliseconds: f64, cx: &mut Context<'_, Self>) {
        let moved = if milliseconds < 0.0 {
            "back"
        } else {
            "forward"
        };
        self.correct_grid(
            |grid| grid.nudged(milliseconds),
            &format!(
                "First downbeat nudged {} ms {moved}",
                milliseconds.abs() as i64
            ),
            cx,
        );
    }

    /// Counts the grid at double the tempo, the downbeat kept.
    pub(crate) fn grid_double(&mut self, cx: &mut Context<'_, Self>) {
        self.correct_grid(
            |grid| grid.doubled(),
            "Grid counted at double the tempo",
            cx,
        );
    }

    /// The same, the other way round.
    pub(crate) fn grid_halve(&mut self, cx: &mut Context<'_, Self>) {
        self.correct_grid(|grid| grid.halved(), "Grid counted at half the tempo", cx);
    }

    /// Takes the grid correction back: the analyzed grid and its cues.
    pub(crate) fn reset_grid(&mut self, cx: &mut Context<'_, Self>) {
        let Some(track) = self.selected_track() else {
            return;
        };
        if track.correction.grid.is_none() {
            return;
        }
        let Ok(correction) = track.correction.with_grid(None) else {
            return;
        };
        let path = track.path.clone();
        let before = track.correction;
        self.save_grid_correction(
            path,
            before,
            correction,
            "Grid back to the analyzed one",
            cx,
        );
    }

    /// Gives the selected track a grid changed by `change`, saved and
    /// refreshed like the other corrections, with a toast that offers
    /// Undo.
    fn correct_grid(
        &mut self,
        change: impl FnOnce(&BeatGrid) -> euphoria_core::GridCorrection,
        message: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(track) = self.selected_track() else {
            return;
        };
        let Some(grid) = shown_grid(track) else {
            return;
        };
        let correction = change(&grid);
        let path = track.path.clone();
        let before = track.correction;
        let Ok(correction) = before.with_grid(Some(correction)) else {
            return;
        };
        self.save_grid_correction(path, before, correction, message, cx);
    }

    /// Saves `correction` for the track at `path` like the tempo and key
    /// corrections, and ends with a toast that puts back the correction
    /// the track had before.
    fn save_grid_correction(
        &mut self,
        path: PathBuf,
        before: Correction,
        correction: Correction,
        message: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.grid_undo = Some((path.clone(), before));
        self.set_grid_correction(path, correction, cx);
        self.show_toast(
            message.to_string(),
            Some(ToastAction::UndoGridCorrection),
            cx,
        );
    }

    /// Puts back the correction the last grid edit replaced.
    pub(crate) fn undo_grid_correction(&mut self, cx: &mut Context<'_, Self>) {
        let Some((path, before)) = self.grid_undo.take() else {
            return;
        };
        self.set_grid_correction(path, before, cx);
    }

    /// Gives the track at `path` the correction in the library at once,
    /// then keeps it in the cache off the main thread.
    fn set_grid_correction(
        &mut self,
        path: PathBuf,
        correction: Correction,
        cx: &mut Context<'_, Self>,
    ) {
        self.session.set_correction(&path, correction);
        self.refresh_visible();
        self.refresh_mixes();
        cx.notify();
        let Some(cache) = self.session.cache() else {
            return;
        };
        let writer = self.by_ear.correction_writer.clone();
        writer.queue(&path, correction);
        cx.spawn(async move |this, cx| {
            let kept = cx
                .background_executor()
                .spawn(async move {
                    writer.write_latest(&path, |correction| cache.set_correction(&path, correction))
                })
                .await;
            if let Err(error) = kept {
                this.update(cx, |this, cx| {
                    this.notice = vec![format!(
                        "The grid shows, but it could not be kept for next time: {}",
                        error.chain()
                    )];
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}
