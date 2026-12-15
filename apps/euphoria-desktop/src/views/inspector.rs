// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The detail of the selected track: what it is, its key and tempo, its
//! waveform and, when analysis failed, why. Shown as a column on the right
//! or as a strip under the table, depending on the theme's layout.

use std::rc::Rc;

use euphoria_core::{Confidence, TagKeyAgreement};
use gpui::component::Icon;
use gpui::component::tooltip::Tooltip;
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, Pixels,
    SharedString, Stateful, TestSupportExt, Window, div, px,
};

use crate::app::EuphoriaApp;
use crate::artwork::ThumbnailSize;
use crate::decks::SuggestionScope;
use crate::format;
use crate::inspector_sections::SectionKind;
use crate::library::{Track, TrackStatus};
use crate::mixes::{MixSuggestion, keys_related_by};
use crate::tag_settings::NotationChoice;
use crate::theme::{Layout, Palette};
use crate::track_overview::{key_stretches, shows_key_timeline};
use crate::views::artwork::cover_tile;
use crate::views::by_ear;
use crate::views::cues;
use crate::views::favorites::star_button;
use crate::views::inspector_section;
use crate::views::key_chip::key_chip;
use crate::views::key_shift;
use crate::views::next_rail;
use crate::views::note_strip::note_strip;
use crate::views::player::{self, seek_on_press_and_drag};
use crate::views::review;
use crate::views::stems;
use crate::views::track_overview::{self, LaneFrame, LaneInputs};
use crate::views::waveform::{WAVEFORM_HEIGHT, WaveformColours, waveform};
use crate::views::wheel::{
    COLUMN_WHEEL_SIZE, LARGEST_WHEEL_SIZE, SMALLEST_WHEEL_SIZE, emphasis_for, wheel,
};
use crate::views::wheel_menu::wheel_menu;
use crate::views::{
    GAP_HUGE, GAP_LARGE, GAP_MEDIUM, GAP_SMALL, GAP_TIGHT, RADIUS_LARGE, RADIUS_MEDIUM,
    RADIUS_SMALL, STAT_TEXT_SIZE, TEXT_SIZE,
};
use crate::views::{LABEL_TEXT_SIZE, SMALL_TEXT_SIZE, section_label};
use crate::waveforms::Waveform;

/// The width of the title column of the Deck strip: room for a title on one
/// line, with an ellipsis and the full name on hover beyond it.
pub(crate) const STRIP_TITLE_COLUMN: f32 = 220.0;

/// The width of the key, tempo and energy boxes in the Deck strip, room for
/// "124.0 BPM" and "C# minor" whole.
const STRIP_STATISTICS_WIDTH: f32 = 360.0;

/// The width of the last area of the strip: the tabs over the section they show.
const STRIP_SECTION_WIDTH: f32 = 272.0;

/// Space around the contents of the inspector.
const PADDING: f32 = 16.0;

/// Height of the line between the table and the strip.
const STRIP_BORDER: f32 = 1.0;

/// Height of the line above the waveform and above the mixes list, with the
/// gap under it.
const HEADING_HEIGHT: f32 = 26.0;

/// The shortest the waveform is drawn in the strip, with the energy curve
/// and the key timeline under it in the shortest strip.
const SMALLEST_STRIP_WAVEFORM: f32 = 20.0;

/// Space between the rows of the waveform section.
const WAVEFORM_ROW_GAP: f32 = 6.0;

/// Height of one row of the mixes list, with the gap under it.
const MIX_ROW_HEIGHT: f32 = 32.0;

/// How tall the contents of the track detail may be. In the column the
/// contents scroll, so only the strip under the table has a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Room {
    Column,
    Strip { inner_height: f32 },
}

impl Room {
    /// How tall to draw the waveform when `others` is taken by the rows
    /// around it: the cue markers above, the energy curve and the key
    /// timeline under it. The usual height in the column, and as tall as
    /// the strip allows under its heading.
    fn waveform_height(self, others: f32) -> Pixels {
        match self {
            Room::Column => px(WAVEFORM_HEIGHT),
            Room::Strip { inner_height } => {
                px((inner_height - HEADING_HEIGHT - others).max(SMALLEST_STRIP_WAVEFORM))
            }
        }
    }

    /// How wide and tall to draw the Camelot wheel: its usual size in the
    /// column, and the height the strip leaves inside its padding, within
    /// limits, so the wheel never hides.
    fn wheel_size(self) -> f32 {
        match self {
            Room::Column => COLUMN_WHEEL_SIZE,
            Room::Strip { inner_height } => {
                (inner_height - STRIP_BORDER).clamp(SMALLEST_WHEEL_SIZE, LARGEST_WHEEL_SIZE)
            }
        }
    }

    /// How many of `available` mixing suggestions to list: all of them in
    /// the column, and as many as the strip has rows for, at least one.
    fn mix_count(self, available: usize) -> usize {
        match self {
            Room::Column => available,
            Room::Strip { inner_height } => {
                let rows = ((inner_height - HEADING_HEIGHT) / MIX_ROW_HEIGHT).floor() as usize;
                rows.max(1).min(available)
            }
        }
    }
}

