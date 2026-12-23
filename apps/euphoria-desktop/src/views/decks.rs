// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The decks under the table: deck A and deck B side by side, each with its
//! waveform, beat grid, cues, energy and transport, the mixer between them,
//! and the tracks to play next under them.

use std::rc::Rc;

use euphoria_core::harmony::{EnergyDirection, Relation};
use gpui::component::button::{Button, ButtonVariants};
use gpui::component::input::Input;
use gpui::component::menu::{DropdownMenu, PopupMenuItem};
use gpui::component::tooltip::Tooltip;
use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    ScrollEvent, SharedString, Stateful, TestSupportExt, canvas, div, px, relative,
};

use crate::app::EuphoriaApp;
use crate::artwork::ThumbnailSize;
use crate::deck_audio::DeckId;
use crate::decks::{DeckMode, DeckView, SuggestionScope};
use crate::format;
use crate::planner_playback::{PlanSource, PlanTiming};
use crate::player::fraction_along;
use crate::playlist_flow::DraggedTracks;
use crate::playlists::PlaylistId;
use crate::theme::Palette;
use crate::transition_plan::{window_detail, window_title};
use crate::views::artwork::cover_tile;
use crate::views::controls::{choice_button, pressed_button, toggle_row};
use crate::views::favorites;
use crate::views::key_chip::key_chip;
use crate::views::mashup;
use crate::views::panel_edge;
use crate::views::playlists::on_app;
use crate::views::track_overview::{self, LaneFrame, LaneInputs};
use crate::views::waveform::{SeenBounds, WaveformColours, waveform};
use crate::views::{GAP_MEDIUM, GAP_SMALL, GAP_TIGHT, LABEL_TEXT_SIZE, RADIUS_SMALL};
use crate::views::{SMALL_TEXT_SIZE, secondary_button, section_label};
use crate::waveforms::Waveform;
use euphoria_core::harmony::words::relation_name;

/// Height of a deck's waveform.
const DECK_WAVEFORM_HEIGHT: f32 = 64.0;

/// The element id of a deck's part `name`.
pub(crate) fn deck_part(name: &'static str, deck: DeckId) -> (&'static str, usize) {
    (name, deck_number(deck))
}

fn deck_number(deck: DeckId) -> usize {
    match deck {
        DeckId::A => 0,
        DeckId::B => 1,
    }
}

/// What a number on Euphoria's energy scale means.
pub(crate) const ENERGY_SCALE: &str = "On Euphoria's own scale from 1 to 10: 1 to 3 is calm, 4 to 6 a steady groove, 7 to 8 full and busy, 9 to 10 relentless.";

/// What a suggestion's set stage means.
pub(crate) const STAGE_MEANING: &str =
    "Where a track like this usually goes in a set, from its tempo and loudness among your tracks.";

/// The tooltip of a suggestion's energy: how it moves from deck A, then
/// what the number means.
pub(crate) fn energy_hint(move_hint: &str) -> String {
    format!("{move_hint}. {ENERGY_SCALE}")
}

/// The set stage a suggestion row shows for the track at `track_index`.
pub(crate) fn suggestion_stage_label(
    library: &crate::library::Library,
    track_index: usize,
) -> Option<&'static str> {
    library.stage_at(track_index).map(|stage| stage.label())
}

/// The tooltip of an energy direction button.
pub(crate) fn direction_hint(direction: EnergyDirection) -> &'static str {
    match direction {
        EnergyDirection::Up => {
            "Favors tracks one or two energy points above deck A, on Euphoria's 1 to 10 scale. Key and tempo still count."
        }
        EnergyDirection::Same => {
            "Favors tracks at deck A's energy, on Euphoria's 1 to 10 scale. Key and tempo still count."
        }
        EnergyDirection::Down => {
            "Favors tracks one or two energy points below deck A, on Euphoria's 1 to 10 scale. Key and tempo still count."
        }
    }
}

/// Height of the list of tracks to play next.
const SUGGESTIONS_HEIGHT: f32 = 150.0;

/// The loop lengths a deck offers, in bars.
pub(crate) const LOOP_BARS: [u32; 5] = [1, 2, 4, 8, 16];

/// The element id of the button looping `bars` bars of `deck`.
pub(crate) fn loop_id(deck: DeckId, bars: u32) -> (&'static str, usize) {
    ("deck-loop", deck_number(deck) * 100 + bars as usize)
}

/// The element id of cue `cue_index` of `deck`.
pub(crate) fn cue_id(deck: DeckId, cue_index: usize) -> (&'static str, usize) {
    ("deck-cue", deck_number(deck) * 100 + cue_index)
}

