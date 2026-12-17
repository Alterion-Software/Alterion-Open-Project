//! Share Resources and the Resource Pool menu.
//!
//! Owned by the multi-project work (Package 8 in `docs/MSP-PARITY.md`). The
//! ribbon's Resource Pool menu takes its rows from here, so Update and
//! Refresh Resource Pool can be added without the ribbon changing.
//!
//! The rules (which side wins, what the pool records) are in
//! `aop_core::pool`. This file reads and writes the pool's file around them.
//! The pool is read when it is needed and written straight back, as Project
//! writes a pool it opened read-write for an update; nothing keeps it open.

use std::path::{Path, PathBuf};

use aop_core::pool::{self, Merge};
use gpui::{App, Context, Entity, FocusHandle, SharedString, Subscription, Window, div, prelude::*, px};

use crate::backstage::{Browse, BrowserEvent, FileBrowser};
use crate::controls::{Button, MenuOption};
use crate::extra_dialogs::{frame, labelled, note, take_focus};
use crate::state::{AppState, Dialog, Edit, ViewKind};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

/// The rows of the Resource tab's Resource Pool menu.
pub fn pool_menu() -> Vec<MenuOption> {
    vec![
        MenuOption::new("resource-pool", "Share Resources...", "share"),
        MenuOption::new("sync", "Update Resource Pool", "update"),
        MenuOption::new("sync", "Refresh Resource Pool", "refresh"),
        MenuOption::separator(),
        MenuOption::new("resource-sheet", "Open the resource sheet", "sheet"),
        MenuOption::new("resource-usage", "Open resource usage", "usage"),
    ]
}

/// Act on a row of the Resource Pool menu.
pub fn pick_pool(state: &Entity<AppState>, value: &str, cx: &mut App) {
    match value {
        "share" => state.edit(cx, |s| s.dialog = Some(Dialog::ShareResources)),
        "update" => state.edit(cx, |s| s.update_resource_pool()),
        "refresh" => state.edit(cx, |s| s.refresh_resource_pool()),
        "usage" => state.edit(cx, |s| s.view = ViewKind::ResourceUsage),
        _ => state.edit(cx, |s| s.view = ViewKind::ResourceSheet),
    }
}

/// Read a plan to use as a pool. Only this application's own files can be,
/// because sharing writes the pool back.
fn read_pool(path: &Path) -> Result<aop_core::Project, String> {
    let native = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(aop_core::persist::FILE_EXTENSION));
    if !native {
        return Err(format!(
            "A resource pool has to be a .{} plan, because sharing writes to it. Save {} in that format first.",
            aop_core::persist::FILE_EXTENSION,
            name_of(path)
        ));
    }
    aop_core::persist::open(path).map_err(|e| format!("{} could not be opened: {e}", name_of(path)))
}

