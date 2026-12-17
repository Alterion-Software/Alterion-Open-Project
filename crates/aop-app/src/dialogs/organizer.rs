//! The Organizer: copying views, tables, filters, groups, calendars,
//! reports, macros and fields between plans.
//!
//! Owned by the multi-project work (Package 8 in `docs/MSP-PARITY.md`).
//!
//! Laid out as Project lays it out: a tab per kind, this plan's list on the
//! left and the other side's on the right, Copy between them, Rename and
//! Delete. The other side starts on the global template, Project's
//! Global.MPT, which here is `Global.aprj` in the settings folder; any other
//! plan can be picked instead. Changes to this plan are undoable edits;
//! changes to the other side are saved to its file at once, since nothing
//! else has it open to save later.

use std::path::PathBuf;

use aop_core::organizer::{Copied, OrganizerItem};
use aop_core::Project;
use gpui::{Context, Entity, FocusHandle, Subscription, Window, div, prelude::*, px};

use crate::backstage::{Browse, BrowserEvent, FileBrowser};
use crate::controls::{Button, TextInput};
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::Edit;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// The global template's file, when there is a settings folder to keep it in.
fn global_path() -> Option<PathBuf> {
    crate::settings::config_root().map(|root| root.join(format!("Global.{}", aop_core::persist::FILE_EXTENSION)))
}

/// The plan on the right-hand side.
struct Other {
    label: String,
    /// Where changes are saved. `None` when it cannot be written: a file in
    /// another format, or no settings folder for the global template.
    path: Option<PathBuf>,
    plan: Project,
}

impl Other {
    /// The global template, empty until something is copied into it.
    fn global() -> Self {
        let path = global_path();
        let plan = path
            .as_ref()
            .filter(|p| alterion_fs::path_exists(&p))
            .and_then(|p| aop_core::persist::open(p).ok())
            .unwrap_or_else(|| {
                let mut blank = Project::default();
                blank.tasks.clear();
                blank
            });
        Self { label: "Global template".to_string(), path, plan }
    }

    fn file(path: PathBuf) -> Result<Self, String> {
        let plan = aop_core::persist::open_any(&path)?;
        let native = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(aop_core::persist::FILE_EXTENSION));
        let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Self { label, path: native.then_some(path), plan })
    }

    fn save(&self) -> Result<(), String> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| format!("{} is not a plan this application can save, so it can only be copied from.", self.label))?;
        aop_core::persist::save(path, &self.plan).map(|_| ()).map_err(|e| format!("{} could not be saved: {e}", self.label))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Here,
    There,
}

/// What the dialog is waiting for the planner to confirm or type.
enum Pending {
    /// Copying onto a name the target already uses replaces it, so Project
    /// asks first.
    Replace { from: Side, name: String },
    Rename { side: Side, name: String },
}

pub struct OrganizerDialog {
    shared: Shared,
    focus: FocusHandle,
    tab: OrganizerItem,
    other: Other,
    selected: Option<(Side, String)>,
    pending: Option<Pending>,
    rename: Entity<TextInput>,
    choosing: bool,
    browser: Entity<FileBrowser>,
    message: Option<(String, bool)>,
    _picked: Subscription,
}

