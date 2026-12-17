//! The versions a plan can be put back to, and the view that shows them.
//!
//! The store lives beside the settings rather than beside the user's plans,
//! for the same reason the recovery snapshots do: a folder of versions turning
//! up next to somebody's documents is a surprise, and a plan sent to someone
//! else should not carry twenty copies of itself.
//!
//! Named by a digest of where the plan lives, because a file name is not
//! unique and a full path is not a file name. A plan that has never been saved
//! has nowhere to key off, so its versions are kept for the session and no
//! longer; the view says so rather than letting somebody count on them.
//!
//! PORT: from dioxus-ref/src/versions.rs

use std::path::{Path, PathBuf};

use gpui::{
    App, Context, Div, FontWeight, ScrollHandle, SharedString, Window, div, prelude::*, px,
};

use aop_core::compare::summarise;
use aop_core::versions::{KEEP, Versions};

use crate::controls::{Button, Scrollbar};
use crate::state::{CheckOutcome, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// Where the versions live.
fn directory() -> Option<PathBuf> {
    crate::settings::config_root().map(|dir| dir.join("versions"))
}

/// The file one plan's versions are kept in.
fn file_for(plan: &Path) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(plan.to_string_lossy().as_bytes());
    let name = crate::cloud::tokens::to_hex(&digest);
    Some(directory()?.join(format!("{name}.json")))
}