fn write_pool(path: &Path, plan: &aop_core::Project) -> Result<(), String> {
    aop_core::persist::save(path, plan)
        .map(|_| ())
        .map_err(|e| format!("{} could not be saved: {e}", name_of(path)))
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// What a merge did, in a sentence for the status bar.
fn said(merge: Merge) -> String {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    format!(
        "{} resource{} added here, {} added to the pool, {} conflict{} settled.",
        merge.added_to_sharer,
        plural(merge.added_to_sharer),
        merge.added_to_pool,
        merge.conflicts,
        plural(merge.conflicts)
    )
}

impl AppState {
    /// This plan's file as the pool records it, or why there is none.
    fn sharer_path(&self) -> Result<String, String> {
        self.file_path
            .as_ref()
            .map(|p| p.display().to_string())
            .ok_or_else(|| pool::PoolError::Unsaved.to_string())
    }

    /// Share Resources' OK: `Some((pool, pool_wins))` for "Use resources
    /// from", `None` for "Use own resources". Writes the pool's file, and
    /// changes this plan as one undoable edit.
    pub fn share_resources(&mut self, choice: Option<(PathBuf, bool)>) -> Result<(), String> {
        let me = self.sharer_path();
        match choice {
            None => {
                let Some(link) = pool::pool_of(&self.project).cloned() else { return Ok(()) };
                // The pool is tidied when it can be reached. A pool that has
                // gone missing still lets the plan go back to its own
                // resources; its stale entry is the pool's to lose.
                let path = PathBuf::from(&link.path);
                let mut held = read_pool(&path).ok();
                self.checkpoint_unscripted();
                pool::stop_sharing(&mut self.project, me.as_deref().unwrap_or(""), held.as_mut());
                if let Some(held) = &held {
                    write_pool(&path, held)?;
                }
                self.dirty = true;
                self.status = "This plan uses its own resources again.".to_string();
                Ok(())
            }
            Some((path, pool_wins)) => {
                let me = me?;
                let mut held = read_pool(&path)?;
                // Worked out on a copy first, so a refusal (a pool that
                // shares another pool, a plan that is a pool) leaves nothing
                // half done and no empty step on the undo list.
                let mut sharer = self.project.clone();
                let merge = pool::share(&mut sharer, &me, &mut held, &path.display().to_string(), pool_wins)
                    .map_err(|e| e.to_string())?;
                write_pool(&path, &held)?;
                self.checkpoint_unscripted();
                self.project = sharer;
                self.reschedule();
                self.dirty = true;
                self.status = format!("Sharing the resources of {}. {}", name_of(&path), said(merge));
                Ok(())
            }
        }
    }

    /// Update Resource Pool: write this plan's assignments, and its resource
    /// details when it takes precedence, into the pool.
    pub fn update_resource_pool(&mut self) {
        let outcome = (|| {
            let link = pool::pool_of(&self.project).cloned().ok_or_else(|| pool::PoolError::NotSharing.to_string())?;
            let me = self.sharer_path()?;
            let path = PathBuf::from(&link.path);
            let mut held = read_pool(&path)?;
            let mut sharer = self.project.clone();
            let merge = pool::update(&mut sharer, &me, &mut held).map_err(|e| e.to_string())?;
            write_pool(&path, &held)?;
            Ok::<_, String>((sharer, merge, path))
        })();
        match outcome {
            Ok((sharer, merge, path)) => {
                if merge.added_to_sharer + merge.conflicts > 0 {
                    self.checkpoint_unscripted();
                    self.project = sharer;
                    self.reschedule();
                    self.dirty = true;
                }
                self.status = format!("Updated {}. {}", name_of(&path), said(merge));
            }
            Err(body) => self.dialog = Some(Dialog::Message { title: "Update Resource Pool".to_string(), body }),
        }
    }

    /// Refresh Resource Pool: bring the pool's resources into this plan
    /// without writing to the pool.
    pub fn refresh_resource_pool(&mut self) {
        let outcome = (|| {
            let link = pool::pool_of(&self.project).cloned().ok_or_else(|| pool::PoolError::NotSharing.to_string())?;
            let path = PathBuf::from(&link.path);
            let held = read_pool(&path)?;
            let mut sharer = self.project.clone();
            let merge = pool::refresh(&mut sharer, &held).map_err(|e| e.to_string())?;
            Ok::<_, String>((sharer, merge, path))
        })();
        match outcome {
            Ok((sharer, merge, path)) => {
                if merge.added_to_sharer + merge.conflicts > 0 {
                    self.checkpoint_unscripted();
                    self.project = sharer;
                    self.reschedule();
                    self.dirty = true;
                }
                self.status = format!("Refreshed from {}. {}", name_of(&path), said(merge));
            }
            Err(body) => self.dialog = Some(Dialog::Message { title: "Refresh Resource Pool".to_string(), body }),
        }
    }

    /// The pool's Break Link: stop counting a sharer's assignments here.
    pub fn break_sharer_link(&mut self, sharer: &str) {
        let mut next = self.project.clone();
        if pool::forget(&mut next, sharer) {
            self.checkpoint_unscripted();
            self.project = next;
            self.dirty = true;
            self.status = format!("{} no longer shares this plan's resources.", name_of(Path::new(sharer)));
        }
    }
}

/// A radio button: a round mark and a label, one choice of several.
fn radio(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    pick: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let c = *cx.colours();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .py(px(3.0))
        .cursor_pointer()
        .on_click(move |_, window, cx| pick(window, cx))
        .child(
            div()
                .size(px(12.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if on { c.accent } else { c.ink_faint })
                .when(on, |d| d.child(div().size(px(6.0)).rounded_full().bg(c.accent))),
        )
        .child(div().min_w_0().text_size(px(text::BODY)).child(label.into()))
}

/// Share Resources, laid out as Project lays it out: where this plan's
/// resources come from, and which side wins a conflict. In a pool it lists
/// the plans sharing it instead, with Break Link, and the overallocations
/// only the pool can see.
pub struct ShareResourcesDialog {
    shared: Shared,
    focus: FocusHandle,
    use_pool: bool,
    pool_wins: bool,
    picked: Option<PathBuf>,
    trouble: Option<String>,
    browser: Entity<FileBrowser>,
    _picked: Subscription,
}

impl ShareResourcesDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let current = pool::pool_of(&shared.state.read(cx).project).cloned();
        let accept = Some(vec![aop_core::persist::FILE_EXTENSION.to_string()]);
        let browser = cx.new(|cx| FileBrowser::new(shared, Browse::Pick, accept, window, cx));
        let picked = cx.subscribe(&browser, |this: &mut Self, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            this.picked = Some(path.clone());
            this.use_pool = true;
            this.trouble = None;
            cx.notify();
        });
        Self {
            shared: shared.clone(),
            focus,
            use_pool: current.is_some(),
            // Project starts the choice on "Pool takes precedence".
            pool_wins: current.as_ref().is_none_or(|link| link.pool_wins),
            picked: current.map(|link| PathBuf::from(link.path)),
            trouble: None,
            browser,
            _picked: picked,
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let choice = match (self.use_pool, &self.picked) {
            (false, _) => None,
            (true, Some(path)) => Some((path.clone(), self.pool_wins)),
            (true, None) => {
                self.trouble = Some("Pick the pool's file first.".to_string());
                cx.notify();
                return;
            }
        };
        match self.shared.state.edit(cx, |s| s.share_resources(choice)) {
            Ok(()) => self.shared.state.edit(cx, |s| s.dialog = None),
            Err(trouble) => {
                self.trouble = Some(trouble);
                cx.notify();
            }
        }
    }

    /// The pool's own view of the dialog.
    fn pool_body(&self, cx: &mut Context<Self>) -> gpui::Div {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let (sharers, overbooked) = {
            let project = &state.read(cx).project;
            let sharers: Vec<(String, usize)> =
                pool::sharers_of(project).iter().map(|s| (s.path.clone(), s.bookings.len())).collect();
            (sharers, pool::overbooked(project))
        };
        let mut body = div().child(note("This plan is a resource pool. These plans share its resources:", false, cx));
        for (index, (path, count)) in sharers.into_iter().enumerate() {
            let breaking = state.clone();
            let target = path.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(3.0))
                    .child(div().flex_1().min_w_0().child(path))
                    .child(div().text_color(c.ink_soft).child(format!("{count} assignment{}", if count == 1 { "" } else { "s" })))
                    .child(
                        Button::new(("pool-break", index), "Break Link")
                            .on_click(move |_, _, cx| breaking.edit(cx, |s| s.break_sharer_link(&target))),
                    ),
            );
        }
        if overbooked.is_empty() {
            body.child(note("No resource is booked past its maximum across these plans.", false, cx))
        } else {
            body.children(overbooked.into_iter().map(|o| {
                note(
                    format!(
                        "{} is booked at {:.0}% across {} plan{} from {}, against a maximum of {:.0}%.",
                        o.resource,
                        o.units * 100.0,
                        o.plans,
                        if o.plans == 1 { "" } else { "s" },
                        o.from.format("%Y-%m-%d %H:%M"),
                        o.max_units * 100.0
                    ),
                    true,
                    cx,
                )
            }))
        }
    }
}