/// Makes `strip` a control a press or a drag sets to the pointer's place
/// along it, from 0 at its left edge to 1 at its right.
fn press_and_drag<Set>(
    strip: Stateful<Div>,
    seen_bounds: &SeenBounds,
    cx: &mut Context<'_, EuphoriaApp>,
    set: Set,
) -> Stateful<Div>
where
    Set: Fn(&mut EuphoriaApp, f32, &mut Context<'_, EuphoriaApp>) + Clone + 'static,
{
    let set_on_drag = set.clone();
    let on_press = seen_bounds.clone();
    let on_drag = seen_bounds.clone();
    let along = |bounds: &SeenBounds, x: gpui::Pixels| {
        bounds.get().map(|bounds| {
            fraction_along(
                x / px(1.0),
                bounds.left() / px(1.0),
                bounds.size.width / px(1.0),
            )
        })
    };
    strip
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if let Some(fraction) = along(&on_press, event.position.x) {
                    set(this, fraction, cx);
                }
                cx.stop_propagation();
            }),
        )
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            if event.pressed_button == Some(MouseButton::Left)
                && let Some(fraction) = along(&on_drag, event.position.x)
            {
                set_on_drag(this, fraction, cx);
            }
        }))
}

/// A horizontal fader at `value`, from 0 to 1.
pub(crate) fn fader<Set>(
    id: impl Into<gpui::ElementId>,
    value: f32,
    seen_bounds: &SeenBounds,
    palette: &Palette,
    cx: &mut Context<'_, EuphoriaApp>,
    set: Set,
) -> AnyElement
where
    Set: Fn(&mut EuphoriaApp, f32, &mut Context<'_, EuphoriaApp>) + Clone + 'static,
{
    let bounds = seen_bounds.clone();
    let track = div()
        .id(id)
        .relative()
        .h(px(18.0))
        .w_full()
        .child(
            canvas(move |seen, _, _| bounds.set(Some(seen)), |_, _, _, _| ())
                .absolute()
                .size_full(),
        )
        .child(
            div()
                .absolute()
                .top(px(8.0))
                .left_0()
                .right_0()
                .h(px(2.0))
                .rounded(RADIUS_SMALL)
                .bg(palette.line),
        )
        .child(
            div()
                .absolute()
                .top(px(3.0))
                .left(relative(value.clamp(0.0, 1.0)))
                .ml(px(-4.0))
                .w(px(8.0))
                .h(px(12.0))
                .rounded(RADIUS_SMALL)
                .bg(palette.text_secondary),
        );
    press_and_drag(track, seen_bounds, cx, set)
        .test_support()
        .into_any_element()
}

/// The menu that adds the track on `deck` to a playlist, while the deck has
/// a track and there is a playlist to add it to.
fn add_to_playlist_button(
    app: &EuphoriaApp,
    deck: DeckId,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<AnyElement> {
    app.decks.view(deck).path.as_ref()?;
    let playlists: Vec<(PlaylistId, String)> = app
        .session
        .playlists()
        .all()
        .iter()
        .map(|playlist| (playlist.id, playlist.name.clone()))
        .collect();
    if playlists.is_empty() {
        return None;
    }
    let app_handle = cx.entity().downgrade();
    Some(
        div()
            .flex_shrink_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(deck_part("deck-add-to-playlist", deck))
                    .ghost()
                    .label("Add to playlist")
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        playlists.iter().fold(menu, |menu, (id, name)| {
                            let id = *id;
                            menu.item(
                                PopupMenuItem::new(name.clone()).on_click(on_app(
                                    &app_handle,
                                    move |this, _, cx| {
                                        this.add_deck_track_to_playlist(deck, id, cx)
                                    },
                                )),
                            )
                        })
                    }),
            )
            .into_any_element(),
    )
}