impl OrganizerDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        let browser = cx.new(|cx| FileBrowser::new(shared, Browse::Pick, None, window, cx));
        let picked = cx.subscribe(&browser, |this: &mut Self, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            match Other::file(path.clone()) {
                Ok(other) => {
                    this.other = other;
                    this.choosing = false;
                    this.selected = None;
                    this.pending = None;
                    this.message = None;
                }
                Err(trouble) => this.message = Some((trouble, true)),
            }
            cx.notify();
        });
        Self {
            shared: shared.clone(),
            focus,
            tab: OrganizerItem::Views,
            other: Other::global(),
            selected: None,
            pending: None,
            rename: cx.new(|cx| TextInput::new("New name", cx)),
            choosing: false,
            browser,
            message: None,
            _picked: picked,
        }
    }

    fn say(&mut self, text: impl Into<String>, warn: bool) {
        self.message = Some((text.into(), warn));
    }

    /// Change one side with `change`, which works on a copy: this plan as an
    /// undoable edit, the other side saved to its file. Nothing changes when
    /// `change` refuses.
    fn change(
        &mut self,
        side: Side,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Project, &Project) -> Result<String, String>,
    ) {
        let outcome = match side {
            Side::Here => {
                let mut plan = self.shared.state.read(cx).project.clone();
                let said = change(&mut plan, &self.other.plan);
                if said.is_ok() {
                    let calendars = self.tab == OrganizerItem::Calendars;
                    self.shared.state.edit(cx, |s| {
                        s.checkpoint_unscripted();
                        s.project = plan;
                        // A calendar's working time moves dates; nothing
                        // else the Organizer copies does.
                        if calendars {
                            s.reschedule();
                        }
                        s.dirty = true;
                    });
                }
                said
            }
            Side::There => {
                let here = self.shared.state.read(cx).project.clone();
                let mut plan = self.other.plan.clone();
                change(&mut plan, &here).and_then(|said| {
                    let before = std::mem::replace(&mut self.other.plan, plan);
                    match self.other.save() {
                        Ok(()) => Ok(said),
                        Err(trouble) => {
                            self.other.plan = before;
                            Err(trouble)
                        }
                    }
                })
            }
        };
        match outcome {
            Ok(said) => self.say(said, false),
            Err(trouble) => self.say(trouble, true),
        }
        cx.notify();
    }

    fn copy(&mut self, from: Side, replace_ok: bool, cx: &mut Context<Self>) {
        let Some((side, name)) = self.selected.clone().filter(|(side, _)| *side == from) else {
            self.say("Pick something in the list to copy from first.", true);
            cx.notify();
            return;
        };
        let to = if side == Side::Here { Side::There } else { Side::Here };
        let target_has = match to {
            Side::Here => self.tab.contains(&self.shared.state.read(cx).project, &name),
            Side::There => self.tab.contains(&self.other.plan, &name),
        };
        if target_has && !replace_ok {
            self.pending = Some(Pending::Replace { from, name });
            cx.notify();
            return;
        }
        self.pending = None;
        let tab = self.tab;
        self.change(to, cx, move |target, source| {
            tab.copy(source, target, &name).map_err(|e| e.to_string()).map(|done| match done {
                Copied::Added => format!("Copied {name}."),
                Copied::Replaced => format!("Replaced {name}."),
            })
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some((side, name)) = self.selected.clone() else { return };
        let tab = self.tab;
        self.change(side, cx, move |plan, _| {
            tab.delete(plan, &name).map_err(|e| e.to_string()).map(|()| format!("Deleted {name}."))
        });
        self.selected = None;
    }

    fn start_rename(&mut self, cx: &mut Context<Self>) {
        let Some((side, name)) = self.selected.clone() else { return };
        self.rename.update(cx, |input, cx| {
            input.set_text(name.clone(), cx);
            input.select_everything(cx);
        });
        self.pending = Some(Pending::Rename { side, name });
        cx.notify();
    }

    fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let Some(Pending::Rename { side, name }) = self.pending.take() else { return };
        let new = self.rename.read(cx).text().trim().to_string();
        let tab = self.tab;
        let renamed = new.clone();
        self.change(side, cx, move |plan, _| {
            tab.rename(plan, &name, &new).map_err(|e| e.to_string()).map(|()| format!("Renamed {name} to {new}."))
        });
        if matches!(&self.message, Some((_, false))) {
            self.selected = Some((side, renamed));
        }
    }

    /// One side's list of names, each selectable.
    fn list(&self, side: Side, title: String, names: Vec<String>, cx: &mut Context<Self>) -> gpui::Div {
        let c = *cx.colours();
        let this = cx.entity();
        let rows = names.into_iter().enumerate().map(|(index, name)| {
            let on = self.selected.as_ref().is_some_and(|(s, n)| *s == side && *n == name);
            let this = this.clone();
            let picked = name.clone();
            div()
                .id((if side == Side::Here { "org-here" } else { "org-there" }, index))
                .px(px(8.0))
                .py(px(3.0))
                .cursor_pointer()
                .when(on, |d| d.bg(c.selection))
                .hover(|d| d.bg(c.hover))
                .on_click(move |_, _, cx| {
                    let picked = picked.clone();
                    this.update(cx, |d, cx| {
                        d.selected = Some((side, picked));
                        d.pending = None;
                        cx.notify();
                    })
                })
                .child(name)
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(div().pb(px(4.0)).text_color(c.ink_soft).child(title))
            .child(
                div()
                    .id(if side == Side::Here { "org-here-list" } else { "org-there-list" })
                    .h(px(220.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.grid_line)
                    .rounded(px(3.0))
                    .children(rows),
            )
    }
}

impl Render for OrganizerDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let this = cx.entity();
        let (here_name, here_names) = {
            let project = &state.read(cx).project;
            (project.name.clone(), self.tab.names(project))
        };
        let there_names = self.tab.names(&self.other.plan);

        let tabs = div().flex().flex_wrap().gap(px(4.0)).children(OrganizerItem::ALL.iter().map(|&item| {
            let this = this.clone();
            Button::new(("org-tab", item as usize), item.label()).selected(item == self.tab).on_click(move |_, _, cx| {
                this.update(cx, |d, cx| {
                    d.tab = item;
                    d.selected = None;
                    d.pending = None;
                    d.message = None;
                    cx.notify();
                })
            })
        }));

        let (to_there, to_here) = (this.clone(), this.clone());
        let middle = div()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .child(Button::new("org-copy-there", "Copy >>").on_click(move |_, _, cx| {
                to_there.update(cx, |d, cx| d.copy(Side::Here, false, cx))
            }))
            .child(Button::new("org-copy-here", "<< Copy").on_click(move |_, _, cx| {
                to_here.update(cx, |d, cx| d.copy(Side::There, false, cx))
            }));

        let lists = div()
            .mt(px(10.0))
            .flex()
            .gap(px(10.0))
            .child(self.list(Side::Here, format!("{} available in {here_name}:", self.tab.label()), here_names, cx))
            .child(middle)
            .child(self.list(Side::There, format!("{} available in {}:", self.tab.label(), self.other.label), there_names, cx));

        let (renaming, deleting, choosing, global) = (this.clone(), this.clone(), this.clone(), this.clone());
        let actions = div()
            .mt(px(8.0))
            .flex()
            .gap(px(6.0))
            .child(Button::new("org-rename", "Rename...").on_click(move |_, _, cx| {
                renaming.update(cx, |d, cx| d.start_rename(cx))
            }))
            .child(Button::new("org-delete", "Delete").danger().on_click(move |_, _, cx| {
                deleting.update(cx, |d, cx| d.delete(cx))
            }))
            .child(div().flex_1())
            .child(Button::new("org-global", "Global template").selected(self.other.label == "Global template").on_click(
                move |_, _, cx| {
                    global.update(cx, |d, cx| {
                        d.other = Other::global();
                        d.selected = None;
                        d.pending = None;
                        cx.notify();
                    })
                },
            ))
            .child(Button::new("org-choose", "Other plan...").on_click(move |_, _, cx| {
                choosing.update(cx, |d, cx| {
                    d.choosing = !d.choosing;
                    cx.notify();
                })
            }));

        let mut body = div().child(tabs).child(lists).child(actions);
        if self.choosing {
            body = body.child(div().mt(px(8.0)).h(px(260.0)).child(self.browser.clone()));
        }
        match &self.pending {
            Some(Pending::Replace { from, name }) => {
                let (from, replacing, keeping) = (*from, this.clone(), this.clone());
                body = body.child(note(format!("{name} is already there. Replace it?"), true, cx)).child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(Button::new("org-replace", "Replace").on_click(move |_, _, cx| {
                            replacing.update(cx, |d, cx| d.copy(from, true, cx))
                        }))
                        .child(Button::new("org-keep", "Keep").on_click(move |_, _, cx| {
                            keeping.update(cx, |d, cx| {
                                d.pending = None;
                                cx.notify();
                            })
                        })),
                );
            }
            Some(Pending::Rename { name, .. }) => {
                let (done, cancel) = (this.clone(), this.clone());
                body = body.child(note(format!("Rename {name} to:"), false, cx)).child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(div().flex_1().child(self.rename.clone()))
                        .child(Button::new("org-rename-ok", "OK").on_click(move |_, _, cx| {
                            done.update(cx, |d, cx| d.finish_rename(cx))
                        }))
                        .child(Button::new("org-rename-cancel", "Cancel").on_click(move |_, _, cx| {
                            cancel.update(cx, |d, cx| {
                                d.pending = None;
                                cx.notify();
                            })
                        })),
                );
            }
            None => {}
        }
        if self.other.path.is_none() {
            body = body.child(note(format!("{} can only be copied from.", self.other.label), false, cx));
        }
        if let Some((text, warn)) = &self.message {
            body = body.child(note(text.clone(), *warn, cx));
        }

        let closing = state.clone();
        let foot = vec![Button::new("dlg-close", "Close")
            .primary()
            .on_click(move |_, _, cx| closing.edit(cx, |s| s.dialog = None))
            .into_any_element()];
        frame("Organizer", 720.0, &self.focus, body, foot, &state, cx)
    }
}

