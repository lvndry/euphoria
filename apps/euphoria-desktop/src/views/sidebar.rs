// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The column on the left: parts of the library, and the folders added as a
//! tree of the subfolders that hold tracks. Only the folder rows in view are
//! built, so a tree of hundreds of folders stays quick.

use gpui::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui::component::scroll::Scrollbar;
use gpui::component::tooltip::Tooltip;
use gpui::component::{Icon, IconName};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, SharedString, TestSupportExt, div, px,
    uniform_list,
};

use crate::app::EuphoriaApp;
use crate::format;
use crate::library::LibraryFilter;
use crate::panels::SIDEBAR_WIDTH;
use crate::rescan::{RESCAN_FOLDER_ITEM, RESCAN_TOOLTIP};
use crate::theme::Palette;
use crate::views::{GAP_SMALL, GAP_TIGHT, RADIUS_MEDIUM, RADIUS_SMALL};
use crate::views::{LABEL_TEXT_SIZE, section_label};

const PRIVACY_NOTE: &str = if cfg!(target_os = "macos") {
    "Works offline. Your files stay on this Mac."
} else {
    "Works offline. Your files stay on this computer."
};

/// Height of every row of the sidebar.
const ROW_HEIGHT: f32 = 28.0;

/// How far each level of the folder tree is set in.
const INDENT_PER_LEVEL: f32 = 12.0;

/// Width of the disclosure triangle, and of the space left where a folder
/// has nothing inside to show.
const DISCLOSURE_WIDTH: f32 = 16.0;

/// The sidebar.
pub(crate) fn render(app: &EuphoriaApp, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let palette = app.theme.palette;
    let counts = app.sidebar_counts();
    let hover_background = palette.raised;

    let in_library = app.playlist.is_none() && !app.set_builder.is_open && !app.showing_favorites;
    let favorites_are_current = app.playlist.is_none() && app.showing_favorites;
    let all_tracks_is_current =
        in_library && app.filter == LibraryFilter::AllTracks && app.folder.is_none();
    let needs_review_is_current = in_library && app.filter == LibraryFilter::NeedsReview;
    let missing_is_current = in_library && app.filter == LibraryFilter::Missing;
    let recently_added_is_current = in_library && app.filter == LibraryFilter::RecentlyAdded;

    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .min_h_0()
        .w(px(SIDEBAR_WIDTH))
        .px(px(8.0))
        .py(px(12.0))
        .gap(GAP_TIGHT)
        .bg(palette.sidebar)
        .border_r_1()
        .border_color(palette.line)
        .child(section_label("Library", &palette).px(px(8.0)).py(px(4.0)))
        .child(
            row(
                "All tracks",
                Some(count_badge(
                    "all-tracks-count",
                    RowCount::Settled(counts.total),
                    &palette,
                )),
                all_tracks_is_current,
                &palette,
            )
            .id("all-tracks")
            .cursor_pointer()
            .when(!all_tracks_is_current, |row| {
                row.hover(move |style| style.bg(hover_background.opacity(0.6)))
            })
            .on_click(cx.listener(|this, _, _, cx| this.show_all_tracks(cx)))
            .test_support(),
        )
        .child(
            row(
                "Needs review",
                Some(count_badge(
                    "needs-review-count",
                    needs_review_count(app),
                    &palette,
                )),
                needs_review_is_current,
                &palette,
            )
            .id("needs-review")
            .cursor_pointer()
            .when(!needs_review_is_current, |row| {
                row.hover(move |style| style.bg(hover_background.opacity(0.6)))
            })
            .on_click(cx.listener(|this, _, _, cx| this.show_tracks_needing_review(cx)))
            .test_support(),
        )
        .child(
            row(
                "Favorites",
                Some(count_badge(
                    "favorites-count",
                    favorites_count(app),
                    &palette,
                )),
                favorites_are_current,
                &palette,
            )
            .id("favorites")
            .cursor_pointer()
            .when(!favorites_are_current, |row| {
                row.hover(move |style| style.bg(hover_background.opacity(0.6)))
            })
            .on_click(cx.listener(|this, _, _, cx| this.show_favorites(cx)))
            .test_support(),
        )
        .child(
            row(
                "Recently added",
                Some(count_badge(
                    "recently-added-count",
                    RowCount::when_settling(
                        counts.recently_added,
                        app.session.progress().is_active(),
                    ),
                    &palette,
                )),
                recently_added_is_current,
                &palette,
            )
            .id("recently-added")
            .cursor_pointer()
            .when(!recently_added_is_current, |row| {
                row.hover(move |style| style.bg(hover_background.opacity(0.6)))
            })
            .on_click(cx.listener(|this, _, _, cx| this.show_recently_added(cx)))
            .test_support(),
        )
        .when(counts.missing > 0, |sidebar| {
            sidebar.child(
                row(
                    "Missing files",
                    Some(count_badge(
                        "missing-files-count",
                        RowCount::Settled(counts.missing),
                        &palette,
                    )),
                    missing_is_current,
                    &palette,
                )
                .id("missing-files")
                .cursor_pointer()
                .when(!missing_is_current, |row| {
                    row.hover(move |style| style.bg(hover_background.opacity(0.6)))
                })
                .on_click(cx.listener(|this, _, _, cx| this.show_missing_tracks(cx)))
                .test_support(),
            )
        })
        .child(
            row("Set builder", None, app.set_builder.is_open, &palette)
                .id("set-builder-entry")
                .cursor_pointer()
                .when(!app.set_builder.is_open, |row| {
                    row.hover(move |style| style.bg(hover_background.opacity(0.6)))
                })
                .on_click(cx.listener(|this, _, _, cx| this.open_set_builder(cx)))
                .test_support(),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .pt(px(16.0))
                .pb(px(4.0))
                .child(section_label("Folders", &palette))
                .when(!app.session.library().folders().is_empty(), |header| {
                    header.child(rescan_button(app, &palette, cx))
                }),
        )
        .child(folder_tree(app, &palette, cx))
        .child(crate::views::playlists::sidebar_section(app, cx))
        .child(
            div()
                .flex_shrink_0()
                .p(px(8.0))
                .text_size(LABEL_TEXT_SIZE)
                .text_color(palette.text_tertiary)
                .child(PRIVACY_NOTE),
        )
}