/// The inspector for the selected track, or a hint when nothing is selected.
pub(crate) fn render(
    app: &EuphoriaApp,
    window: &Window,
    cx: &mut Context<'_, EuphoriaApp>,
) -> AnyElement {
    let theme = &app.theme;
    let palette = theme.palette;
    let is_column = theme.layout == Layout::InspectorRight;
    let strip_height = app.strip_height(window);
    let room = match theme.layout {
        Layout::InspectorRight => Room::Column,
        Layout::DeckBelow => Room::Strip {
            inner_height: strip_height / px(1.0) - 2.0 * PADDING,
        },
    };

    let container = match theme.layout {
        Layout::InspectorRight => div()
            .id("inspector")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(app.inspector_width(window))
            .gap(GAP_LARGE)
            .border_l_1()
            .overflow_y_scroll()
            .track_scroll(&app.inspector_scroll),
        Layout::DeckBelow => div()
            .id("inspector")
            .flex()
            .flex_shrink_0()
            .h(strip_height)
            .items_start()
            .gap(GAP_HUGE)
            .border_t_1(),
    }
    .p(px(PADDING))
    .bg(palette.panel)
    .border_color(palette.line);

    let Some(track) = app.selected_track() else {
        return container
            .child(
                div()
                    .text_color(palette.text_tertiary)
                    .child("Select a track to see its key, tempo and waveform."),
            )
            .test_support()
            .into_any_element();
    };

    // In the column every section fills the width. In the strip each has a
    // width of its own and the waveform takes what is left.
    let sized = |section: Div, strip_width: Option<f32>| match (is_column, strip_width) {
        (true, _) => section,
        (false, Some(width)) => section.w(px(width)).flex_shrink_0(),
        (false, None) => section.flex_1().min_w(px(300.0)),
    };
    let divided = |section: Div| {
        if is_column {
            section.pt(px(14.0)).border_t_1().border_color(palette.line)
        } else {
            section
        }
    };

    let strip_wheel = (!is_column)
        .then(|| key_wheel(track, app, room, cx))
        .flatten()
        .map(|section| sized(divided(section), Some(room.wheel_size())));

    let strip_notes = (!is_column)
        .then(|| note_strip(track, theme, app.tag_settings.key_notation))
        .flatten()
        .map(|notes| sized(div().child(notes), Some(STRIP_STATISTICS_WIDTH)));

    let header = if is_column {
        summary(track, app, cx)
    } else {
        strip_summary(track, app, cx)
    };
    let (top, strip_frame) = if is_column {
        (container, None)
    } else {
        (
            div()
                .id("inspector-strip")
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_start()
                .gap(GAP_HUGE)
                .overflow_x_scroll(),
            Some(container),
        )
    };
    let top = top
        .child(sized(header, Some(STRIP_TITLE_COLUMN + 4.0)))
        .children(review::section(track, app, cx).map(|section| sized(section, Some(300.0))))
        .children(status(track, &palette).map(|section| sized(divided(section), Some(280.0))))
        .child(sized(
            statistics(track, app, cx),
            Some(STRIP_STATISTICS_WIDTH),
        ))
        .children(strip_notes)
        .children(strip_wheel)
        .child(sized(waveform_section(track, app, room, cx), None))
        .children(
            cue_section(track, app, room, cx).map(|section| sized(divided(section), Some(280.0))),
        );

    if let Some(frame) = strip_frame {
        let shown = app.strip_section_shown();
        let content = section_body(shown, track, app, room, cx);
        return frame
            .child(top)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .w(px(STRIP_SECTION_WIDTH))
                    .h_full()
                    .gap(GAP_SMALL)
                    .child(inspector_section::tabs(app, shown, cx))
                    .child(
                        div()
                            .id("strip-section")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(content),
                    ),
            )
            .test_support()
            .into_any_element();
    }

    SectionKind::ALL
        .into_iter()
        .fold(top, |inspector, kind| {
            let body = section_body(kind, track, app, room, cx);
            inspector.children(inspector_section::collapsible(kind, app, body, cx).map(divided))
        })
        .test_support()
        .into_any_element()
}

/// The contents of the section `kind` for `track`, or nothing when the
/// track has none.
fn section_body(
    kind: SectionKind,
    track: &Track,
    app: &EuphoriaApp,
    room: Room,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<Div> {
    match kind {
        SectionKind::Mixes => mixes(app, room, cx),
        SectionKind::ByEar => by_ear::section(track, app, cx),
        SectionKind::KeyShift => key_shift::section(track, app, cx),
        SectionKind::Stems => Some(stems::section(track, app, cx)),
        SectionKind::Quality => quality(track, &app.theme.palette),
        SectionKind::Location => Some(location(track, &app.theme.palette)),
    }
}

/// The button that gives the selected track the whole window.
fn focus_button(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> impl IntoElement {
    let palette = app.theme.palette;
    let hover_background = palette.line;
    div()
        .id("focus-open")
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(GAP_TIGHT)
        .h(px(24.0))
        .px(px(8.0))
        .rounded(RADIUS_MEDIUM)
        .border_1()
        .border_color(palette.line)
        .bg(palette.raised)
        .text_size(SMALL_TEXT_SIZE)
        .text_color(palette.text_secondary)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_background))
        .tooltip(|window, cx| {
            Tooltip::new("Give this track the whole window (Enter)").build(window, cx)
        })
        .child(
            Icon::default()
                .path(crate::assets::EXPAND_ICON_PATH)
                .size(px(12.0))
                .text_color(palette.text_secondary),
        )
        .child("Focus")
        .on_click(cx.listener(|this, _, window, cx| this.open_focus_view(window, cx)))
        .test_support()
}

/// The star of the selected track.
fn track_star(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> impl IntoElement {
    let is_starred = app
        .selected_track()
        .is_some_and(|track| app.session.favorites().is_starred(&track.path));
    star_button(
        "inspector-star",
        is_starred,
        if is_starred {
            "Take the star off (F)"
        } else {
            "Star (F)"
        },
        &app.theme.palette,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        if let Some(index) = this.selected {
            this.toggle_star_on_track(index, cx);
        }
    }))
    .test_support()
}

/// The format and the length of a track, in one line.
fn format_and_length(track: &Track) -> String {
    match track.duration_seconds() {
        Some(seconds) => format!("{}, {}", track.format, format::duration(seconds)),
        None => track.format.clone(),
    }
}

/// The name of the track, with the whole of it on hover.
fn title_line(track: &Track, fit: impl FnOnce(Stateful<Div>) -> Stateful<Div>) -> impl IntoElement {
    let full_title: SharedString = track.title().to_string().into();
    let tooltip_title = full_title.clone();
    fit(div()
        .id("inspector-title")
        .text_size(TEXT_SIZE)
        .font_weight(FontWeight::SEMIBOLD)
        .tooltip(move |window, cx| Tooltip::new(tooltip_title.clone()).build(window, cx))
        .child(full_title))
    .test_support()
}

