//! The host for the dialogs Project has that this build added in the UI pass:
//! the PERT Entry Sheet and PERT Weights, Schedule Risk, Find and Replace,
//! More Filters and More Groups; and for the dialogs of the parity work, each
//! of which lives in the module that owns it (`dialogs::tracking`,
//! `dialogs::tables`, `dialogs::pool` and the rest), so that work on one
//! never touches another's file.
//!
//! Each is a view of its own, with its own inputs and its own background
//! work, rather than a form inside `dialogs::DialogHost`. The dialog host
//! hands a dialog it does not draw over to `take_over`, which mounts the one
//! `Host` entity; the host builds the dialog's view when the dialog opens and
//! drops it when the dialog closes.

use gpui::{
    AnyElement, AnyView, App, Entity, FocusHandle, Global, SharedString, Window, div, prelude::*,
    px, relative,
};

use crate::dialogs::{
    autocorrect, clipboard_special, compare, gridlines, hyperlink, organizer, page_setup, pool,
    report_designer, sorting, tables, timescale, tracking,
};
use crate::state::{AppState, Dialog, Edit};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

/// Whether the dialog is one this host draws.
pub fn owns(dialog: &Dialog) -> bool {
    matches!(
        dialog,
        Dialog::PertEntry
            | Dialog::PertWeights
            | Dialog::ScheduleRisk
            | Dialog::FindReplace { .. }
            | Dialog::Filters
            | Dialog::Groups
            | Dialog::UpdateTasks
            | Dialog::MoveProject
            | Dialog::MoveTasks
            | Dialog::StatusDate
            | Dialog::GoTo
            | Dialog::SortBy
            | Dialog::Tables
            | Dialog::TableDefinition
            | Dialog::Views
            | Dialog::ViewDefinition
            | Dialog::Timescale
            | Dialog::Gridlines
            | Dialog::ProgressLines
            | Dialog::Organizer
            | Dialog::ShareResources
            | Dialog::CompareProjects
            | Dialog::NewReport
            | Dialog::PasteSpecial
            | Dialog::Hyperlink
            | Dialog::AutoCorrect
            | Dialog::PageSetup
            | Dialog::MacroSecurity
            | Dialog::Macros
            | Dialog::ImportOutlook
            | Dialog::FilePassword { .. }
            | Dialog::ProtectPassword
            | Dialog::BestPractice
            | Dialog::TimelineFormat
    )
}

struct HostGlobal(Entity<Host>);

impl Global for HostGlobal {}

/// The element to draw for `dialog`, when it is one of these; nothing when
/// the dialog host should draw it itself.
pub fn take_over(dialog: &Dialog, shared: &Shared, cx: &mut App) -> Option<AnyElement> {
    if !owns(dialog) {
        return None;
    }
    let host = match cx.try_global::<HostGlobal>() {
        Some(global) => global.0.clone(),
        None => {
            let host = cx.new(|_| Host { shared: shared.clone(), open: None });
            cx.set_global(HostGlobal(host.clone()));
            host
        }
    };
    Some(host.into_any_element())
}

