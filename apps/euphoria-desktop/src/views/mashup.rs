// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mashup mode of the decks: the key shift and stem levels under each deck,
//! and the tracks that layer over deck A's, with why, arrows to step through
//! them, and the export.

use euphoria_core::harmony::{BarState, MashupReason, StemPart};
use euphoria_core::stems::Stem;
use gpui::component::tooltip::Tooltip;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, TestSupportExt, div, px};

use crate::app::EuphoriaApp;
use crate::deck_audio::DeckId;
use crate::decks::DeckMode;
use crate::format;
use crate::views::controls::choice_button;
use crate::views::decks::{deck_part, fader, filter_controls, scope_buttons};
use crate::views::key_chip::key_chip;
use crate::views::{GAP_MEDIUM, GAP_SMALL, GAP_TIGHT, RADIUS_SMALL};
use crate::views::{SMALL_TEXT_SIZE, secondary_button, section_label};

/// Height of the list of ideas.
const IDEAS_HEIGHT: f32 = 190.0;

fn deck_number(deck: DeckId) -> usize {
    match deck {
        DeckId::A => 0,
        DeckId::B => 1,
    }
}

/// The two modes of the list under the decks.
pub(crate) fn mode_buttons(
    app: &EuphoriaApp,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Vec<AnyElement> {
    let palette = app.theme.palette;
    [
        (DeckMode::NextTrack, "Mix", "Tracks to play after deck A"),
        (DeckMode::Mashup, "Mashup", "Tracks to layer over deck A"),
    ]
    .into_iter()
    .map(|(mode, label, tip)| {
        choice_button(
            ("deck-mode", mode as usize),
            label,
            app.decks.mode == mode,
            &palette,
        )
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(cx.listener(move |this, _, _, cx| this.set_deck_mode(mode, cx)))
        .test_support()
        .into_any_element()
    })
    .collect()
}

/// The key shift of a deck and, when its track has stems, a level for each.
pub(crate) fn deck_controls(
    app: &EuphoriaApp,
    deck: DeckId,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Div {
    let palette = app.theme.palette;
    let view = app.decks.view(deck);
    let shift = view.shift_semitones;
    let shifted_key = app
        .session
        .library()
        .track(view.track_index.unwrap_or(usize::MAX))
        .and_then(|track| track.key())
        .filter(|_| shift != 0)
        .map(|key| key.transposed(shift));
    let label = |text: &'static str| {
        div()
            .text_size(SMALL_TEXT_SIZE)
            .text_color(palette.text_tertiary)
            .child(text)
    };
    let mut preset_row = None;
    if view.stem_files.is_some() {
        let playing = crate::mashup::part_of(view);
        let mut buttons = Vec::new();
        for (position, (name, part)) in [
            ("Full", StemPart::Full),
            ("Vocals", StemPart::Vocals),
            ("Instrumental", StemPart::Instrumental),
        ]
        .into_iter()
        .enumerate()
        {
            let chosen = playing == Some(part);
            buttons.push(
                choice_button(
                    ("deck-stem-preset", deck_number(deck) * 10 + position),
                    name,
                    chosen,
                    &palette,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.choose_deck_part(deck, part, cx)))
                .test_support()
                .into_any_element(),
            );
        }
        preset_row = Some(
            div()
                .flex()
                .gap(GAP_TIGHT)
                .children(buttons)
                .into_any_element(),
        );
    } else if let Some(path) = view.path.clone() {
        preset_row = Some(match app.stems.phase_of(&path) {
            Some(phase) => div()
                .id(deck_part("deck-separating", deck))
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child(phase.caption())
                .test_support()
                .into_any_element(),
            None => secondary_button("Separate stems", &palette)
                .id(deck_part("deck-separate", deck))
                .tooltip(|window, cx| {
                    Tooltip::new("Separates the vocals and the instrumental to play either one.")
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.request_stems_of(path.clone(), cx);
                    cx.notify();
                }))
                .test_support()
                .into_any_element(),
        });
    }
    let shift_row = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .child(label("Key"))
        .child(
            secondary_button("\u{2212}", &palette)
                .id(deck_part("deck-shift-down", deck))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let semitones = this.decks.view(deck).shift_semitones - 1;
                    this.set_deck_shift(deck, semitones, cx);
                }))
                .test_support(),
        )
        .child(
            div()
                .id(deck_part("deck-shift", deck))
                .min_w(px(28.0))
                .text_size(SMALL_TEXT_SIZE)
                .font_weight(FontWeight::MEDIUM)
                .child(if shift == 0 {
                    "0".to_string()
                } else {
                    format!("{shift:+}")
                })
                .test_support(),
        )
        .child(
            secondary_button("+", &palette)
                .id(deck_part("deck-shift-up", deck))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let semitones = this.decks.view(deck).shift_semitones + 1;
                    this.set_deck_shift(deck, semitones, cx);
                }))
                .test_support(),
        )
        .children(shifted_key.map(|key| key_chip(&key, &app.theme, app.tag_settings.key_notation)))
        .child(div().flex_1())
        .children(preset_row);

    let stems = if view.stem_files.is_some() && view.use_stems {
        let faders = Stem::ALL.iter().enumerate().map(|(slot, stem)| {
            let stem = *stem;
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(label(stem.label()))
                .child(fader(
                    ("deck-stem-level", deck_number(deck) * 10 + slot),
                    view.stem_levels[slot],
                    &app.decks.stem_fader_bounds[deck_number(deck)][slot],
                    &palette,
                    cx,
                    move |this, level, cx| this.set_deck_stem_level(deck, stem, level, cx),
                ))
        });
        Some(
            div()
                .flex()
                .gap(GAP_SMALL)
                .children(faders.collect::<Vec<_>>()),
        )
    } else if view.track_index.is_some()
        && view.stem_files.is_none()
        && app.decks.mode == DeckMode::Mashup
    {
        Some(
            div()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child("No stems yet: separate this track in the track detail to set the level of its vocals and instruments."),
        )
    } else {
        None
    };
    div()
        .flex()
        .flex_col()
        .gap(GAP_TIGHT)
        .child(shift_row)
        .children(stems)
}