/// Cover placeholder, file name, folder and format, with the Focus button
/// and the star.
fn summary(track: &Track, app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = &app.theme.palette;
    div()
        .flex()
        .items_center()
        .gap(GAP_MEDIUM)
        .child(cover_tile(
            app,
            &track.path,
            px(56.0),
            ThumbnailSize::Large,
            "inspector-cover",
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(GAP_TIGHT)
                .child(title_line(track, |title| title.line_clamp(2)))
                .child(
                    div()
                        .truncate()
                        .text_color(palette.text_secondary)
                        .child(track.artist_or_folder()),
                )
                .child(
                    div()
                        .text_size(SMALL_TEXT_SIZE)
                        .text_color(palette.text_tertiary)
                        .child(format_and_length(track)),
                ),
        )
        .child(div().flex_1())
        .child(focus_button(app, cx))
        .child(track_star(app, cx))
}

/// The header of the Deck strip: the title on one line in a column that
/// stays wide enough to read, the artist, the format and the buttons.
fn strip_summary(track: &Track, app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = &app.theme.palette;
    div()
        .flex()
        .flex_col()
        .gap(GAP_TIGHT)
        .min_w(px(STRIP_TITLE_COLUMN))
        .child(title_line(track, |title| title.w_full().truncate()))
        .child(
            div()
                .truncate()
                .text_color(palette.text_secondary)
                .child(track.artist_or_folder()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(GAP_SMALL)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(SMALL_TEXT_SIZE)
                        .text_color(palette.text_tertiary)
                        .child(format_and_length(track)),
                )
                .child(focus_button(app, cx))
                .child(track_star(app, cx)),
        )
}

/// The key, the tempo and the energy in three boxes. The key and the tempo
/// say, when the core offers one, what else they could be: the runner up
/// key when the key is not rated high, and half or double the tempo. A
/// click on either takes it instead. A value the user set says so, with a
/// way back to the detected one.
fn statistics(track: &Track, app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let theme = &app.theme;
    let palette = &theme.palette;
    let notation = app.tag_settings.key_notation;
    let not_known_yet = match track.status {
        TrackStatus::Queued => "queued",
        TrackStatus::Analyzing => "analyzing",
        TrackStatus::Failed(_) => "not analyzed",
        TrackStatus::Missing => "file missing",
        TrackStatus::Analyzed(_) => "not detected",
    };
    let analysis = track.analysis();
    let correction = track.correction;
    let runner_up = shown_runner_up(track);
    let tempo_alternative = analysis
        .and_then(|analysis| analysis.tempo_alternative_in(app.session.library().tempo_range()))
        .filter(|_| correction.bpm.is_none() && !correction.bpm_confirmed);

    let key_value = match track.key() {
        Some(key) => key_reading(&key, notation, palette),
        None => statistic_value("\u{2013}"),
    };
    let key_note = match (track.key(), correction.key) {
        (Some(_), Some(_)) => {
            let back_to = match track.detected_key() {
                Some(detected) => format!("reset to {}", notation.spell(&detected)),
                None => "reset".to_string(),
            };
            Some(reset_note("key-reset", back_to, palette, cx, |this, cx| {
                this.reset_key(cx)
            }))
        }
        (Some(_), None) => runner_up.map(|runner_up| {
            let description: SharedString = format!(
                "The key that matched second best, {runner_up}. Compare the two by ear, and click to use it instead."
            )
            .into();
            let hover_background = palette.raised;
            div()
                .id("runner-up-key")
                .flex()
                .items_center()
                .gap(GAP_TIGHT)
                .px(px(2.0))
                .rounded(RADIUS_SMALL)
                .cursor_pointer()
                .hover(move |style| style.bg(hover_background))
                .text_size(LABEL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child("or")
                .child(key_chip(&runner_up, theme, notation))
                .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.accept_key(runner_up, cx)))
                .test_support()
                .into_any_element()
        }),
        (None, _) => Some(quiet_note(not_known_yet, palette).into_any_element()),
    };

    let (tempo, tempo_note) = match track.bpm() {
        Some(bpm) => (
            value_with_unit(format::bpm(bpm), "BPM", "tempo-unit", palette),
            match (correction.bpm, tempo_alternative, track.detected_bpm()) {
                (Some(_), _, detected) => Some(reset_note(
                    "tempo-reset",
                    match detected {
                        Some(detected) => format!("reset to {}", format::bpm(detected)),
                        None => "reset".to_string(),
                    },
                    palette,
                    cx,
                    |this, cx| this.reset_bpm(cx),
                )),
                (None, Some(alternative), _) => {
                    let hover_colour = palette.text;
                    let description: SharedString = format!(
                        "The beat could also be counted at {}. Click to use it instead.",
                        format::bpm(alternative)
                    )
                    .into();
                    let alternative_note =
                        quiet_note(format!("or {}", format::bpm(alternative)), palette)
                            .id("tempo-alternative")
                            .cursor_pointer()
                            .hover(move |style| style.text_color(hover_colour))
                            .tooltip(move |window, cx| {
                                Tooltip::new(description.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.accept_bpm(alternative, cx);
                            }))
                            .test_support()
                            .into_any_element();
                    Some(alternative_note)
                }
                _ => None,
            },
        ),
        None => (
            statistic_value("\u{2013}"),
            Some(quiet_note(not_known_yet, palette).into_any_element()),
        ),
    };
    let (energy, energy_note) = match (track.energy(), correction.energy) {
        (Some(rating), Some(_)) => (
            value_with_unit(rating.to_string(), "out of 10", "energy-unit", palette),
            Some(reset_note(
                "energy-reset",
                match track.detected_energy() {
                    Some(detected) => format!("reset to {detected}"),
                    None => "reset".to_string(),
                },
                palette,
                cx,
                |this, cx| this.reset_energy(cx),
            )),
        ),
        (Some(rating), None) => (
            value_with_unit(rating.to_string(), "out of 10", "energy-unit", palette),
            None,
        ),
        (None, _) if track.analysis().is_some() => (
            statistic_value("\u{2013}"),
            Some(quiet_note("not rated", palette).into_any_element()),
        ),
        (None, _) => (
            statistic_value("\u{2013}"),
            Some(quiet_note(not_known_yet, palette).into_any_element()),
        ),
    };
    let energy_set_mark = correction
        .energy
        .map(|_| set_by_you("energy-set-by-you", "energy", palette));

    let key_set_mark = correction
        .key
        .map(|_| set_by_you("key-set-by-you", "key", palette));
    let tempo_set_mark = correction
        .bpm
        .map(|_| set_by_you("tempo-set-by-you", "tempo", palette));

    let is_column = theme.layout == Layout::InspectorRight;
    let boxes = if is_column {
        let compact =
            |label, set_mark, value, note| statistic_compact(label, set_mark, value, note, palette);
        let key_box = compact("Key", key_set_mark, key_value, key_note);
        let tempo_box = compact("BPM", tempo_set_mark, tempo, tempo_note);
        let energy_box = compact("Energy", energy_set_mark, energy, energy_note);
        div()
            .flex()
            .items_center()
            .gap(GAP_MEDIUM)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .rounded(RADIUS_LARGE)
                    .border_1()
                    .border_color(palette.line)
                    .child(key_box)
                    .child(tempo_box)
                    .child(energy_box),
            )
            .children(key_wheel_of(track, app, COLUMN_WHEEL_SIZE, cx))
    } else {
        div()
            .flex()
            .rounded(RADIUS_LARGE)
            .border_1()
            .border_color(palette.line)
            .child(statistic("Key", key_set_mark, key_value, key_note, palette))
            .child(
                statistic("BPM", tempo_set_mark, tempo, tempo_note, palette)
                    .border_l_1()
                    .border_color(palette.line),
            )
            .child(
                statistic("Energy", energy_set_mark, energy, energy_note, palette)
                    .border_l_1()
                    .border_color(palette.line),
            )
    };

    div()
        .flex()
        .flex_col()
        .gap(GAP_SMALL)
        .child(boxes)
        .children(tag_key_line(track, notation, palette))
        .children(stage_line(track, app, palette))
        .when(is_column, |section| {
            section.children(note_strip(track, theme, notation))
        })
        .when(analysis.is_some(), |section| {
            section.child(by_ear::corrector(app, cx))
        })
}