struct Host {
    shared: Shared,
    open: Option<(Dialog, AnyView)>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.shared.state.read(cx).dialog.clone().filter(owns) else {
            self.open = None;
            return div();
        };
        if self.open.as_ref().is_none_or(|(built_for, _)| *built_for != dialog) {
            let shared = &self.shared;
            let view: AnyView = match &dialog {
                Dialog::PertEntry => cx.new(|cx| crate::pert_risk::PertEntryDialog::new(shared, window, cx)).into(),
                Dialog::PertWeights => cx.new(|cx| crate::pert_risk::PertWeightsDialog::new(shared, window, cx)).into(),
                Dialog::ScheduleRisk => cx.new(|cx| crate::pert_risk::RiskDialog::new(shared, window, cx)).into(),
                Dialog::FindReplace { replace } => {
                    let replace = *replace;
                    cx.new(|cx| crate::find_replace::FindDialog::new(shared, replace, window, cx)).into()
                }
                Dialog::Filters => cx.new(|cx| crate::filter_dialogs::FiltersDialog::new(shared, window, cx)).into(),
                Dialog::Groups => cx.new(|cx| crate::filter_dialogs::GroupsDialog::new(shared, window, cx)).into(),
                Dialog::UpdateTasks => cx.new(|cx| tracking::UpdateTasksDialog::new(shared, window, cx)).into(),
                Dialog::MoveProject => cx.new(|cx| tracking::MoveProjectDialog::new(shared, window, cx)).into(),
                Dialog::MoveTasks => cx.new(|cx| tracking::MoveTasksDialog::new(shared, window, cx)).into(),
                Dialog::StatusDate => cx.new(|cx| tracking::StatusDateDialog::new(shared, window, cx)).into(),
                Dialog::GoTo => cx.new(|cx| tracking::GoToDialog::new(shared, window, cx)).into(),
                Dialog::SortBy => cx.new(|cx| sorting::SortByDialog::new(shared, window, cx)).into(),
                Dialog::Tables => cx.new(|cx| tables::TablesDialog::new(shared, window, cx)).into(),
                Dialog::TableDefinition => cx.new(|cx| tables::TableDefinitionDialog::new(shared, window, cx)).into(),
                Dialog::Views => cx.new(|cx| tables::ViewsDialog::new(shared, window, cx)).into(),
                Dialog::ViewDefinition => cx.new(|cx| tables::ViewDefinitionDialog::new(shared, window, cx)).into(),
                Dialog::Timescale => cx.new(|cx| timescale::TimescaleDialog::new(shared, window, cx)).into(),
                Dialog::Gridlines => cx.new(|cx| gridlines::GridlinesDialog::new(shared, window, cx)).into(),
                Dialog::ProgressLines => cx.new(|cx| gridlines::ProgressLinesDialog::new(shared, window, cx)).into(),
                Dialog::Organizer => cx.new(|cx| organizer::OrganizerDialog::new(shared, window, cx)).into(),
                Dialog::ShareResources => cx.new(|cx| pool::ShareResourcesDialog::new(shared, window, cx)).into(),
                Dialog::CompareProjects => cx.new(|cx| compare::CompareProjectsDialog::new(shared, window, cx)).into(),
                Dialog::NewReport => cx.new(|cx| report_designer::NewReportDialog::new(shared, window, cx)).into(),
                Dialog::PasteSpecial => cx.new(|cx| clipboard_special::PasteSpecialDialog::new(shared, window, cx)).into(),
                Dialog::Hyperlink => cx.new(|cx| hyperlink::HyperlinkDialog::new(shared, window, cx)).into(),
                Dialog::AutoCorrect => cx.new(|cx| autocorrect::AutoCorrectDialog::new(shared, window, cx)).into(),
                Dialog::PageSetup => cx.new(|cx| page_setup::PageSetupDialog::new(shared, window, cx)).into(),
                // `owns` lets nothing else through, so this is the last one.
                Dialog::FilePassword { path, wrong, copy } => {
                    let (path, wrong, copy) = (path.clone(), *wrong, *copy);
                    cx.new(|cx| crate::dialogs::password::OpenPasswordDialog::new(shared, path, wrong, copy, window, cx)).into()
                }
                Dialog::ProtectPassword => cx.new(|cx| crate::dialogs::password::ProtectDialog::new(shared, window, cx)).into(),
                Dialog::BestPractice => cx.new(|cx| crate::dialogs::best_practice::BestPracticeDialog::new(shared, window, cx)).into(),
                Dialog::TimelineFormat => cx.new(|cx| crate::dialogs::timeline_format::TimelineFormatDialog::new(shared, window, cx)).into(),
                Dialog::ImportOutlook => cx.new(|cx| crate::dialogs::outlook::OutlookDialog::new(shared, window, cx)).into(),
                Dialog::Macros => cx.new(|cx| crate::macros::manager::MacrosDialog::new(shared, window, cx)).into(),
                _ => cx.new(|cx| crate::macros::security::MacroSecurityDialog::new(shared, window, cx)).into(),
            };
            self.open = Some((dialog, view));
        }
        div().children(self.open.as_ref().map(|(_, view)| view.clone()))
    }
}

/// A dialog's frame: the modal with its title, the body padded, and the row
/// of buttons along the bottom, the way `dialogs::DialogHost` draws its own.
/// `focus` is tracked on the content so Escape reaches the modal.
pub fn frame(
    title: impl Into<SharedString>,
    width: f32,
    focus: &FocusHandle,
    body: impl IntoElement,
    foot: Vec<AnyElement>,
    state: &Entity<AppState>,
    cx: &App,
) -> AnyElement {
    let c = *cx.colours();
    let title: SharedString = title.into();
    let content = div()
        .id("extra-dialog-content")
        .role(gpui::Role::Dialog)
        .aria_label(title.clone())
        .track_focus(focus)
        .m(px(-16.0))
        .flex()
        .flex_col()
        .text_size(px(text::BODY))
        .text_color(c.ink)
        .child(div().p(px(16.0)).child(body))
        .when(!foot.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .py(px(11.0))
                    .border_t_1()
                    .border_color(c.line)
                    .bg(c.surface_2)
                    .children(foot),
            )
        });
    let state = state.clone();
    crate::floating::modal("extra-dialog", title, width, content, move |_, cx| state.edit(cx, |s| s.dialog = None), cx)
        .into_any_element()
}

/// A label and its control on one line, as Project's dialogs set them out.
pub fn labelled(label: impl Into<SharedString>, width: f32, control: impl IntoElement, cx: &App) -> gpui::Div {
    let c = *cx.colours();
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(30.0))
        .child(div().w(px(width)).flex_none().text_color(c.ink_soft).child(label.into()))
        .child(div().flex_1().min_w_0().child(control))
}

/// A line of explanation or a problem, under the fields.
pub fn note(text: impl Into<SharedString>, warn: bool, cx: &App) -> gpui::Div {
    let c = *cx.colours();
    div()
        .mt(px(6.0))
        .text_size(px(11.0))
        .line_height(relative(1.5))
        .text_color(if warn { c.danger } else { c.ink_soft })
        .child(text.into())
}

/// Give the dialog the keyboard once it is on screen.
pub fn take_focus(focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    let focus = focus.clone();
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}