/// The decks, the mixer and the suggestions.
pub(crate) fn render(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> impl IntoElement {
    let palette = app.theme.palette;
    let seen_content = app.decks_content_bounds.clone();
    let content = div()
        .relative()
        .flex()
        .flex_col()
        .gap(GAP_MEDIUM)
        .p(px(12.0))
        .child(
            canvas(
                move |bounds, _, _| seen_content.set(Some(bounds)),
                |_, _, _, _| (),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .children(back_to_plan(app, cx))
        .child(
            div()
                .flex()
                .gap(GAP_MEDIUM)
                .child(deck(app, DeckId::A, cx).test_support())
                .child(mixer(app, cx))
                .child(deck(app, DeckId::B, cx).test_support()),
        )
        .children(transition_row(app, cx))
        .child(match app.decks.mode {
            DeckMode::NextTrack => suggestions(app, cx),
            DeckMode::Mashup => mashup::ideas(app, cx),
        })
        .children(favorites::deck_transition(app, cx));
    div()
        .id("decks")
        .key_context(crate::views::DECKS_KEY_CONTEXT)
        .relative()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .when_some(app.decks_height(), |decks, height| decks.h(height))
        .border_t_1()
        .border_color(palette.line)
        .bg(palette.panel)
        .child(
            div()
                .id("decks-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(content)
                .test_support(),
        )
        .child(panel_edge::decks_top(app, cx))
        .test_support()
}

/// Where to mix from deck A into deck B, once the plan of the pair is
/// worked out: the shown window, the other good places to switch to, and
/// the button that plays the transition.
fn transition_row(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Option<AnyElement> {
    let (planned, shown) = app.deck_plan_window()?;
    let palette = app.theme.palette;
    let stems_checked = planned.stems_known() == (true, true);
    let verdict = app.deck_window_verdict()?;
    let shown_index = planned
        .plan
        .windows
        .iter()
        .position(|window| std::ptr::eq(window, shown))
        .unwrap_or(0);
    let markers = planned
        .plan
        .windows
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let tip = format!(
                "{}. {}",
                window_title(planned, window),
                window_detail(window, stems_checked)
            );
            let is_shown = index == shown_index;
            div()
                .id(("deck-plan-window", index))
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(RADIUS_SMALL)
                .cursor_pointer()
                .text_size(LABEL_TEXT_SIZE)
                .font_weight(FontWeight::SEMIBOLD)
                .map(|marker| {
                    if is_shown {
                        marker.bg(palette.accent).text_color(palette.accent_ink)
                    } else {
                        marker
                            .bg(palette.raised)
                            .border_1()
                            .border_color(palette.accent)
                            .text_color(palette.text)
                    }
                })
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(format!("{}", window.rank))
                .on_click(cx.listener(move |this, _, _, cx| this.select_deck_window(index, cx)))
                .test_support()
                .into_any_element()
        })
        .collect::<Vec<_>>();
    let is_testing = app.plan_source() == Some(PlanSource::Decks);
    Some(
        div()
            .id("deck-transition")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(GAP_SMALL)
            .child(section_label("Mix A into B", &palette))
            .children(markers)
            .child(
                div()
                    .id("deck-transition-summary")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(SMALL_TEXT_SIZE)
                    .text_color(palette.text_secondary)
                    .child(format!(
                        "{}. {}",
                        window_title(planned, shown),
                        verdict.label()
                    ))
                    .test_support(),
            )
            .child(
                secondary_button(
                    if is_testing {
                        "Stop"
                    } else {
                        "Test transition"
                    },
                    &palette,
                )
                .id("deck-test-transition")
                .on_click(cx.listener(|this, _, _, cx| this.test_deck_transition(cx)))
                .test_support(),
            )
            .test_support()
            .into_any_element(),
    )
}

/// The spans of the shown window on `deck`'s waveform, `duration` seconds
/// long: where the deck mixes out or in, and where the bass swaps.
fn transition_marks(app: &EuphoriaApp, deck: DeckId, duration: f64) -> Vec<AnyElement> {
    let Some((planned, window)) = app.deck_plan_window() else {
        return Vec::new();
    };
    let Some(timing) = PlanTiming::of(planned, window) else {
        return Vec::new();
    };
    if duration <= 0.0 {
        return Vec::new();
    }
    let palette = app.theme.palette;
    let seconds_at = |bar: f64| match deck {
        DeckId::A => timing.a_seconds_at(bar),
        DeckId::B => timing.b_seconds_at(bar),
    };
    let fraction = |seconds: f64| (seconds / duration).clamp(0.0, 1.0) as f32;
    let start = fraction(seconds_at(0.0));
    let end = fraction(seconds_at(window.bars as f64));
    let mut marks = vec![
        div()
            .id(deck_part("deck-transition-window", deck))
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(start))
            .w(relative((end - start).max(0.0)))
            .border_x_1()
            .border_color(palette.accent.opacity(0.7))
            .bg(palette.accent.opacity(0.12))
            .test_support()
            .into_any_element(),
    ];
    if let Some(swap_bar) = window.bass_swap_bar {
        let at = fraction(seconds_at(swap_bar.saturating_sub(1) as f64));
        marks.push(
            div()
                .id(deck_part("deck-bass-swap", deck))
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(at))
                .w(px(2.0))
                .bg(palette.text.opacity(0.7))
                .test_support()
                .into_any_element(),
        );
    }
    marks
}

/// The button that goes back to the plan the decks were opened from.
fn back_to_plan(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Option<AnyElement> {
    app.planner.return_to.as_ref()?;
    let palette = app.theme.palette;
    Some(
        div()
            .flex()
            .child(
                secondary_button("\u{2190} Back to plan", &palette)
                    .id("decks-back-to-plan")
                    .on_click(cx.listener(|this, _, window, cx| this.back_to_plan(window, cx)))
                    .test_support(),
            )
            .into_any_element(),
    )
}

fn deck(app: &EuphoriaApp, deck: DeckId, cx: &mut Context<'_, EuphoriaApp>) -> Stateful<Div> {
    let add_to_playlist = add_to_playlist_button(app, deck, cx);
    let palette = app.theme.palette;
    let decks = &app.decks;
    let view = decks.view(deck);
    let library = app.session.library();
    let track = view.track_index.and_then(|index| library.track(index));
    let position = decks.position_seconds(deck);
    let progress = view
        .duration_seconds
        .filter(|duration| *duration > 0.0)
        .map(|duration| (position / duration).clamp(0.0, 1.0) as f32);
    let state = view.path.as_ref().and_then(|path| app.waveform_of(path));
    let columns = match state {
        Some(Waveform::Ready(columns, _)) => Some(columns.clone()),
        _ => None,
    };
    let lanes = view.path.as_ref().map(|path| {
        let separated_path = path.clone();
        track_overview::overview_lanes(&LaneInputs {
            energy: match state {
                Some(Waveform::Ready(_, energy)) => energy.as_ref(),
                _ => None,
            },
            vocals: app.vocal_lane_of(path),
            separation: app.separation_shown(path),
            frame: LaneFrame::whole(
                view.duration_seconds.unwrap_or(0.0) as f32,
                progress,
                decks.waveform_bounds[deck_number(deck)].clone(),
            ),
            palette,
            on_separate: Rc::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.request_stems_of(separated_path.clone(), cx)
            })),
        })
    });

    let title: SharedString = track
        .map(|track| track.title().to_string())
        .unwrap_or_else(|| "No track".to_string())
        .into();
    let tempo = view.bpm.map(|bpm| {
        let heard = bpm * view.rate;
        if (view.rate - 1.0).abs() < 1e-4 {
            format!("{} BPM", format::bpm(bpm as f32))
        } else {
            format!(
                "{} \u{2192} {} BPM",
                format::bpm(bpm as f32),
                format::bpm(heard as f32)
            )
        }
    });
    let header = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .child(
            div()
                .flex_shrink_0()
                .px(px(6.0))
                .rounded(RADIUS_SMALL)
                .bg(palette.accent)
                .text_color(palette.accent_ink)
                .font_weight(FontWeight::SEMIBOLD)
                .child(deck.letter()),
        )
        .children(track.map(|track| {
            cover_tile(
                app,
                &track.path,
                px(28.0),
                ThumbnailSize::Small,
                deck_part("deck-cover", deck),
                cx,
            )
        }))
        .children(
            track
                .and_then(|track| track.key())
                .map(|key| key_chip(&key, &app.theme, app.tag_settings.key_notation)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .children(favorites::deck_star(app, deck, cx))
        .children(tempo.map(|tempo| {
            let out_of_reach = view.tempo_out_of_reach;
            div()
                .id(deck_part("deck-tempo", deck))
                .flex_shrink_0()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(if out_of_reach {
                    palette.danger
                } else {
                    palette.text_secondary
                })
                .child(if out_of_reach {
                    format!("{tempo}, not deck A's")
                } else {
                    tempo
                })
                .when(out_of_reach, |tempo| {
                    tempo.tooltip(|window, cx| {
                        Tooltip::new(
                            "Deck A's tempo is out of reach: a deck plays from half to twice its own speed, and this is the nearest.",
                        )
                        .build(window, cx)
                    })
                })
                .test_support()
        }));

    let waveform_area = waveform_with_grid(app, deck, view, columns, progress, cx);

    let cues = view.cues.iter().enumerate().map(|(cue_index, cue)| {
        let label: SharedString = format!(
            "{} {}",
            cue.section.name(),
            format::duration(cue.seconds as f32)
        )
        .into();
        choice_button(cue_id(deck, cue_index), label, false, &palette)
            .tooltip(|window, cx| {
                Tooltip::new("Play from this cue, aligning the upcoming downbeats when the other deck plays.")
                    .build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| this.play_deck_cue(deck, cue_index, cx)))
            .test_support()
    });

    let play_label = if view.loading {
        "Loading…"
    } else if decks.is_waiting(deck) {
        "Waiting for the downbeat"
    } else if view.playing {
        "Pause"
    } else {
        "Play"
    };
    let duration = view
        .duration_seconds
        .map(|duration| format::duration(duration as f32))
        .unwrap_or_default();
    let has_grid = view.grid.is_some();
    let loops = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(GAP_TIGHT)
        .child(
            div()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_secondary)
                .child("Loop bars"),
        )
        .children(LOOP_BARS.map(|bars| {
            let is_looping = decks.is_looping(deck, bars);
            pressed_button(loop_id(deck, bars), bars.to_string(), is_looping, &palette)
                .when(!has_grid, |button| button.opacity(0.5).cursor_default())
                .tooltip(move |window, cx| {
                    let text = if !has_grid {
                        "Looping needs the track's beat grid.".to_string()
                    } else if is_looping {
                        "Leave the loop: it plays to its end once more, then the track carries on."
                            .to_string()
                    } else {
                        format!(
                            "Loop {bars} {} from the next downbeat.",
                            if bars == 1 { "bar" } else { "bars" }
                        )
                    };
                    Tooltip::new(text).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_deck_loop(deck, bars, cx)))
                .test_support()
        }));
    let transport = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(GAP_SMALL)
        .child(
            pressed_button(
                deck_part("deck-play", deck),
                play_label,
                view.playing,
                &palette,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_deck_play(deck, cx)))
            .test_support(),
        )
        .child(
            div()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.text_secondary)
                .child(format!(
                    "{} / {duration}",
                    format::duration(position as f32)
                )),
        )
        .child(div().flex_1())
        .when(
            deck == DeckId::B
                && view.track_index.is_some()
                && !view.loading
                && view.problem.is_none(),
            |row| {
                row.child(
                    secondary_button("Move to A", &palette)
                        .id("deck-move-to-a")
                        .tooltip(|window, cx| {
                            Tooltip::new(
                                "Puts this track on deck A where it is and empties deck B.",
                            )
                            .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.move_b_to_a(cx)))
                        .test_support(),
                )
            },
        )
        .children(add_to_playlist)
        .child(
            secondary_button("Load selected", &palette)
                .id(deck_part("deck-load", deck))
                .on_click(cx.listener(move |this, _, _, cx| this.load_selected_on_deck(deck, cx)))
                .test_support(),
        );

    let switches = div()
        .flex()
        .flex_col()
        .child(
            toggle_row(
                deck_part("deck-keylock", deck),
                "Key lock",
                "Keeps the pitch when the tempo changes.",
                view.keylock,
                &app.switches,
                &palette,
            )
            .tooltip(|window, cx| {
                Tooltip::new("Off, the pitch follows the speed, as on a turntable.")
                    .build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_keylock(deck, cx)))
            .test_support(),
        )
        .when(deck == DeckId::B, |column| {
            column.child(
                toggle_row(
                    "deck-sync",
                    "Sync to A",
                    "Plays at deck A's tempo, upcoming downbeats lined up.",
                    app.decks.sync,
                    &app.switches,
                    &palette,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sync(cx)))
                .test_support(),
            )
        });

    div()
        .id(deck_part("deck", deck))
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(GAP_SMALL)
        .rounded(RADIUS_SMALL)
        .drag_over::<DraggedTracks>(move |style, _, _, _| style.bg(palette.accent.opacity(0.25)))
        .on_drop(cx.listener(move |this, dragged: &DraggedTracks, _, cx| {
            this.load_on_deck(deck, dragged.from_track, cx);
        }))
        .child(header)
        .child(waveform_area)
        .children(lanes.into_iter().flatten().map(|lane| lane.element))
        .child(div().flex().flex_wrap().gap(GAP_TIGHT).children(cues))
        .child(mashup::deck_controls(app, deck, cx))
        .children(view.problem.clone().map(|problem| {
            div()
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.danger)
                .child(problem)
        }))
        .child(transport)
        .child(switches)
        .child(loops)
}