/// The button that looks through the folders again. It dims and does
/// nothing while folders are being searched.
fn rescan_button(app: &EuphoriaApp, palette: &Palette, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    let hover_background = palette.raised;
    let is_searching = app.scans.is_running();
    let button = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .rounded(RADIUS_SMALL)
        .text_color(palette.text_tertiary)
        .child(
            Icon::default()
                .path(crate::assets::REFRESH_ICON_PATH)
                .size(px(12.0)),
        );
    let button = if is_searching {
        button.opacity(0.4)
    } else {
        button
    };
    div().child(
        button
            .id("rescan-folders")
            .when(!is_searching, |button| {
                button
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_background))
                    .on_click(cx.listener(|this, _, _, cx| this.rescan_folders(cx)))
            })
            .tooltip(|window, cx| Tooltip::new(RESCAN_TOOLTIP).build(window, cx))
            .test_support(),
    )
}

/// The added folders and their subfolders, scrolling when taller than the
/// room left.
fn folder_tree(
    app: &EuphoriaApp,
    palette: &Palette,
    cx: &mut Context<'_, EuphoriaApp>,
) -> AnyElement {
    if app.folder_rows.is_empty() {
        return div()
            .flex_1()
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_color(palette.text_tertiary)
                    .child("No folders yet"),
            )
            .into_any_element();
    }
    div()
        .id("folder-tree")
        .relative()
        .flex_1()
        .min_h_0()
        .track_focus(&app.tree_focus)
        .on_key_down(cx.listener(|this, event, _, cx| this.tree_key_down(event, cx)))
        .child(
            uniform_list(
                "folders",
                app.folder_rows.len(),
                cx.processor(
                    |this: &mut EuphoriaApp, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|row_index| folder_row(this, row_index, cx))
                            .collect::<Vec<_>>()
                    },
                ),
            )
            .track_scroll(&app.folder_scroll)
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(Scrollbar::width())
                .child(Scrollbar::vertical(&app.folder_scroll).viewport_from_layout()),
        )
        .test_support()
        .into_any_element()
}

/// The element id of the row of the folder at `node_index` in the tree.
pub(crate) fn folder_row_id(node_index: usize) -> ElementId {
    ("folder", node_index).into()
}

/// The element id of the disclosure triangle of the folder at `node_index`.
pub(crate) fn disclosure_id(node_index: usize) -> ElementId {
    ("disclosure", node_index).into()
}

/// The folder listed at `row_index`: a disclosure triangle when it holds
/// folders, its name, and how many tracks are in it and below it.
fn folder_row(
    app: &EuphoriaApp,
    row_index: usize,
    cx: &mut Context<'_, EuphoriaApp>,
) -> Option<AnyElement> {
    let palette = app.theme.palette;
    let node_index = *app.folder_rows.get(row_index)?;
    let node = app.folder_tree.node(node_index)?;
    let is_current = app.folder.as_ref() == Some(&node.path) && !app.set_builder.is_open;
    let is_expanded = app.expanded_folders.contains(&node.path);
    let hover_background = palette.raised;
    let full_path: SharedString = node.path.to_string_lossy().into_owned().into();
    let shown_path = node.path.clone();
    let toggled_path = node.path.clone();
    let rescanned_path = node.path.clone();
    let app_handle = cx.entity().downgrade();

    let disclosure = if node.children.is_empty() {
        div()
            .w(px(DISCLOSURE_WIDTH))
            .flex_shrink_0()
            .into_any_element()
    } else {
        div()
            .id(disclosure_id(node_index))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(DISCLOSURE_WIDTH))
            .rounded(RADIUS_SMALL)
            .text_color(palette.text_tertiary)
            .hover(move |style| style.bg(hover_background))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_folder(toggled_path.clone(), cx);
            }))
            .child(
                Icon::new(if is_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12.0)),
            )
            .test_support()
            .into_any_element()
    };

    Some(
        row_after(
            Some(disclosure),
            node.name.clone(),
            Some(count_badge(
                ("folder-count", node_index),
                RowCount::Settled(node.track_count),
                &palette,
            )),
            is_current,
            &palette,
        )
        .id(folder_row_id(node_index))
        .w_full()
        .gap(GAP_TIGHT)
        .pl(px(2.0 + INDENT_PER_LEVEL * node.depth as f32))
        .cursor_pointer()
        .when(!is_current, |row| {
            row.hover(move |style| style.bg(hover_background.opacity(0.6)))
        })
        .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.tree_focus.focus(window, cx);
            this.show_folder(shown_path.clone(), cx);
        }))
        .test_support()
        .context_menu(move |menu, _, _| {
            let app_handle = app_handle.clone();
            let rescanned_path = rescanned_path.clone();
            menu.item(
                PopupMenuItem::new(RESCAN_FOLDER_ITEM).on_click(move |_, _, cx| {
                    app_handle
                        .update(cx, |this, cx| {
                            this.rescan_folder(rescanned_path.clone(), cx)
                        })
                        .ok();
                }),
            )
        })
        .into_any_element(),
    )
}