/// The set stage of the track, such as "Stage: Peak", explained on hover.
/// Nothing when the track has no stage.
fn stage_line(track: &Track, app: &EuphoriaApp, palette: &Palette) -> Option<AnyElement> {
    let library = app.session.library();
    let stage = library.stage_at(library.index_of(&track.path)?)?;
    Some(
        div()
            .id("track-stage")
            .flex()
            .items_center()
            .gap(GAP_TIGHT)
            .text_size(LABEL_TEXT_SIZE)
            .text_color(palette.text_tertiary)
            .child("Stage:")
            .child(div().text_color(palette.text).child(stage.label()))
            .tooltip(|window, cx| {
                Tooltip::new(crate::track_filters::STAGE_EXPLANATION).build(window, cx)
            })
            .test_support()
            .into_any_element(),
    )
}

/// What the key field of the file's tags says next to the key above: the
/// same key, another key with how it differs and which reading to trust,
/// or text that is not a key. Nothing when the file has no key field.
fn tag_key_line(track: &Track, notation: NotationChoice, palette: &Palette) -> Option<AnyElement> {
    let tag_key = track.tag_key.as_ref()?;
    let spelled = tag_key
        .key
        .map(|tagged| format!("{} ({tagged})", notation.spell(&tagged)));
    let (headline, advice, is_conflict) = match (track.tag_key_agreement(), spelled) {
        (Some(TagKeyAgreement::Differs(difference)), Some(spelled)) => {
            let is_conflict = track.key_conflict().is_some();
            (
                format!("Tags say {spelled}, {}.", difference.label()),
                is_conflict.then_some(difference.advice()),
                is_conflict,
            )
        }
        (Some(TagKeyAgreement::Same), _) => ("Tags agree.".to_string(), None, false),
        (_, Some(spelled)) => (format!("Tags say {spelled}."), None, false),
        (_, None) => (
            format!(
                "Tags hold \u{201C}{}\u{201D}, not a key Euphoria reads.",
                tag_key.text
            ),
            None,
            false,
        ),
    };
    Some(
        div()
            .id("tag-key")
            .flex()
            .flex_col()
            .gap(GAP_TIGHT)
            .text_size(LABEL_TEXT_SIZE)
            .text_color(if is_conflict {
                palette.warning
            } else {
                palette.text_tertiary
            })
            .child(headline)
            .children(advice.map(|advice| div().text_color(palette.text_secondary).child(advice)))
            .test_support()
            .into_any_element(),
    )
}

/// The runner up key, offered beside the key when the key is not rated
/// high and the user has neither set it nor confirmed it with Looks right.
pub(crate) fn shown_runner_up(track: &Track) -> Option<euphoria_core::Key> {
    let analysis = track.analysis()?;
    let is_doubtful = analysis
        .key_confidence()
        .is_some_and(|confidence| confidence != Confidence::High);
    analysis.key_runner_up.filter(|_| {
        is_doubtful && track.correction.key.is_none() && !track.correction.key_confirmed
    })
}

/// The value of a box, large.
pub(crate) fn statistic_value(value: impl Into<SharedString>) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(STAT_TEXT_SIZE)
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(crate::views::tabular_digits())
        .child(value.into())
}