/// The waveform of a deck with the downbeats of its grid and its cues
/// marked on it; a press or a drag moves the deck there.
fn waveform_with_grid(
    app: &EuphoriaApp,
    deck: DeckId,
    view: &DeckView,
    columns: Option<std::sync::Arc<[crate::peaks::BandPeaks]>>,
    progress: Option<f32>,
    cx: &mut Context<'_, EuphoriaApp>,
) -> AnyElement {
    let palette = app.theme.palette;
    let bounds = &app.decks.waveform_bounds[deck_number(deck)];
    let duration = view.duration_seconds.unwrap_or(0.0);
    let mut marks: Vec<AnyElement> = Vec::new();
    if let (Some(grid), true) = (view.grid, duration > 0.0) {
        let bar = grid.bar_seconds();
        let mut at = grid.first_downbeat_seconds;
        // One mark per bar, or per four bars on a long track, so marks stay
        // apart.
        let step = if duration / bar > 160.0 {
            bar * 4.0
        } else {
            bar
        };
        while at < duration {
            marks.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative((at / duration) as f32))
                    .w(px(1.0))
                    .bg(palette.text.opacity(0.12))
                    .into_any_element(),
            );
            at += step;
        }
    }
    if duration > 0.0
        && let Some((start, end)) = app.decks.loop_seconds(deck)
    {
        let left = (start / duration).clamp(0.0, 1.0) as f32;
        let right = (end / duration).clamp(0.0, 1.0) as f32;
        marks.push(
            div()
                .id(deck_part("deck-loop-region", deck))
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(left))
                .w(relative((right - left).max(0.0)))
                .border_x_2()
                .border_color(palette.accent)
                .bg(palette.accent.opacity(0.18))
                .test_support()
                .into_any_element(),
        );
    }
    marks.extend(transition_marks(app, deck, duration));
    if duration > 0.0 {
        for cue in &view.cues {
            marks.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative((cue.seconds / duration) as f32))
                    .w(px(2.0))
                    .bg(palette.accent)
                    .into_any_element(),
            );
        }
    }
    let strip = div()
        .id(deck_part("deck-waveform", deck))
        .relative()
        .h(px(DECK_WAVEFORM_HEIGHT))
        .child(waveform(
            columns,
            WaveformColours::of(&palette),
            progress,
            Vec::new(),
            bounds.clone(),
            px(DECK_WAVEFORM_HEIGHT),
        ))
        .children(marks);
    let seek: fn(&mut EuphoriaApp, f32, &mut Context<'_, EuphoriaApp>) = match deck {
        DeckId::A => |this, fraction, cx| this.seek_deck(DeckId::A, fraction, cx),
        DeckId::B => |this, fraction, cx| this.seek_deck(DeckId::B, fraction, cx),
    };
    press_and_drag(strip, bounds, cx, seek)
        .test_support()
        .into_any_element()
}

