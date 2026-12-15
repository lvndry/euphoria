// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The column picker: the menu of every optional column with a check mark,
//! opened by right-clicking a table header, by **View > Columns** and by the
//! palette. Choosing a column shows or hides it.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, Stateful, TestSupportExt, anchored, deferred, div, px};

use crate::app::EuphoriaApp;
use crate::columns::ColumnId;
use crate::theme::Palette;
use crate::views::{
    GAP_SMALL, GAP_TIGHT, RADIUS_LARGE, RADIUS_SMALL, SMALL_TEXT_SIZE, section_label,
};

/// Width of the menu, room for a column name and its check.
const MENU_WIDTH: f32 = 200.0;
/// Height of one column row in the menu.
const ROW_HEIGHT: f32 = 26.0;
/// Width of the column of checks.
const CHECK_WIDTH: f32 = 12.0;
/// The least room kept between the menu and the edges of the window.
const WINDOW_MARGIN: f32 = 8.0;

/// The menu, when it is open, drawn after everything else in the window.
pub(crate) fn render(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Option<AnyElement> {
    let position = app.column_menu_at?;
    let palette = app.theme.palette;
    let rows: Vec<AnyElement> = ColumnId::OPTIONAL
        .into_iter()
        .map(|column| {
            let is_shown = app.column_choices.shows(column);
            row(("column-choice", column.position()), &palette)
                .child(
                    div()
                        .w(px(CHECK_WIDTH))
                        .text_color(palette.accent)
                        .child(if is_shown { "\u{2713}" } else { "" }),
                )
                .child(
                    div()
                        .text_color(if is_shown {
                            palette.text
                        } else {
                            palette.text_secondary
                        })
                        .child(column.label()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_column(column, cx)))
                .test_support()
                .into_any_element()
        })
        .collect();
    let menu = div()
        .id("column-picker")
        .occlude()
        .flex()
        .flex_col()
        .gap(GAP_TIGHT)
        .w(px(MENU_WIDTH))
        .p(GAP_SMALL)
        .rounded(RADIUS_LARGE)
        .border_1()
        .border_color(palette.line)
        .bg(palette.panel)
        .text_color(palette.text)
        .text_size(SMALL_TEXT_SIZE)
        .shadow_lg()
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.close_column_picker(cx);
        }))
        .child(section_label(gpui::SharedString::from("Columns"), &palette).px(GAP_SMALL))
        .children(rows)
        .test_support();
    Some(
        deferred(
            anchored()
                .position(position)
                .snap_to_window_with_margin(px(WINDOW_MARGIN))
                .child(menu),
        )
        .with_priority(1)
        .into_any_element(),
    )
}

fn row(id: impl Into<gpui::ElementId>, palette: &Palette) -> Stateful<Div> {
    let hover_background = palette.raised;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(GAP_SMALL)
        .h(px(ROW_HEIGHT))
        .px(GAP_SMALL)
        .rounded(RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_background))
}