/// The value of a box, large, with its unit after it on the same baseline
/// in the style of a quiet note, such as "124.0 BPM" or "7 out of 10".
pub(crate) fn value_with_unit(
    value: String,
    unit: &'static str,
    unit_id: &'static str,
    palette: &Palette,
) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(GAP_TIGHT)
        .whitespace_nowrap()
        .child(statistic_value(value))
        .child(quiet_note(unit, palette).id(unit_id).test_support())
}

/// The key on one baseline: the code large and the musical name after it
/// in the style of a quiet note, such as "7A / D minor", or the other way
/// round, "D minor / 7A", when the notation puts the musical name first.
/// Short of room, only the musical name is cut, never the code.
fn key_reading(key: &euphoria_core::Key, notation: NotationChoice, palette: &Palette) -> Div {
    let name = key.to_string();
    let reading = div()
        .flex()
        .items_baseline()
        .gap(GAP_TIGHT)
        .min_w_0()
        .whitespace_nowrap();
    match notation {
        NotationChoice::Musical => reading
            .child(
                statistic_value(name)
                    .id("key-name")
                    .min_w_0()
                    .truncate()
                    .test_support(),
            )
            .child(
                quiet_note(format!("/ {}", key.camelot()), palette)
                    .id("key-code")
                    .flex_shrink_0()
                    .test_support(),
            ),
        NotationChoice::Camelot | NotationChoice::OpenKey => reading
            .child(
                statistic_value(notation.spell(key))
                    .id("key-code")
                    .flex_shrink_0()
                    .test_support(),
            )
            .child(
                quiet_note(format!("/ {name}"), palette)
                    .id("key-name")
                    .min_w_0()
                    .truncate()
                    .test_support(),
            ),
    }
}

/// The quiet line under the value of a box.
pub(crate) fn quiet_note(text: impl Into<SharedString>, palette: &Palette) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(LABEL_TEXT_SIZE)
        .text_color(palette.text_tertiary)
        .child(text.into())
}

/// Says that the user set the value, which wins over the detected one.
fn set_by_you(id: &'static str, what: &'static str, palette: &Palette) -> AnyElement {
    let explanation: SharedString = format!(
        "You set this {what}. It is used everywhere in place of the detected one, and kept when the track is analyzed again."
    )
    .into();
    div()
        .id(id)
        .whitespace_nowrap()
        .text_color(palette.accent)
        .child("by you")
        .tooltip(move |window, cx| Tooltip::new(explanation.clone()).build(window, cx))
        .test_support()
        .into_any_element()
}

/// The quiet line under a value the user set: a click on it goes back to
/// the detected value it names.
fn reset_note(
    id: &'static str,
    text: String,
    palette: &Palette,
    cx: &mut Context<'_, EuphoriaApp>,
    reset: impl Fn(&mut EuphoriaApp, &mut Context<'_, EuphoriaApp>) + 'static,
) -> AnyElement {
    let hover_colour = palette.text;
    quiet_note(text, palette)
        .id(id)
        .cursor_pointer()
        .hover(move |style| style.text_color(hover_colour))
        .on_click(cx.listener(move |this, _, _, cx| reset(this, cx)))
        .test_support()
        .into_any_element()
}

/// The label of a statistic, which never wraps.
fn statistic_label(label: &'static str, palette: &Palette) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("statistic-label-{label}")))
        .whitespace_nowrap()
        .text_size(LABEL_TEXT_SIZE)
        .text_color(palette.text_tertiary)
        .child(label)
        .test_support()
}

/// The quiet note of a statistic, whole: a unit or a key name is never cut.
fn statistic_note(label: &'static str, note: AnyElement) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("statistic-note-{label}")))
        .flex()
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(note)
        .test_support()
}

/// The mark under a value the user set, on a line of its own.
fn statistic_set_mark(
    label: &'static str,
    set_mark: Option<AnyElement>,
) -> impl Iterator<Item = impl IntoElement> {
    set_mark.into_iter().map(move |set_mark| {
        div()
            .id(SharedString::from(format!("statistic-set-mark-{label}")))
            .flex()
            .flex_shrink_0()
            .whitespace_nowrap()
            .text_size(LABEL_TEXT_SIZE)
            .child(set_mark)
            .test_support()
    })
}

/// One box: its label, the value, a quiet note under it when it has one,
/// and under that whether the user set the value.
fn statistic(
    label: &'static str,
    set_mark: Option<AnyElement>,
    value: Div,
    note: Option<AnyElement>,
    palette: &Palette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(STATISTIC_CELL_WIDTH))
        .gap(GAP_TIGHT)
        .px(px(12.0))
        .py(px(10.0))
        .child(statistic_label(label, palette))
        .child(value)
        .children(note.map(|note| statistic_note(label, note)))
        .children(statistic_set_mark(label, set_mark))
}

/// Width of the label column of the compact statistics, room for the
/// longest label ("Energy") at its size.
const STATISTIC_LABEL_WIDTH: f32 = 46.0;

/// The least width of a box of the strip, room for "124.0 BPM" and
/// "C# minor" at their size beside the padding.
const STATISTIC_CELL_WIDTH: f32 = 84.0;

/// One row of the column: the label, and beside it the value with its
/// note under it when it has one and under that whether the user set the
/// value. The label and the value block share the row's centre line, and
/// every row has the same padding above and below. Every row but the first
/// has a line above it.
fn statistic_compact(
    label: &'static str,
    set_mark: Option<AnyElement>,
    value: Div,
    note: Option<AnyElement>,
    palette: &Palette,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("statistic-row-{label}")))
        .when(label != "Key", |row| {
            row.border_t_1().border_color(palette.line)
        })
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .min_w_0()
        .px(GAP_SMALL)
        .py(GAP_SMALL)
        .child(
            div()
                .w(px(STATISTIC_LABEL_WIDTH))
                .flex_shrink_0()
                .child(statistic_label(label, palette)),
        )
        .child(
            div()
                .id(SharedString::from(format!("statistic-value-{label}")))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(value)
                .children(note.map(|note| statistic_note(label, note)))
                .children(statistic_set_mark(label, set_mark))
                .test_support(),
        )
        .test_support()
        .into_any_element()
}