/// The faders of both decks and the crossfader between them.
fn mixer(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let label = |text: &'static str| {
        div()
            .text_size(SMALL_TEXT_SIZE)
            .text_color(palette.text_tertiary)
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(px(132.0))
        .gap(GAP_TIGHT)
        .child(section_label("Mixer", &palette))
        .child(label("Volume A"))
        .child(fader(
            deck_part("deck-volume", DeckId::A),
            decks.view(DeckId::A).volume,
            &decks.fader_bounds[0],
            &palette,
            cx,
            |this, value, cx| this.set_deck_volume(DeckId::A, value, cx),
        ))
        .child(label("Volume B"))
        .child(fader(
            deck_part("deck-volume", DeckId::B),
            decks.view(DeckId::B).volume,
            &decks.fader_bounds[1],
            &palette,
            cx,
            |this, value, cx| this.set_deck_volume(DeckId::B, value, cx),
        ))
        .child(label("A \u{2190} crossfader \u{2192} B"))
        .child(fader(
            "crossfader",
            decks.crossfader,
            &decks.crossfader_bounds,
            &palette,
            cx,
            |this, value, cx| this.set_crossfader(value, cx),
        ))
        .children(decks.load_readout().map(|readout| {
            let details: SharedString = readout.details().into();
            let tooltip = move |window: &mut gpui::Window, cx: &mut gpui::App| {
                Tooltip::new(details.clone()).build(window, cx)
            };
            if readout.has_dropped_frames() {
                div()
                    .id("deck-load-readout")
                    .pt(px(6.0))
                    .text_size(LABEL_TEXT_SIZE)
                    .text_color(crate::views::planner::amber())
                    .child(readout.dropped_text())
                    .tooltip(tooltip)
                    .test_support()
            } else {
                div()
                    .id("deck-load-hint")
                    .pt(px(6.0))
                    .text_size(LABEL_TEXT_SIZE)
                    .text_color(palette.text_tertiary)
                    .child("Load")
                    .tooltip(tooltip)
                    .test_support()
            }
        }))
}