/// What the count of a still moving number says when pointed at.
pub(crate) const STILL_COUNTING: &str = "Still counting while analysis runs";

/// The number at the end of a sidebar row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowCount {
    /// A number that is final.
    Settled(usize),
    /// A number that analysis is still moving, shown dimmer.
    Settling(usize),
}

impl RowCount {
    pub(crate) fn when_settling(count: usize, is_analyzing: bool) -> Self {
        if is_analyzing {
            RowCount::Settling(count)
        } else {
            RowCount::Settled(count)
        }
    }

    pub(crate) fn value(self) -> usize {
        match self {
            RowCount::Settled(count) | RowCount::Settling(count) => count,
        }
    }

    pub(crate) fn is_settling(self) -> bool {
        matches!(self, RowCount::Settling(_))
    }

    /// The number as the row shows it: exact below 1,000, then "2.2k".
    pub(crate) fn text(self) -> String {
        format::compact_count(self.value())
    }

    /// What the number says when pointed at: the exact count once the row
    /// shortens it, and that it is still moving while analysis runs.
    pub(crate) fn tooltip(self) -> Option<String> {
        let count = self.value();
        let is_shortened = count >= 1_000;
        let exact = format!(
            "{} {}",
            format::count(count),
            if count == 1 { "track" } else { "tracks" }
        );
        match (self.is_settling(), is_shortened) {
            (false, false) => None,
            (false, true) => Some(exact),
            (true, false) => Some(STILL_COUNTING.to_string()),
            (true, true) => Some(format!("{exact} so far. {STILL_COUNTING}")),
        }
    }
}

/// The count at the end of a sidebar row. It never shrinks, so the label
/// beside it truncates instead.
pub(crate) fn count_badge(
    id: impl Into<ElementId>,
    count: RowCount,
    palette: &Palette,
) -> AnyElement {
    let tooltip = count.tooltip().map(SharedString::from);
    div()
        .id(id.into())
        .flex_shrink_0()
        .whitespace_nowrap()
        .font_weight(FontWeight::NORMAL)
        .text_color(if count.is_settling() {
            palette.text_tertiary.opacity(0.55)
        } else {
            palette.text_tertiary
        })
        .when_some(tooltip, |badge, text| {
            badge.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        })
        .child(count.text())
        .test_support()
        .into_any_element()
}

/// The count on the Needs review row, tentative while analysis runs.
pub(crate) fn needs_review_count(app: &EuphoriaApp) -> RowCount {
    RowCount::when_settling(
        app.sidebar_counts().needs_review,
        app.session.progress().is_active(),
    )
}

/// The count on the Favorites row, tentative while analysis runs.
pub(crate) fn favorites_count(app: &EuphoriaApp) -> RowCount {
    RowCount::when_settling(
        app.session.favorites().tracks().len(),
        app.session.progress().is_active(),
    )
}

pub(crate) fn row(
    label: impl Into<SharedString>,
    count: Option<AnyElement>,
    is_current: bool,
    palette: &Palette,
) -> Div {
    row_after(None, label, count, is_current, palette)
}

/// A row with `leading` before its label.
fn row_after(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    count: Option<AnyElement>,
    is_current: bool,
    palette: &Palette,
) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(GAP_SMALL)
        .h(px(ROW_HEIGHT))
        .px(px(8.0))
        .rounded(RADIUS_MEDIUM)
        .map(|row| {
            if is_current {
                row.bg(palette.raised)
                    .text_color(palette.text)
                    .font_weight(FontWeight::MEDIUM)
            } else {
                row.text_color(palette.text_secondary)
            }
        })
        .children(leading)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .children(count)
}

/// The sidebar with `width` of it on show. It keeps its full width inside
/// and slides, so the text leaves with it instead of wrapping.
pub(crate) fn sliding(app: &EuphoriaApp, width: f32, cx: &mut Context<'_, EuphoriaApp>) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .overflow_hidden()
        .w(px(width))
        .child(render(app, cx).ml(px(width - SIDEBAR_WIDTH)))
}