/// The id of the playing track's title in the Deck strip, shown while
/// another track is selected.
pub(crate) const STRIP_PLAYING_TITLE_ID: &str = "strip-playing-title";

/// The waveform, which is also where to seek: a press or a drag on it moves
/// playing to that point. In the strip under the table the play button and
/// the position sit beside it, since that layout has no player bar.
fn waveform_section(
    track: &Track,
    app: &EuphoriaApp,
    room: Room,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Div {
    let palette = app.theme.palette;
    let state = app.selected_waveform();
    let is_in_strip = app.theme.layout == Layout::DeckBelow;
    let (columns, note): (_, SharedString) = match (state, &track.status) {
        (Some(Waveform::Ready(columns, _)), _) => (
            Some(columns.clone()),
            track
                .duration_seconds()
                .map(format::duration)
                .unwrap_or_default()
                .into(),
        ),
        (Some(Waveform::Unreadable(_)), _) => (None, "Could not read this file".into()),
        (_, TrackStatus::Queued) => (None, "Waiting for analysis".into()),
        (_, TrackStatus::Analyzing) => (None, "Analyzing now".into()),
        (_, TrackStatus::Failed(_)) => (None, "Not available".into()),
        (_, TrackStatus::Missing) => (None, "The file is missing".into()),
        (Some(Waveform::Reading) | None, TrackStatus::Analyzed(_)) => {
            (None, "Reading audio".into())
        }
    };
    let is_in_player = app.selection_is_in_player();
    let note = match app.player.failure() {
        Some(problem) if is_in_strip && is_in_player => {
            div().text_color(palette.danger).child(problem.to_string())
        }
        _ if is_in_strip && is_in_player => div().child(app.player.time_label()),
        _ if is_in_strip && app.player.offers_pause() => match app.player_track() {
            Some(playing) => div()
                .flex()
                .gap(GAP_TIGHT)
                .child("Playing")
                .child(player::shows_playing_track_on_click(
                    div()
                        .id(STRIP_PLAYING_TITLE_ID)
                        .hover(move |style| style.text_color(palette.accent).underline())
                        .child(playing.title().to_string()),
                    cx,
                ))
                .child(format!("\u{b7} {}", app.player.time_label())),
            None => div().child(note),
        },
        _ => div().child(note),
    };

    let progress = app.player.progress().filter(|_| is_in_player);
    let duration_seconds = track.duration_seconds().unwrap_or(0.0);
    let separated_path = track.path.clone();
    let lanes = track_overview::overview_lanes(&LaneInputs {
        energy: match state {
            Some(Waveform::Ready(_, energy)) => energy.as_ref(),
            _ => None,
        },
        vocals: app.vocal_lane_of(&track.path),
        separation: app.separation_shown(&track.path),
        frame: LaneFrame::whole(duration_seconds, progress, app.waveform_bounds.clone()),
        palette,
        on_separate: Rc::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.request_stems_of(separated_path.clone(), cx)
        })),
    });
    // The timeline is the detector's. Once the user corrects the key, the
    // detector's sections are the very thing they disagreed with, and a
    // strip of them under a different key reads as a contradiction, so it
    // is hidden until the correction is reset.
    let key_timeline = track.analysis().and_then(|analysis| {
        if track.correction.key.is_some()
            || !shows_key_timeline(analysis.key, &analysis.key_timeline)
        {
            return None;
        }
        let stretches = key_stretches(&analysis.key_timeline, analysis.duration_seconds);
        (!stretches.is_empty()).then(|| {
            track_overview::key_timeline(
                &stretches,
                analysis.duration_seconds,
                progress,
                &app.theme,
                app.tag_settings.key_notation,
            )
        })
    });
    let shown_cues = cues::shown_cues(track, app);
    let cue_fractions = cues::fractions(&shown_cues, duration_seconds);
    // The waveform's width as last drawn; the lane is as wide.
    let lane_width = app
        .waveform_bounds
        .get()
        .map(|bounds| bounds.size.width / px(1.0));
    // Saved cues can be loaded before a queued track's duration is known.
    // They have no waveform positions until that analysis arrives.
    let marker_places = if cue_fractions.is_empty() {
        Vec::new()
    } else {
        cues::marker_places(&shown_cues, &cue_fractions, lane_width)
    };
    let cue_lane = (!marker_places.is_empty())
        .then(|| cues::lane(&shown_cues, duration_seconds, &marker_places, &palette, cx));
    // The rows other than the waveform, which takes the height left.
    let others = lanes
        .iter()
        .map(|lane| lane.height + WAVEFORM_ROW_GAP)
        .sum::<f32>()
        + key_timeline.as_ref().map_or(0.0, |_| {
            track_overview::KEY_TIMELINE_HEIGHT + WAVEFORM_ROW_GAP
        })
        + cue_lane.as_ref().map_or(0.0, |_| {
            cues::lane_height(&marker_places) + WAVEFORM_ROW_GAP
        });

    let scrubber = seek_on_press_and_drag(
        div().id("waveform").child(
            div()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        if event.click_count == 2 {
                            this.add_cue_at_pointer(event.position.x, event.modifiers, cx);
                        }
                    }),
                )
                .child(waveform(
                    columns,
                    WaveformColours::of(&palette),
                    progress,
                    cue_fractions,
                    app.waveform_bounds.clone(),
                    room.waveform_height(others),
                )),
        ),
        &app.waveform_bounds,
        is_in_player,
        cx,
    )
    .test_support();

    let section = div()
        .flex()
        .flex_col()
        .gap(px(WAVEFORM_ROW_GAP))
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(LABEL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child("Waveform")
                .child(note),
        )
        .children(cue_lane)
        .child(scrubber)
        .children(lanes.into_iter().map(|lane| lane.element))
        .children(key_timeline)
        .children(match state {
            Some(Waveform::Unreadable(reason)) => Some(
                div()
                    .text_size(SMALL_TEXT_SIZE)
                    .text_color(palette.text_secondary)
                    .child(reason.clone()),
            ),
            _ => None,
        });
    if is_in_strip {
        div()
            .flex()
            .items_center()
            .gap(GAP_MEDIUM)
            .child(player::play_button(app, cx))
            .child(section.flex_1().min_w_0())
    } else {
        section
    }
}