/// Read what is kept for this plan.
///
/// A store that will not parse is treated as no store rather than as an error.
/// It is a convenience built on top of the plan, and refusing to open a file
/// because its version history is unreadable would be a poor trade.
pub fn read(plan: Option<&Path>) -> Versions {
    let Some(path) = plan.and_then(file_for) else {
        return Versions::new();
    };
    alterion_fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Write what is kept for this plan.
///
/// Quiet on failure. This runs whenever a version is taken, which includes the
/// moment just before a rebase, and a dialog about an unwritable directory in
/// the middle of that would interrupt the thing it exists to protect.
pub fn write(plan: Option<&Path>, versions: &Versions) {
    let Some(path) = plan.and_then(file_for) else {
        return;
    };
    if let Some(parent) = path.parent()
        && alterion_fs::create_dir_all(parent).is_err()
    {
        return;
    }
    if let Ok(text) = serde_json::to_string(versions) {
        let _ = alterion_fs::write(path, text);
    }
}

// ------------------------------------------------------------------- the view

/// Where this plan has been, and where it is.
///
/// Two halves of one question: the versions it can be put back to, and what
/// the server says about the copy on screen. Somebody asking "is this the
/// current plan?" is asking both at once.
///
/// A panel beside the plan rather than a view instead of it. Every question it
/// answers is asked *about what is on screen*: whether this copy is current,
/// what somebody else changed, which version to go back to. A view would take
/// the thing being asked about off the screen to answer.
pub struct HistoryAndSync {
    shared: Shared,
    scroll: ScrollHandle,
}

impl HistoryAndSync {
    pub fn new(shared: &Shared, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { shared: shared.clone(), scroll: ScrollHandle::new() }
    }

    /// `.sync-panel`: one half of the panel, in its own box.
    fn section(heading: &'static str, cx: &App) -> Div {
        let c = cx.colours();
        div()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(14.0))
            .bg(c.surface_3)
            .border_1()
            .border_color(c.line)
            .rounded(px(6.0))
            .child(
                div()
                    .mb(px(12.0))
                    .pb(px(7.0))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.ink)
                    .child(heading),
            )
    }

    /// `.sync-row`: what is being said, and what the answer is.
    fn row(key: &'static str, value: impl IntoElement, last: bool, cx: &App) -> Div {
        let c = cx.colours();
        div()
            .flex()
            .items_baseline()
            .gap(px(12.0))
            .py(px(5.0))
            .when(!last, |r| r.border_b_1().border_color(c.line_soft))
            .text_size(px(12.0))
            .child(div().w(px(168.0)).flex_none().text_color(c.ink_soft).child(key))
            .child(div().flex_1().min_w_0().line_height(px(18.6)).child(value))
    }

    fn note(text: impl Into<SharedString>, cx: &App) -> Div {
        let c = cx.colours();
        div()
            .mt(px(12.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_1()
            .border_color(c.accent_line)
            .bg(c.accent_dim)
            .rounded(px(6.0))
            .text_size(px(11.5))
            .text_color(c.ink)
            .child(text.into())
    }

    fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .mt(px(10.0))
            .text_size(px(11.0))
            .line_height(px(16.5))
            .text_color(cx.colours().ink_soft)
            .child(text.into())
    }

    fn standing(&self, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let (server, link, checked, waiting, unsent, message, peers, live, blocked) = {
            let s = state.read(cx);
            (
                s.collaborate_server.clone(),
                s.link.clone(),
                s.checked.clone(),
                s.working,
                s.project.history.unsent().len(),
                s.cloud_message.clone(),
                // Named rather than counted. "2 other people" says nothing
                // about whether the person whose row keeps moving is the one
                // you were expecting.
                s.peers
                    .iter()
                    .map(|peer| match peer.name.trim() {
                        "" => "Someone".to_string(),
                        name => name.to_string(),
                    })
                    .collect::<Vec<String>>(),
                s.live.is_some(),
                s.sync_blocked(),
            )
        };
        let text = |colour: gpui::Hsla, words: String| div().text_color(colour).child(words);

        let mut panel = Self::section("Sync", cx);
        panel = match &link {
            Some(link) => panel
                .child(Self::row("On the server", text(c.ink, server), false, cx))
                .child(Self::row(
                    "As plan",
                    div()
                        .font_family(cx.theme().mono.clone())
                        .text_size(px(11.0))
                        .text_color(c.accent)
                        .child(link.project.clone()),
                    false,
                    cx,
                ))
                .child(Self::row(
                    "Read up to",
                    text(c.ink, format!("change {} on the server", link.cursor)),
                    false,
                    cx,
                )),
            None => panel.child(Self::row(
                "On the server",
                text(c.ink, "No. This plan is on this machine only, so nothing here is shared.".into()),
                false,
                cx,
            )),
        };

        panel = panel.child(Self::row(
            "Waiting to go",
            text(
                c.ink,
                match unsent {
                    0 => "Nothing. Every change here has been sent.".to_string(),
                    1 => "1 change.".to_string(),
                    many => format!("{many} changes."),
                },
            ),
            false,
            cx,
        ));

        // The distinction the whole panel turns on: what the server was
        // asked, and when. A tick that means "nothing has happened here since
        // I last pushed" is a different claim and is not made.
        let checked_value = match &checked {
            None => text(
                c.warn,
                "Not checked. Nothing here has asked the server, so whether this is the latest version is not known."
                    .into(),
            ),
            Some(checked) => {
                let when = checked.at.format("%Y-%m-%d %H:%M").to_string();
                match &checked.outcome {
                    CheckOutcome::Current => text(
                        c.accent_bright,
                        format!("The server agreed this is the latest version, asked at {when}."),
                    ),
                    CheckOutcome::Behind { by } => text(
                        c.warn,
                        format!("The server has {by} change(s) this copy has not read, as of {when}."),
                    ),
                    CheckOutcome::Failed(why) => {
                        text(c.danger, format!("The check could not be made at {when}. {why}"))
                    }
                }
            }
        };
        panel = panel.child(Self::row("Checked with the server", checked_value, !live, cx));

        if live {
            panel = panel.child(Self::row(
                "Live editing",
                text(
                    c.accent_bright,
                    match peers.len() {
                        0 => "On. Nobody else has this plan open.".to_string(),
                        _ => format!("On. Also here: {}.", peers.join(", ")),
                    },
                ),
                true,
                cx,
            ));
        }

        if let Some(waiting) = waiting {
            panel = panel.child(Self::note(waiting.waiting(), cx));
        } else if let Some(message) = message {
            panel = panel.child(Self::note(message, cx));
        }

        let actions = div().flex().flex_wrap().items_center().gap(px(10.0)).mt(px(12.0));
        let sync = state.clone();
        let pull = state.clone();
        let check = state.clone();
        panel.child(match blocked {
            Some(why) => actions.child(Button::new("sync-now", "Sync now").disabled(true)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.0))
                    .line_height(px(16.5))
                    .text_color(c.ink_soft)
                    .child(why),
            ),
            None => actions
                .child(
                    Button::new("sync-now", "Sync now")
                        .primary()
                        .on_click(move |_, _, cx| crate::collaborate::sync(&sync, cx)),
                )
                // Asking to see what is there, which is not the same as
                // offering what is here. The preview it opens is the one a
                // refused push opens, and so is the rebase behind it.
                .child(
                    Button::new("sync-pull", "Pull changes")
                        .on_click(move |_, _, cx| crate::collaborate::pull(&pull, cx)),
                )
                .child(
                    Button::new("sync-check", "Check with the server")
                        .on_click(move |_, _, cx| crate::collaborate::check(&check, cx)),
                ),
        })
    }

    fn history(&self, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let (rows, dropped, selected, kept_only_for_now, difference) = {
            let s = state.read(cx);
            let rows: Vec<(usize, String, String, String, &'static str, &'static str)> = s
                .versions
                .all()
                .iter()
                .enumerate()
                .map(|(index, snapshot)| {
                    (
                        index,
                        snapshot.at.format("%Y-%m-%d").to_string(),
                        snapshot.at.format("%H:%M").to_string(),
                        snapshot.author.clone(),
                        snapshot.taken.label(),
                        snapshot.taken.describe(),
                    )
                })
                .collect();
            // Worked out here rather than in the row, so the whole plan is
            // compared once per render instead of once per version on screen.
            let difference = s.version_selected.map(|index| {
                (
                    summarise(&s.versions.changed_after(index, &s.project)).sentence(),
                    s.versions.compared_with(index),
                )
            });
            (rows, s.versions.dropped(), s.version_selected, s.file_path.is_none(), difference)
        };

        let mut panel = Self::section("History", cx).child(Self::hint(
            "A version is kept every time this plan is saved, and again just before other people's changes are brought in. The second one is the point: a sync is the only moment your own work is replayed on top of somebody else's, so there is always something to come back to.",
            cx,
        ).mt(px(0.0)));

        if kept_only_for_now {
            panel = panel.child(Self::note(
                "This plan has never been saved to a file, so its versions are kept only while it is open. Save it and they will be kept between runs.",
                cx,
            ));
        }

        if rows.is_empty() {
            return panel.child(Self::hint("No versions yet. Saving this plan takes the first one.", cx));
        }

        // `.assign-table`: bordered cells under a header row.
        let cell = move |d: Div| d.px(px(7.0)).py(px(4.0)).border_1().border_color(c.grid_line);
        let header = move |text: &'static str, width: Option<f32>| {
            cell(div())
                .bg(c.grid_header)
                .text_color(c.ink_soft)
                .map(|d| match width {
                    Some(w) => d.w(px(w)).flex_none(),
                    None => d.flex_1().min_w_0(),
                })
                .child(text)
        };
        let table = div()
            .mt(px(12.0))
            .text_size(px(12.0))
            .child(
                div()
                    .flex()
                    .child(header("Date", Some(108.0)))
                    .child(header("Time", Some(64.0)))
                    .child(header("Who", Some(132.0)))
                    .child(header("Why it was kept", None)),
            )
            // Newest first, which is the order somebody looking for "the one
            // before this went wrong" reads in.
            .children(rows.into_iter().rev().map(|(index, date, time, author, label, describe)| {
                let on = selected == Some(index);
                let pick = state.clone();
                let bg = if on { c.selection } else { gpui::transparent_black() };
                div()
                    .id(("version", index))
                    .flex()
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, _, cx| {
                        pick.edit(cx, |s| {
                            s.version_selected =
                                if s.version_selected == Some(index) { None } else { Some(index) };
                        })
                    })
                    .child(cell(div()).bg(bg).w(px(108.0)).flex_none().child(date))
                    .child(cell(div()).bg(bg).w(px(64.0)).flex_none().child(time))
                    .child(
                        cell(div())
                            .bg(bg)
                            .w(px(132.0))
                            .flex_none()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(author),
                    )
                    .child(
                        cell(div())
                            .bg(bg)
                            .flex_1()
                            .min_w_0()
                            .child(
                                // A column, not a wrapping row: a wrapped row moves a long
                                // description to its own line but never narrows it, so it ran
                                // out of the cell. In a column each line wraps at the cell.
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w_0()
                                    .child(div().min_w_0().text_color(c.ink).child(label))
                                    .child(div().min_w_0().text_size(px(11.0)).text_color(c.ink_faint).child(describe)),
                            ),
                    )
            }));

        let restore = state.clone();
        panel
            .child(table)
            .when(dropped > 0, |p| {
                p.child(Self::hint(
                    format!(
                        "{dropped} older version(s) have been dropped. A version is a whole copy of the plan, so at most {KEEP} are kept."
                    ),
                    cx,
                ))
            })
            .children(difference.map(|(sentence, against)| {
                div()
                    .mt(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_1()
                    .border_color(c.accent_line)
                    .bg(c.accent_dim)
                    .rounded(px(6.0))
                    .text_size(px(12.0))
                    .line_height(px(18.6))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .mb(px(6.0))
                            .text_color(c.accent_bright)
                            .child(crate::icons::icon("compare", 15.0, cx).text_color(c.accent_bright).flex_none())
                            .child(div().min_w_0().child(format!("Compared with {against}"))),
                    )
                    .child(div().child(sentence))
                    .child(div().mt(px(10.0)).child(
                        Button::new("version-restore", "Go back to this version...").on_click(move |_, _, cx| {
                            restore.edit(cx, |s| {
                                if let Some(index) = s.version_selected {
                                    s.dialog = Some(Dialog::RestoreVersion(index));
                                }
                            })
                        }),
                    ))
            }))
    }
}