/// The tracks that layer over deck A's; a click puts one on deck B.
pub(crate) fn ideas(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let library = app.session.library();
    let notation = app.tag_settings.key_notation;
    let count = decks.ideas.len();
    let position = decks
        .idea_index
        .map(|position| format!("{} of {count}", position + 1))
        .unwrap_or_else(|| format!("{count} ideas"));
    let modes = mode_buttons(app, cx);
    let scopes = scope_buttons(app, cx);
    let heading = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(GAP_SMALL)
        .children(modes)
        .child(section_label("Layer over deck A", &palette))
        .child(
            secondary_button("\u{2039}", &palette)
                .id("mashup-previous")
                .on_click(cx.listener(|this, _, _, cx| this.step_mashup_idea(-1, cx)))
                .test_support(),
        )
        .child(
            div()
                .id("mashup-position")
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_secondary)
                .child(position)
                .test_support(),
        )
        .child(
            secondary_button("\u{203a}", &palette)
                .id("mashup-next")
                .on_click(cx.listener(|this, _, _, cx| this.step_mashup_idea(1, cx)))
                .test_support(),
        )
        .child(
            secondary_button("Shuffle", &palette)
                .id("mashup-shuffle")
                .tooltip(|window, cx| {
                    Tooltip::new("Show the ideas in a new order, spread across key shifts.")
                        .build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| this.shuffle_mashup_ideas(cx)))
                .test_support(),
        )
        .child(
            secondary_button("Play both", &palette)
                .id("mashup-play")
                .tooltip(|window, cx| {
                    Tooltip::new("Start both decks, deck B's downbeats on deck A's.")
                        .build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| this.play_mashup(cx)))
                .test_support(),
        )
        .child(
            secondary_button("Export mashup\u{2026}", &palette)
                .id("mashup-export")
                .tooltip(|window, cx| {
                    Tooltip::new(
                        "Render both decks to a WAV file, from the downbeat each is on, with their shifts, stems and faders. The tracks are not changed.",
                    )
                    .build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| this.export_mashup(cx)))
                .test_support(),
        )
        .child(
            secondary_button("Save mashup", &palette)
                .id("mashup-save")
                .tooltip(|window, cx| {
                    Tooltip::new(
                        "Keep the pair as a favorite: both tracks, with their key shifts, stems and where each starts.",
                    )
                    .build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| this.save_mashup(cx)))
                .test_support(),
        )
        .child(div().flex_1())
        .children(scopes);

    let filters = filter_controls(app, cx);
    let hover_background = palette.raised;
    let chosen_background = palette.raised;
    let rows = decks
        .ideas
        .iter()
        .enumerate()
        .filter_map(|(position, idea)| {
            let track = library.track(idea.track_index)?;
            let describe =
                |reason: &MashupReason| reason.describe(|key| notation.spell(key).to_string());
            let mut reasons = idea.reasons.iter();
            let key_reason: SharedString = reasons.next().map(describe).unwrap_or_default().into();
            let other_reasons: SharedString = reasons
                .map(describe)
                .collect::<Vec<_>>()
                .join(" \u{b7} ")
                .into();
            let shift = idea.key.shift_semitones;
            let is_on_deck = decks.idea_index == Some(position);
            Some(
                div()
                    .id(("mashup-idea", idea.track_index))
                    .flex()
                    .flex_col()
                    .gap(GAP_TIGHT)
                    .py(px(4.0))
                    .px(px(6.0))
                    .rounded(RADIUS_SMALL)
                    .cursor_pointer()
                    .when(is_on_deck, |row| row.bg(chosen_background))
                    .hover(move |style| style.bg(hover_background))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(GAP_MEDIUM)
                            .child(div().w(px(38.0)).flex_shrink_0().children(
                                track.key().map(|key| key_chip(&key, &app.theme, notation)),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(track.title().to_string()),
                            )
                            .child(
                                div()
                                    .w(px(48.0))
                                    .flex_shrink_0()
                                    .text_size(SMALL_TEXT_SIZE)
                                    .text_color(if shift == 0 {
                                        palette.text_tertiary
                                    } else {
                                        palette.accent
                                    })
                                    .child(if shift == 0 {
                                        "no shift".to_string()
                                    } else {
                                        format!("{shift:+} st")
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(56.0))
                                    .flex_shrink_0()
                                    .text_color(palette.text_secondary)
                                    .child(format::signed_percent(idea.tempo.difference_percent)),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(48.0))
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_secondary)
                            .child(key_reason),
                    )
                    .child(
                        div()
                            .pl(px(48.0))
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_tertiary)
                            .child(other_reasons),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.load_mashup_idea(position, cx)),
                    )
                    .test_support(),
            )
        });
    let rows: Vec<_> = rows.collect();
    let empty = if decks.view(DeckId::A).track_index.is_none() {
        Some("Load a track on deck A to see what layers over it.".to_string())
    } else if decks.ideas.is_empty() && decks.stem_library.is_scanning() {
        Some("Looking for separated tracks\u{2026}".to_string())
    } else if decks.ideas.is_empty() {
        Some(
            "No track here layers over deck A: none is within two semitones of a fitting key and 8% of its tempo."
                .to_string(),
        )
    } else {
        None
    };
    let mut root = div().flex().flex_col().gap(GAP_TIGHT).child(heading);
    if !filters.is_empty() {
        root = root.child(
            div()
                .id("suggestion-filters")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(GAP_SMALL)
                .children(filters),
        );
    }
    root.child(
        div()
            .id("mashup-ideas")
            .flex()
            .flex_col()
            .h(px(IDEAS_HEIGHT))
            .overflow_y_scroll()
            .children(rows)
            .children(empty.map(|text| {
                div()
                    .text_color(palette.text_tertiary)
                    .text_size(SMALL_TEXT_SIZE)
                    .child(text)
            })),
    )
    .child(lineups(app, cx))
}