/// The cues of an analyzed track. The strip under the table has little
/// room, so there the list shows once the track has cues or the user's set,
/// and scrolls within the strip's height.
fn cue_section(
    track: &Track,
    app: &EuphoriaApp,
    room: Room,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<Div> {
    track.analysis()?;
    let list_height = match room {
        Room::Column => None,
        Room::Strip { inner_height } => {
            let track_cues = track.cues();
            if track_cues.cues.is_empty() && !track_cues.is_edited() {
                return None;
            }
            Some(px((inner_height - HEADING_HEIGHT).max(MIX_ROW_HEIGHT)))
        }
    };
    Some(cues::section(track, app, list_height, cx))
}

/// What a marked transition whose keys do not mix by the rules says in
/// place of its key relation.
const YOUR_TRANSITION: &str = "Your mix";

/// The tracks in the library that mix with the selected one, the marked
/// transitions out of it first.
fn mixes(app: &EuphoriaApp, room: Room, cx: &mut Context<'_, EuphoriaApp>) -> Option<Div> {
    if app.rail_anchor.is_some() {
        return Some(div().child(next_rail::section(
            app,
            room.mix_count(app.next_rows.len()),
            matches!(room, Room::Strip { .. }),
            cx,
        )));
    }
    let theme = &app.theme;
    let palette = theme.palette;
    if app.selected_track()?.key().is_none() && app.mixes.is_empty() {
        return None;
    }

    let mut narrowing = app.decks.filter.narrowing();
    match app.decks.scope {
        SuggestionScope::Library => {}
        SuggestionScope::Shown => narrowing.push("pool: tracks shown".to_string()),
        SuggestionScope::Favorites => narrowing.push("pool: favorites".to_string()),
        SuggestionScope::Playlist(_) => narrowing.push("pool: a playlist".to_string()),
    }
    let is_narrowed = !narrowing.is_empty();
    let shown_count = room.mix_count(app.mixes.len());
    let rows: Vec<Stateful<Div>> = app
        .mixes
        .iter()
        .take(shown_count)
        .filter_map(|mix| {
            let track_index = mix.track_index;
            let track = app.session.library().track(track_index)?;
            let note: Option<SharedString> = app
                .selected_track()
                .and_then(|selected| {
                    app.session
                        .favorites()
                        .transition(&selected.path, &track.path)
                })
                .and_then(|transition| transition.note.clone())
                .map(Into::into);
            let star = star_button(
                ("mix-star", track_index),
                mix.is_favorite,
                if mix.is_favorite {
                    "Take the mark off this transition"
                } else {
                    "Mark this transition as a favorite"
                },
                &palette,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_transition_from_selected(track_index, cx);
                cx.stop_propagation();
            }))
            .test_support();
            Some(
                div()
                    .id(("mix", track_index))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(GAP_MEDIUM)
                    .h(px(28.0))
                    .rounded(RADIUS_SMALL)
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.raised))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_and_reveal(track_index, cx);
                    }))
                    .when_some(note, |row, note| {
                        row.tooltip(move |window, cx| Tooltip::new(note.clone()).build(window, cx))
                    })
                    .child(star)
                    .child(
                        div().flex().flex_shrink_0().w(px(38.0)).children(
                            track
                                .key()
                                .map(|key| key_chip(&key, theme, app.tag_settings.key_notation)),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(track.title().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .justify_end()
                            .w(px(46.0))
                            .text_color(palette.text_secondary)
                            .children(mix.tempo_difference_percent.map(format::signed_percent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .justify_end()
                            .w(px(62.0))
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_tertiary)
                            .child(
                                mix.relation
                                    .map_or(YOUR_TRANSITION, |relation| relation.label()),
                            ),
                    )
                    .child(fit_cell(mix, &palette)),
            )
        })
        .collect();

    Some(
        div()
            .flex()
            .flex_col()
            .gap(GAP_TIGHT)
            .when(is_narrowed, |section| {
                section.child(reset_note(
                    "mixes-filter",
                    format!("Filtered: {}. Show the controls.", narrowing.join("; ")),
                    &palette,
                    cx,
                    |this, cx| {
                        if !this.decks.is_open {
                            this.toggle_decks(cx);
                        }
                        cx.notify();
                    },
                ))
            })
            .when(rows.is_empty(), |section| {
                section.child(
                    div()
                        .id("mixes-empty")
                        .text_color(palette.text_tertiary)
                        .child(if is_narrowed {
                            "No track in the suggestion pool mixes with this one under that filter."
                        } else {
                            "No track in the library mixes with this one yet."
                        })
                        .test_support(),
                )
            })
            .children(rows)
            .children(app.mix_hint.as_ref().map(|hint| {
                next_rail::filter_hint_line(hint, "mixes-hint", &palette, cx).into_any_element()
            })),
    )
}

/// The fit of a mix row as a small number at the end of it, with the parts
/// of the cost in a tooltip in plain words.
fn fit_cell(mix: &MixSuggestion, palette: &Palette) -> impl IntoElement {
    let tooltip = crate::next_rail::fit_tooltip(
        &mix.score,
        mix.relation,
        mix.tempo_difference_percent,
        None,
        mix.is_favorite,
    );
    div()
        .id(("mix-fit", mix.track_index))
        .flex()
        .flex_shrink_0()
        .justify_end()
        .w(px(28.0))
        .whitespace_nowrap()
        .text_size(SMALL_TEXT_SIZE)
        .font_features(crate::views::tabular_digits())
        .text_color(palette.text_secondary)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(mix.score.fit().to_string())
        .test_support()
}