/// The tracks that mix best after the one on deck A; a click loads one on
/// deck B.
fn suggestions(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let directions: Vec<_> = EnergyDirection::ALL
        .iter()
        .enumerate()
        .map(|(index, direction)| {
            let direction = *direction;
            choice_button(
                ("energy-direction", index),
                direction.label(),
                decks.direction == direction,
                &palette,
            )
            .tooltip(move |window, cx| Tooltip::new(direction_hint(direction)).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.set_energy_direction(direction, cx)))
            .test_support()
        })
        .collect();
    let scopes = scope_buttons(app, cx);
    let heading = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(GAP_SMALL)
        .children(mashup::mode_buttons(app, cx))
        .child(section_label("Next on deck B", &palette))
        .child(div().flex_1())
        .children(directions)
        .child(div().w(px(8.0)))
        .children(scopes);
    let filters = filter_controls(app, cx);
    suggestion_rows(app, heading, filters, cx)
}

/// The pool the suggestions are chosen from: the tempo window, the key
/// relations, the energy and tempo of the candidates and their genre.
pub(crate) fn filter_controls(
    app: &EuphoriaApp,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Vec<AnyElement> {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let mut controls = Vec::new();
    let counted = decks.counted_relations();
    let relation_buttons: Vec<AnyElement> = Relation::ALL
        .into_iter()
        .enumerate()
        .map(|(index, relation)| {
            choice_button(
                ("suggestion-relation", index),
                relation_name(relation),
                counted.contains(&relation),
                &palette,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_suggestion_relation(relation, cx);
            }))
            .test_support()
            .into_any_element()
        })
        .collect();
    let mut window = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .text_size(SMALL_TEXT_SIZE)
        .text_color(palette.text_secondary)
        .child("Tempo window")
        .child("within");
    window = window.child(
        div()
            .w(px(48.0))
            .child(Input::new(&app.filter_window_input).id("suggestion-window")),
    );
    window = window.child("percent");
    let mut beat_row = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .text_size(SMALL_TEXT_SIZE)
        .text_color(palette.text_secondary)
        .child("Tempo")
        .child("from");
    beat_row = beat_row.child(
        div()
            .w(px(48.0))
            .child(Input::new(&app.filter_bpm_from_input).id("suggestion-tempo-from")),
    );
    beat_row = beat_row.child("to");
    beat_row = beat_row.child(
        div()
            .w(px(48.0))
            .child(Input::new(&app.filter_bpm_to_input).id("suggestion-tempo-to")),
    );
    beat_row = beat_row.child("BPM");
    let mut energy_row = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .text_size(SMALL_TEXT_SIZE)
        .text_color(palette.text_secondary)
        .child("Energy")
        .child("from");
    energy_row = energy_row.child(
        div()
            .w(px(32.0))
            .child(Input::new(&app.filter_energy_from_input).id("suggestion-energy-from")),
    );
    energy_row = energy_row.child("to");
    energy_row = energy_row.child(
        div()
            .w(px(32.0))
            .child(Input::new(&app.filter_energy_to_input).id("suggestion-energy-to")),
    );
    energy_row = energy_row.child("of 10");
    let mut genre_row = div()
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .text_size(SMALL_TEXT_SIZE)
        .text_color(palette.text_secondary)
        .child("Genre");
    genre_row = genre_row.child(
        div()
            .w(px(96.0))
            .child(Input::new(&app.filter_genre_input).id("suggestion-genre")),
    );
    if let Some(problem) = &decks.filter_problem {
        let problem = problem.clone();
        controls.push(
            div()
                .id("suggestion-filter-problem")
                .text_size(SMALL_TEXT_SIZE)
                .text_color(palette.danger)
                .child(problem)
                .test_support()
                .into_any_element(),
        );
    }
    controls.extend(relation_buttons);
    controls.push(window.into_any_element());
    controls.push(beat_row.into_any_element());
    controls.push(energy_row.into_any_element());
    controls.push(genre_row.into_any_element());
    controls
}