impl Render for ShareResourcesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let closing = state.clone();
        if !pool::sharers_of(&state.read(cx).project).is_empty() {
            let body = self.pool_body(cx);
            let foot = vec![Button::new("dlg-close", "Close")
                .primary()
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element()];
            return frame("Share Resources", 560.0, &self.focus, body, foot, &state, cx);
        }

        let name = state.read(cx).project.name.clone();
        let this = cx.entity();
        let own = this.clone();
        let from = this.clone();
        let pool_first = this.clone();
        let sharer_first = this.clone();
        let picked = self
            .picked
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Pick the pool's file below.".to_string());

        let mut body = div()
            .child(div().text_size(px(text::BODY)).child(format!("Resources for {name}")))
            .child(radio("pool-own", "Use own resources", !self.use_pool, move |_, cx| {
                own.update(cx, |d, cx| {
                    d.use_pool = false;
                    cx.notify();
                })
            }, cx))
            .child(radio("pool-use", "Use resources from", self.use_pool, move |_, cx| {
                from.update(cx, |d, cx| {
                    d.use_pool = true;
                    cx.notify();
                })
            }, cx));
        if self.use_pool {
            body = body
                .child(labelled("From", 60.0, picked, cx))
                .child(div().h(px(260.0)).child(self.browser.clone()))
                .child(div().mt(px(8.0)).text_size(px(text::BODY)).child("On conflict with calendar or resource information"))
                .child(radio("pool-wins", "Pool takes precedence", self.pool_wins, move |_, cx| {
                    pool_first.update(cx, |d, cx| {
                        d.pool_wins = true;
                        cx.notify();
                    })
                }, cx))
                .child(radio("sharer-wins", "Sharer takes precedence", !self.pool_wins, move |_, cx| {
                    sharer_first.update(cx, |d, cx| {
                        d.pool_wins = false;
                        cx.notify();
                    })
                }, cx));
        }
        if let Some(trouble) = &self.trouble {
            body = body.child(note(trouble.clone(), true, cx));
        }

        let applying = this.clone();
        let foot = vec![
            Button::new("dlg-cancel", "Cancel")
                .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
                .into_any_element(),
            Button::new("dlg-ok", "OK")
                .primary()
                .on_click(move |_, _, cx| applying.update(cx, |d, cx| d.apply(cx)))
                .into_any_element(),
        ];
        frame("Share Resources", 640.0, &self.focus, body, foot, &state, cx)
    }
}