/// The line under the ideas: where the vocal track of the pair starts
/// over the other, ranked, with a row of bars showing who sings in each
/// bar of the shown lineup. A click on a lineup moves both decks there,
/// and the export renders from there.
pub(crate) fn lineups(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = app.theme.palette;
    let mut root = div()
        .flex()
        .flex_col()
        .gap(GAP_TIGHT)
        .child(section_label("Line up the vocal", &palette));
    let (a_loaded, b_loaded) = (
        app.decks.view(DeckId::A).track_index.is_some(),
        app.decks.view(DeckId::B).track_index.is_some(),
    );
    let stems_missing = DeckId::BOTH
        .into_iter()
        .filter(|deck| app.decks.view(*deck).track_index.is_some())
        .any(|deck| app.decks.view(deck).stem_files.is_none());

    if !a_loaded && !b_loaded {
        root = root.child(
            div()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child("Load a track on both decks to see where they line up."),
        );
        return root;
    }
    if stems_missing {
        return root.child(
            div()
                .flex()
                .items_center()
                .gap(GAP_SMALL)
                .child(
                    div()
                        .text_size(SMALL_TEXT_SIZE)
                        .text_color(palette.text_tertiary)
                        .child("Separate the stems of both tracks to see where they line up."),
                )
                .child(
                    secondary_button("Separate stems", &palette)
                        .id("mashup-separate-stems")
                        .on_click(cx.listener(|this, _, _, cx| this.request_lineup_stems(cx)))
                        .test_support(),
                ),
        );
    }
    let chosen = app.decks.selected_lineup;
    let rows = app
        .decks
        .lineups
        .iter()
        .enumerate()
        .map(|(position, lineup)| {
            let is_chosen = chosen == Some(position);
            let clash_colour = if lineup.clash_bars == 0 {
                palette.accent
            } else {
                palette.danger
            };
            let detail: SharedString = euphoria_core::harmony::lineup_line(lineup).into();
            div()
                .id(("mashup-lineup", position))
                .flex()
                .items_center()
                .gap(GAP_SMALL)
                .py(px(4.0))
                .px(px(6.0))
                .rounded(RADIUS_SMALL)
                .cursor_pointer()
                .when(is_chosen, |row| row.bg(palette.raised))
                .hover(move |style| style.bg(palette.raised))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(SMALL_TEXT_SIZE)
                        .text_color(palette.text_secondary)
                        .child(detail.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(SMALL_TEXT_SIZE)
                        .text_color(clash_colour)
                        .child(clash_words(lineup.clash_bars)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_mashup_lineup(position, cx);
                }))
                .test_support()
                .into_any_element()
        });
    root = root.children(rows.collect::<Vec<AnyElement>>());
    root = root.child(clash_row(app));
    root
}