/// The choices of where suggestions come from.
pub(crate) fn scope_buttons(
    app: &EuphoriaApp,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Vec<AnyElement> {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let playlists = app.session.playlists().all();
    [
        (SuggestionScope::Library, "Whole library".to_string()),
        (SuggestionScope::Shown, "Tracks shown".to_string()),
        (SuggestionScope::Favorites, "Favorites".to_string()),
    ]
    .into_iter()
    .chain(playlists.iter().map(|playlist| {
        let name = match &playlist.label {
            Some(label) => format!("{label} {}", playlist.name),
            None => playlist.name.clone(),
        };
        (SuggestionScope::Playlist(playlist.id), name)
    }))
    .collect::<Vec<_>>()
    .into_iter()
    .enumerate()
    .map(|(index, (scope, label))| {
        choice_button(
            ("suggestion-scope", index),
            label,
            decks.scope == scope,
            &palette,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.set_suggestion_scope(scope, cx)))
        .test_support()
        .into_any_element()
    })
    .collect()
}

/// The fit of a suggestion as a small number at the end of the row, with
/// the parts of the cost in a tooltip in plain words.
fn fit_cell(suggestion: &crate::decks::NextTrack, palette: &Palette) -> impl IntoElement {
    let tooltip = crate::next_rail::fit_tooltip(
        &suggestion.score,
        Some(suggestion.relation),
        suggestion.tempo_difference_percent,
        suggestion
            .energy_difference
            .map(|change| change.round() as i32),
        suggestion.is_favorite,
    );
    div()
        .id(("suggestion-fit", suggestion.track_index))
        .w(px(28.0))
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_size(SMALL_TEXT_SIZE)
        .font_features(crate::views::tabular_digits())
        .text_color(palette.text_secondary)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(suggestion.score.fit().to_string())
        .test_support()
}