impl Render for HistoryAndSync {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let kept = self.shared.state.read(cx).versions.len();
        let close = self.shared.state.clone();
        let standing = self.standing(cx);
        let history = self.history(cx);

        div()
            .id("history-and-sync")
            .absolute()
            .top(px(108.0))
            .right(px(12.0))
            .bottom(px(34.0))
            .w(px(560.0))
            .max_w(gpui::relative(1.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.surface_4)
            .border_1()
            .border_color(c.line)
            .rounded(px(9.0))
            .shadow(cx.theme().shadow())
            .occlude()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .pl(px(14.0))
                    .pr(px(10.0))
                    .py(px(9.0))
                    .bg(c.surface_3)
                    .border_b_1()
                    .border_color(c.line)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight(650.0))
                            .text_color(c.ink)
                            .child("History and Sync"),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .mr(px(10.0))
                            .text_size(px(11.0))
                            .text_color(c.ink_faint)
                            .child(format!("{kept} version(s) kept")),
                    )
                    .child(
                        Button::icon_only("sync-close", "x")
                            .icon_size(13.0)
                            .tooltip("Close")
                            .on_click(move |_, _, cx| close.edit(cx, |s| s.sync_open = false)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .bg(c.surface)
                    .child(
                        div()
                            .id("sync-view")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(standing)
                            .child(history),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .h_full()
                            .child(Scrollbar::vertical("sync-scrollbar", self.scroll.clone())),
                    ),
            )
    }
}