/// The Camelot wheel of the track's key, `size` pixels square, with the
/// keys the suggestion filter's moves reach marked unless that is turned
/// off. Clicking it opens the menu of key moves. When the marks are on but
/// the moves reach no other key, a line under it says so and opens the
/// menu too.
pub(crate) fn key_wheel_of(
    track: &Track,
    app: &EuphoriaApp,
    size: f32,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<AnyElement> {
    let key = track.key()?;
    let palette = app.theme.palette;
    let relations = app.decks.filter.mix_options().relations;
    let emphasized = emphasis_for(&key, &relations, app.display.show_matching_keys);
    let reaches_nothing = shows_only_same_key_hint(track, app);
    let button = div()
        .id("camelot-wheel-button")
        .flex_shrink_0()
        .cursor_pointer()
        .tooltip(|window, cx| Tooltip::new(WHEEL_HINT).build(window, cx))
        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
            this.open_wheel_menu(event.position(), cx);
        }))
        .child(wheel(key.camelot(), emphasized, &palette, size));
    let hint = reaches_nothing.then(|| {
        div()
            .id("wheel-moves-hint")
            .w(px(size.max(HINT_SMALLEST_WIDTH)))
            .text_center()
            .text_size(LABEL_TEXT_SIZE)
            .line_height(px(HINT_LINE_HEIGHT))
            .text_color(palette.text_tertiary)
            .cursor_pointer()
            .hover(|style| style.underline())
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                this.open_wheel_menu(event.position(), cx);
            }))
            .child(ONLY_SAME_KEY_HINT)
            .test_support()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .gap(GAP_TIGHT)
            .child(button)
            .children(hint)
            .children(wheel_menu(app, cx))
            .into_any_element(),
    )
}

/// What hovering the wheel outside its cells says.
const WHEEL_HINT: &str = "Click to choose key moves";
/// The line under the wheel when the key moves reach no other key.
const ONLY_SAME_KEY_HINT: &str = "Only same key is ticked";
const HINT_LINE_HEIGHT: f32 = 14.0;
/// The narrowest the line under the wheel is, so it wraps on two lines at
/// most beside a small wheel.
const HINT_SMALLEST_WIDTH: f32 = 100.0;
/// The height the line under the wheel takes from the wheel in the strip,
/// two lines and the gap above them.
const HINT_ROOM: f32 = 2.0 * HINT_LINE_HEIGHT + 4.0;

/// Whether the wheel of `track` has the line under it that says only the
/// same key is ticked.
fn shows_only_same_key_hint(track: &Track, app: &EuphoriaApp) -> bool {
    app.display.show_matching_keys
        && track.key().is_some_and(|key| {
            keys_related_by(&key, &app.decks.filter.mix_options().relations).is_empty()
        })
}

/// The wheel alone, as tall as the strip allows, for the Deck strip.
fn key_wheel(
    track: &Track,
    app: &EuphoriaApp,
    room: Room,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<Div> {
    let hint_room = if shows_only_same_key_hint(track, app) {
        HINT_ROOM
    } else {
        0.0
    };
    key_wheel_of(track, app, room.wheel_size() - hint_room, cx)
        .map(|key_wheel| div().flex().items_center().child(key_wheel))
}

/// Why a failed track failed, or that an unfinished one is queued or
/// being analyzed.
fn status(track: &Track, palette: &Palette) -> Option<Div> {
    let section = div().flex().flex_col().gap(GAP_SMALL);
    match &track.status {
        TrackStatus::Analyzed(_) => None,
        TrackStatus::Queued => Some(
            section.child(section_label("Analysis", palette)).child(
                div()
                    .text_color(palette.text_secondary)
                    .child("Queued. It will be analyzed when the tracks ahead of it are done."),
            ),
        ),
        TrackStatus::Analyzing => Some(
            section.child(section_label("Analysis", palette)).child(
                div()
                    .text_color(palette.text_secondary)
                    .child("Being analyzed now."),
            ),
        ),
        TrackStatus::Failed(reason) => Some(
            section
                .child(section_label("Analysis", palette))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.danger)
                        .child("Could not analyze this file"),
                )
                .child(
                    div()
                        .text_color(palette.text_secondary)
                        .child(reason.clone()),
                ),
        ),
        TrackStatus::Missing => Some(
            section
                .child(section_label("File", palette))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.danger)
                        .child("This file is missing"),
                )
                .child(div().text_color(palette.text_secondary).child(format!(
                    "It is no longer at {}. It was moved, deleted, or is on a drive that is \
                     not connected. Right click the track and choose Locate\u{2026} to point \
                     Euphoria at where it is now, or Remove from Library. Its playlists, \
                     favorites and edited cues are kept until it is removed.",
                    track.path.display()
                ))),
        ),
    }
}

/// The sound quality verdict, why, and what it is based on.
fn quality(track: &Track, palette: &Palette) -> Option<Div> {
    let report = track.quality()?;
    let notes = report.notes();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(GAP_SMALL)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(report.verdict.label()),
            )
            .child(
                div()
                    .text_color(palette.text_secondary)
                    .child(report.reason()),
            )
            .child(
                div()
                    .text_size(SMALL_TEXT_SIZE)
                    .text_color(palette.text_tertiary)
                    .child(format::quality_details(report)),
            )
            .children(notes.into_iter().map(|note| {
                div()
                    .text_size(SMALL_TEXT_SIZE)
                    .text_color(palette.danger)
                    .child(note)
            })),
    )
}

/// Where the file is on disk.
fn location(track: &Track, palette: &Palette) -> Div {
    div().flex().flex_col().gap(GAP_SMALL).child(
        div()
            .text_size(SMALL_TEXT_SIZE)
            .text_color(palette.text_secondary)
            .child(track.path.to_string_lossy().into_owned()),
    )
}