fn suggestion_rows(
    app: &EuphoriaApp,
    heading: Div,
    filters: Vec<AnyElement>,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Div {
    let palette = app.theme.palette;
    let decks = &app.decks;
    let library = app.session.library();

    let hover_background = palette.raised;
    let hint = decks.suggestion_hint.as_ref().map(|hint| {
        crate::views::next_rail::filter_hint_line(hint, "deck-hint", &palette, cx)
            .into_any_element()
    });
    let rows: Vec<AnyElement> = decks
        .suggestions
        .iter()
        .filter_map(|suggestion| {
            let track = library.track(suggestion.track_index)?;
            let track_index = suggestion.track_index;
            let stage = suggestion_stage_label(library, track_index);
            let tempo = suggestion
                .tempo_difference_percent
                .map(format::signed_percent)
                .unwrap_or_default();
            let energy =
                track
                    .energy()
                    .zip(suggestion.energy_difference)
                    .map(|(energy, difference)| {
                        crate::next_rail::energy_pill(energy, difference.round() as i32, "deck A")
                    });
            Some(
                div()
                    .id(("suggestion", track_index))
                    .flex()
                    .items_center()
                    .gap(GAP_MEDIUM)
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(RADIUS_SMALL)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_background))
                    .child(
                        div()
                            .id(("suggestion-favorite", track_index))
                            .w(px(14.0))
                            .flex_shrink_0()
                            .when(suggestion.is_favorite, |mark| {
                                mark.child(favorites::star_icon(true, &palette)).tooltip(
                                    |window, cx| {
                                        Tooltip::new("A transition you marked as a favorite")
                                            .build(window, cx)
                                    },
                                )
                            }),
                    )
                    .child(
                        div().w(px(38.0)).flex_shrink_0().children(
                            track.key().map(|key| {
                                key_chip(&key, &app.theme, app.tag_settings.key_notation)
                            }),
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
                            .w(px(56.0))
                            .flex_shrink_0()
                            .text_color(palette.text_secondary)
                            .child(tempo),
                    )
                    .child(
                        div()
                            .id(("suggestion-energy", track_index))
                            .w(px(88.0))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(SMALL_TEXT_SIZE)
                            .font_features(crate::views::tabular_digits())
                            .text_color(palette.text_secondary)
                            .when_some(energy, |cell, energy| {
                                let hint = energy_hint(&energy.hint.unwrap_or_default());
                                cell.child(energy.text).tooltip(move |window, cx| {
                                    Tooltip::new(hint.clone()).build(window, cx)
                                })
                            }),
                    )
                    .child(match stage {
                        Some(label) => div()
                            .id(("suggestion-stage", track_index))
                            .w(px(64.0))
                            .flex_shrink_0()
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_secondary)
                            .child(label)
                            .tooltip(|window, cx| Tooltip::new(STAGE_MEANING).build(window, cx))
                            .test_support()
                            .into_any_element(),
                        None => div().w(px(64.0)).flex_shrink_0().into_any_element(),
                    })
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_tertiary)
                            .child(relation_name(suggestion.relation)),
                    )
                    .child(
                        div()
                            .id(("suggestion-verdict", track_index))
                            .w(px(96.0))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(SMALL_TEXT_SIZE)
                            .text_color(palette.text_secondary)
                            .child(app.suggestion_clash_label(track_index))
                            .tooltip(|window, cx| {
                                Tooltip::new("How the best window into this track sounds")
                                    .build(window, cx)
                            })
                            .test_support(),
                    )
                    .child(fit_cell(suggestion, &palette))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.load_suggestion(track_index, cx)),
                    )
                    .test_support()
                    .into_any_element(),
            )
        })
        .collect();
    let empty = if decks.view(DeckId::A).track_index.is_none() {
        Some("Load a track on deck A to see what mixes after it.")
    } else if decks.suggestions.is_empty() {
        Some("No track here mixes with deck A's key and tempo.")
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
            .id("deck-suggestions")
            .flex()
            .flex_col()
            .h(px(SUGGESTIONS_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&decks.suggestions_scroll)
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                cx.spawn(async move |this, cx| {
                    this.update(cx, |this, cx| this.request_suggestion_plans(cx))
                        .ok();
                })
                .detach();
            }))
            .children(rows)
            .children(empty.map(|text| {
                div()
                    .text_color(palette.text_tertiary)
                    .text_size(SMALL_TEXT_SIZE)
                    .child(text)
            }))
            .children(hint)
            .test_support(),
    )
}

#[cfg(test)]
mod energy_wording_tests {
    use super::*;

    #[test]
    fn the_energy_tooltip_says_how_it_moves_then_what_the_number_means() {
        let hint = energy_hint("Energy 7, 2 higher than deck A");
        assert!(hint.starts_with("Energy 7, 2 higher than deck A. "));
        assert!(hint.ends_with(ENERGY_SCALE));
        assert!(ENERGY_SCALE.contains("1 to 10"));
    }

    #[test]
    fn each_energy_direction_explains_itself_on_the_scale() {
        for direction in EnergyDirection::ALL {
            let hint = direction_hint(direction);
            assert!(hint.contains("1 to 10 scale"), "{direction:?}");
            assert!(hint.starts_with("Favors"), "{direction:?}");
            assert!(hint.contains("Key and tempo still count"), "{direction:?}");
        }
        assert_ne!(
            direction_hint(EnergyDirection::Up),
            direction_hint(EnergyDirection::Down)
        );
    }
}