fn clash_words(clash_bars: usize) -> SharedString {
    match clash_bars {
        0 => "no clash".into(),
        1 => "1 bar clash".into(),
        _ => format!("{clash_bars} bars clash").into(),
    }
}

/// One thin row of bar cells across the overlap of the shown lineup,
/// coloured per who sings.
fn clash_row(app: &EuphoriaApp) -> AnyElement {
    let palette = app.theme.palette;
    let Some(states) = app.mashup_clash_timeline() else {
        return div().into_any_element();
    };
    let cells = states.iter().enumerate().map(|(offset, state)| {
        let colour = match state {
            BarState::Both => palette.danger,
            BarState::VocalSings => palette.accent.opacity(0.55),
            BarState::InstrumentalSings => crate::views::planner::amber(),
            BarState::Neither => palette.text_tertiary.opacity(0.14),
        };
        let tip = format!("Bar {}: {state}", offset + 1);
        div()
            .id(("mashup-clash-cell", offset))
            .flex_1()
            .h_full()
            .rounded(RADIUS_SMALL)
            .bg(colour)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .test_support()
    });
    div()
        .id("mashup-clash-row")
        .flex()
        .w_full()
        .h(px(CLASH_ROW_HEIGHT))
        .gap(GAP_TIGHT)
        .children(cells)
        .test_support()
        .into_any_element()
}

/// The height of the clash row.
const CLASH_ROW_HEIGHT: f32 = 10.0;
