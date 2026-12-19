//! The File menu: the start dashboard, template gallery, file browser, print
//! preview, export, and the Info page that doubles as a project dashboard.
//!
//! PORT: from dioxus-ref/src/backstage.rs
//!
//! One view, `Backstage`, holds every page's local state (the fields being
//! typed into, the folder being browsed, the print settings) the way each old
//! component held its own signals. The old components were mounted afresh
//! whenever their page was shown, so their state started over each time; the
//! same is done here by `enter`, which runs whenever the page changes or the
//! File menu is opened again.
//!
//! What the old build did with `<object type="application/pdf">` is done here
//! by `sheets`: the document the printer receives is read back and drawn, so
//! the preview and the print are still the same bytes rather than two
//! renderings that can disagree.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use aop_core::pdf::{Margins, Orientation, PAPERS, Paper, PrintOptions, Stamp};
use aop_core::sheet::{DateOrder, Field as SheetField, Mapping, Report, Sheet};
use aop_core::templates::TemplateScrub;
use aop_core::{APP_NAME, Project, format_work, persist, templates};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, EventEmitter, FontWeight, Hsla, Image,
    MouseButton, ScrollHandle, ScrollStrategy, SharedString, Stateful, StyledImage, Subscription,
    UniformListScrollHandle, WeakEntity, Window, canvas,
    div, img, point, prelude::*, px, uniform_list,
};

use crate::controls::{Button, Choice, Scrollbar, Select, TextInput, TextInputEvent};
use crate::keymap::Action;
use crate::preview::DARK;
use crate::state::{
    AppState, BackstagePage, Dialog, Edit, OptionsPage, PendingAction, ViewKind, Working,
    documents_dir, format_date_long, next_monday,
};
use crate::theme::{ActiveTheme, metrics};
use crate::workspace::Shared;

use alterion_shell::backstage::{AttributionGroup, opt_check, setting};
use alterion_shell::backstage::{
    Typed, field, field_row, fill, hint, info_alert, info_card, link_button, opt_aside, opt_head,
    opt_note, plural, read_only, sep, stat_tiles, sub, title,
};

// ------------------------------------------------------------ shared pieces
//
// The old sheet's backstage classes, one function each, so every page draws
// the same heading, the same hint and the same row the same way.

/// `.opt-why`: why a button beside it is the way it is.
fn opt_why(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w(px(200.0))
        .text_size(px(11.0))
        .line_height(px(16.5))
        .text_color(cx.colours().ink_soft)
        .child(text.into())
}

/// `.opt-actions`: a row of buttons with their reasons.
fn opt_actions() -> Div {
    div().flex().flex_wrap().items_center().gap(px(10.0)).mt(px(10.0)).mb(px(4.0))
}

// ------------------------------------------------------------- the gallery

/// One template, ready to show: what it is, the plan it makes, and the
/// thumbnail already drawn.
struct Preview {
    spec: &'static templates::TemplateSpec,
    project: Project,
    /// The mini chart, at the size the gallery cards draw it.
    thumbnail: Arc<Image>,
}

/// The gallery's thumbnails, drawn once for the life of the process.
///
/// Every visit to Home or New used to build all eight starter plans, schedule
/// each of them and draw each one again. None of that can come out differently
/// the second time: the plans are built from constants and a start date that
/// is settled when the process begins, so the drawing for a template is the
/// same drawing every time it is asked for. The wait was for an answer already
/// known.
static GALLERY: OnceLock<Vec<Preview>> = OnceLock::new();

/// Build and schedule every template once, so the tiles can show real charts.
fn build_previews() -> Vec<(&'static templates::TemplateSpec, Project)> {
    let start = next_monday(chrono::Local::now().naive_local().date())
        .and_hms_opt(8, 0, 0)
        .expect("valid time");
    templates::all()
        .iter()
        .map(|spec| {
            let mut project = templates::build(spec, start);
            let _ = aop_core::schedule(&mut project);
            (spec, project)
        })
        .collect()
}

/// The gallery, building it the first time it is asked for.
fn gallery(show_critical: bool) -> &'static [Preview] {
    // The critical path colouring is a view option, and it is part of the
    // drawing. It is read once, with the rest: a planner who turns it off is
    // asking about their own plan and not about the pictures on the New page.
    GALLERY.get_or_init(|| {
        build_previews()
            .into_iter()
            .map(|(spec, project)| {
                let thumbnail = thumbnail_of(&project, show_critical);
                Preview { spec, project, thumbnail }
            })
            .collect()
    })
}

/// A plan as a gallery thumbnail.
fn thumbnail_of(project: &Project, show_critical: bool) -> Arc<Image> {
    alterion_shell::preview::as_image(crate::preview::mini_gantt_markup(project, 300.0, 128.0, 24, &DARK, show_critical))
}

/// A recent plan, loaded so its card can show a real thumbnail.
struct RecentCard {
    name: String,
    path: PathBuf,
    tasks: usize,
    finish: String,
    thumbnail: Arc<Image>,
}

/// A gallery card, `.tpl-card`: a thumbnail over a caption. The same height
/// whatever is written in it, so cards with a description and cards without
/// still line up across rows.
fn card(
    id: impl Into<ElementId>,
    thumbnail: Arc<Image>,
    name: impl Into<SharedString>,
    lines: Vec<(SharedString, bool)>,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let c = *cx.colours();
    let id: ElementId = id.into();
    let group: SharedString = format!("tpl-{id}").into();
    div()
        .id(id)
        .group(group.clone())
        .w(px(236.0))
        .h(px(218.0))
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(c.surface)
        .border_1()
        .border_color(c.line)
        .rounded(px(5.0))
        .hover(move |s| s.border_color(c.accent_line).bg(c.surface_2))
        .active(move |s| s.bg(c.surface_3))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            div()
                .h(px(128.0))
                .flex_none()
                .bg(c.surface_2)
                .border_b_1()
                .border_color(c.line)
                .group_hover(group.clone(), move |s| s.border_color(c.accent_line))
                .overflow_hidden()
                .child(img(thumbnail).size_full()),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .px(px(11.0))
                .pt(px(9.0))
                .pb(px(11.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .group_hover(group, move |s| s.text_color(c.accent_bright))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name.into()),
                )
                .children(lines.into_iter().map(move |(text, is_count)| {
                    if is_count {
                        div().mt(px(6.0)).text_size(px(10.5)).text_color(c.accent).child(text)
                    } else {
                        div()
                            .mt(px(4.0))
                            .text_size(px(11.0))
                            .line_height(px(15.4))
                            .text_color(c.ink_soft)
                            .child(text)
                    }
                })),
        )
}

/// What clicking a template does: the blank one starts a new plan through the
/// unsaved work guard, any other one is previewed first.
fn pick_template(state: &Entity<AppState>, id: &'static str, cx: &mut App) {
    if id == "blank" {
        state.edit(cx, |s| s.guard(PendingAction::CloseProject));
    } else {
        state.edit(cx, |s| s.dialog = Some(Dialog::TemplatePreview(id.to_string())));
    }
}

// ----------------------------------------------------------- the view

/// The fields the pages type into. Made once and filled from the plan each
/// time a page is entered, as the old components read their initial values
/// when they mounted.
struct Fields {
    search: Entity<TextInput>,
    user_name: Entity<TextInput>,
    initials: Entity<TextInput>,
    company: Entity<TextInput>,
    currency: Entity<TextInput>,
    start: Entity<TextInput>,
    default_folder: Entity<TextInput>,
    issuer: Entity<TextInput>,
    client_id: Entity<TextInput>,
    server: Entity<TextInput>,
    /// The DuneSpan address and the token pasted for it. Read when Connect is
    /// pressed rather than kept in step on every keystroke, because neither
    /// means anything until DuneSpan has been asked about the pair.
    dunespan_origin: Entity<TextInput>,
    dunespan_token: Entity<TextInput>,
    invite: Entity<TextInput>,
    copies: Entity<TextInput>,
    pdf_target: Entity<TextInput>,
    margin: Entity<TextInput>,
    range_from: Entity<TextInput>,
    range_to: Entity<TextInput>,
    /// The Print page's Dates From and To, the stretch of timescale printed.
    date_from: Entity<TextInput>,
    date_to: Entity<TextInput>,
    /// Where the chosen export format is written. One field rather than one
    /// per format: only one format is on show at a time, and a folder typed
    /// for one should still be there when another is picked.
    export_path: Entity<TextInput>,
}

/// The print page's own settings, and the document they make.
struct PrintState {
    options: PrintOptions,
    /// Asked for once per visit rather than on every render: it shells out to
    /// CUPS, and the list does not change while a page is being set up.
    /// `None` while the answer is on its way.
    queues: Option<Result<Vec<crate::spooler::Printer>, crate::spooler::NoPrinters>>,
    /// Where the planner sent it, or `None` for the default: the system's
    /// default queue, or a PDF when there are no queues at all.
    chosen: Option<Destination>,
    copies: u16,
    /// The document at the current settings, made when first wanted after
    /// anything that could change it.
    document: Option<Rc<Printed>>,
    /// The size of the preview's stage when it was last laid out, so the
    /// pages can be drawn to fit it whichever way it is constrained.
    stage: Rc<Cell<(f32, f32)>>,
    zoom: Zoom,
    /// The page on show, counted among the pages that will print rather than
    /// among every page the plan makes.
    current: usize,
    /// The fit width view's scroll, so turning a page can bring it into view
    /// and scrolling can say which page is in view.
    pages_scroll: UniformListScrollHandle,
    /// The settings column's own scroll.
    settings_scroll: ScrollHandle,
    /// Whether Page Setup (margins and what goes into the document) is open.
    setup_open: bool,
}

/// Where a print goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Destination {
    /// A printer queue, by the name the spooler takes.
    Queue(String),
    /// A file. Offered as a destination in the printer list, the way
    /// Microsoft Project offers its PDF printer, because it is the one
    /// destination that works on a machine with no printers at all.
    Pdf,
}

/// How the preview shows the document, the three zooms Microsoft Project's
/// print preview has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zoom {
    /// One whole sheet, as large as fits.
    Page,
    /// Sheets as wide as the preview, one under another, to read.
    Width,
    /// As many sheets as fit across, to see how the document runs.
    Pages,
}

/// Which page of settings a shared layout control changes: the print page's
/// or the PDF export's. They are kept apart so setting up an export does not
/// quietly change what the next print looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paperwork {
    Print,
    Export,
}

/// A format the Export page writes. Only what the application can actually
/// produce is here; each one is a writer that already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Pdf,
    /// The same pages as the PDF, as an XPS document (`aop_core::xps`).
    Xps,
    Html,
    Excel,
    /// Report > Visual Reports: the timephased usage as flat Excel Tables,
    /// ready for a PivotTable (`aop_core::visual_reports`).
    VisualReports,
    Csv,
    ProjectXml,
    Mpp,
    /// A Microsoft Project template: the `.mpp` layout under the `.mpt`
    /// name, with what Project's Save As Template dialog clears cleared.
    Template,
}

impl Format {
    /// In the order the page lists them, grouped by what they are for.
    const GROUPS: [(&'static str, &'static [Format]); 3] = [
        ("Documents", &[Format::Pdf, Format::Xps, Format::Html]),
        ("Spreadsheets", &[Format::Excel, Format::VisualReports, Format::Csv]),
        ("Microsoft Project", &[Format::ProjectXml, Format::Mpp, Format::Template]),
    ];

    fn name(self) -> &'static str {
        match self {
            Format::Pdf => "PDF document",
            Format::Xps => "XPS document",
            Format::Html => "Web page",
            Format::Excel => "Excel workbook",
            Format::VisualReports => "Visual Reports (pivot data)",
            Format::Csv => "CSV",
            Format::ProjectXml => "Project XML",
            Format::Mpp => "Project file (.mpp)",
            Format::Template => "Project template (.mpt)",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Xps => "xps",
            Format::Html => "html",
            Format::Excel | Format::VisualReports => "xlsx",
            Format::Csv => "csv",
            Format::ProjectXml => "xml",
            Format::Mpp => "mpp",
            Format::Template => "mpt",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Format::Pdf => "file-pdf",
            Format::Xps => "file-output",
            Format::Html => "globe",
            Format::Excel => "file-spreadsheet",
            Format::VisualReports => "file-spreadsheet",
            Format::Csv => "file-csv",
            Format::ProjectXml => "file-code",
            Format::Mpp => "gantt",
            Format::Template => "new",
        }
    }

    /// The one line a card has room for.
    fn blurb(self) -> &'static str {
        match self {
            Format::Pdf => "The printed document, to send or archive",
            Format::Xps => "The printed document as XML Paper",
            Format::Html => "Chart and table, opens in any browser",
            Format::Excel => "Tasks and resources, reads back in",
            Format::VisualReports => "Weekly usage for PivotTables and charts",
            Format::Csv => "The task table as plain rows",
            Format::ProjectXml => "The whole plan, for Microsoft Project",
            Format::Mpp => "A native Microsoft Project file",
            Format::Template => "A starting point for new plans",
        }
    }

    /// What the file holds, said plainly, so nobody finds out what was left
    /// behind after sending it.
    fn contents(self) -> &'static [&'static str] {
        match self {
            Format::Pdf => &[
                "The Gantt chart, drawn against the whole plan's timescale",
                "The task table with dates, durations, work and cost",
                "The resource sheet",
                "The same pages the Print page sends to a printer",
            ],
            Format::Xps => &[
                "The same pages as the PDF, laid out once and drawn twice",
                "Text kept as text, so it can be selected and searched",
                "Its font embedded, obfuscated as the XPS specification requires",
            ],
            Format::Html => &[
                "The chart drawn as SVG, sharp at any zoom",
                "The full task table",
                "One standalone file with nothing to install",
            ],
            Format::Excel => &[
                "A Tasks sheet with the outline kept as indentation",
                "A Resources sheet",
                "Opens with File then Import here, so a workbook sent out for comment can come home",
            ],
            Format::VisualReports => &[
                "Task Usage: work, actual and baseline work and cost per assignment per period",
                "Resource Usage: work, availability and overallocation per resource per period",
                "Tasks: the fields a pivot filters on, such as summary, critical and % complete",
                "Cash Flow and Resource Work, each with its chart, as Project's own reports draw them",
                "Each sheet is an Excel Table, so Insert then PivotTable picks it up by name",
                "Summarised by days, weeks, months or quarters, chosen below",
            ],
            Format::Csv => &[
                "Outline, dates, predecessors and resources",
                "Work, cost and the critical path flag",
                "One row per task, readable by anything that reads text",
            ],
            Format::ProjectXml => &[
                "The outline, links with their lag, constraints and deadlines",
                "Resources, assignments and the calendars they are worked to",
                "Costs and baselines",
            ],
            Format::Mpp => &[
                "The outline, links and constraints",
                "Calendars, resources and assignments",
                "Costs, baselines and custom field values",
            ],
            Format::Template => &[
                "Everything a .mpp holds, as a template Microsoft Project opens as a new plan",
                "Baselines, actuals, resource rates and fixed costs cleared when ticked below",
                "Opened here with File then Open, it becomes a new untitled plan",
            ],
        }
    }

    /// Anything worth knowing before choosing this format over another.
    fn note(self) -> Option<&'static str> {
        match self {
            Format::ProjectXml => Some(
                "Microsoft Project opens it with File then Open, and can save it as .mpp itself. This is the most complete copy of a plan Microsoft Project can read.",
            ),
            Format::Mpp | Format::Template => Some(
                "Views, formatting, hyperlinks and custom field names travel in a part Microsoft Project ignores: \
                 they come back when the file is opened here, not in Microsoft Project. Use Project XML for the most \
                 complete copy Microsoft Project reads.",
            ),
            Format::Csv => Some(
                "Plain rows have no sheets or formatting. Use the Excel workbook to bring a plan back in.",
            ),
            Format::VisualReports => Some(
                "Work is in hours and cost in the plan's currency, so a pivot's Sum needs no conversion.",
            ),
            Format::Pdf | Format::Xps | Format::Html | Format::Excel => None,
        }
    }
}

/// The document as it will be sent, and as it will be drawn.
struct Printed {
    bytes: Vec<u8>,
    /// What the whole plan makes at these settings, which is what a range has
    /// to be chosen against: "pages 2 to 4" means nothing without knowing
    /// there are seven.
    pages: usize,
    /// The chart's pages across and down.
    grid: (usize, usize),
    sheets: sheets::Document,
}

/// The spreadsheet import, from file to mapping to what would arrive.
#[derive(Default)]
struct ImportState {
    source: Option<PathBuf>,
    sheets: Vec<Sheet>,
    which: usize,
    mapping: Option<Mapping>,
    trouble: Option<String>,
    /// Whether to draw a card for every column of the sheet.
    ///
    /// Off by default, and that is not a detail of the drawing. A plan kept in
    /// a spreadsheet often has a weekly timeline drawn across it, which is
    /// dozens of columns of date headings and no data. Somebody mapping a
    /// sheet cares about the handful of columns that mean something, and
    /// putting a hundred cards in front of them buries those columns in noise.
    every_column: bool,
    /// What the mapping would import, worked out from what is chosen rather
    /// than on every render, so it costs nothing until something changes.
    outcome: Option<Option<Result<Report, String>>>,
}

/// The File menu, covering the window under the title bar while it is open.
pub struct Backstage {
    shared: Shared,
    scroll: ScrollHandle,
    /// The page last drawn, so a change of page (or the menu being opened
    /// again) starts that page afresh.
    page: Option<BackstagePage>,
    options_page: Option<OptionsPage>,
    fields: Fields,
    browser: Entity<FileBrowser>,
    import_browser: Entity<FileBrowser>,
    /// New from existing project: a borrowed browser, and whether it is open.
    existing_browser: Entity<FileBrowser>,
    existing_open: bool,
    /// The recent plans with their thumbnails. `None` while they load.
    recent: Option<Rc<Vec<RecentCard>>>,
    print: PrintState,
    /// The format picked on the Export page, and the layout a PDF export is
    /// written at.
    export_format: Format,
    export_pdf: PrintOptions,
    /// What Save As Template clears, Project's four boxes, all off to start.
    template_scrub: TemplateScrub,
    import: ImportState,
    show_attributions: bool,
    /// Which action is waiting for a key press, and what the last binding
    /// displaced, so the planner is told rather than left to discover it.
    recording: Option<Action>,
    displaced: Option<(Action, Action)>,
    /// Takes key presses before the keymap does while a shortcut is being
    /// recorded, which is exactly what lets a key that is already bound be
    /// captured instead of running.
    interceptor: Option<Subscription>,
    /// The plan whose sharing was last asked for automatically, so a failed
    /// read is not retried on every frame.
    sharing_asked: Option<String>,
    /// Whether the account card's Details are open, `<details>` in the old
    /// page.
    details_open: bool,
}

impl Backstage {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = shared.state.clone();

        // Anything that changes the plan changes the printed document; and the
        // menu closing means the next opening starts its page afresh.
        cx.observe(&state, |this, state, cx| {
            this.print.document = None;
            if state.read(cx).backstage.is_none() {
                this.page = None;
                this.options_page = None;
            }
        })
        .detach();

        let fields = Fields {
            search: field("Search for a template", window, cx, |_, _, _, _, cx| cx.notify()),
            user_name: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| {
                    s.project.author = text.clone();
                    s.user_name = text;
                })
            }),
            initials: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.user_initials = text)
            }),
            company: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.project.company = text)
            }),
            currency: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.project.currency_symbol = text)
            }),
            start: field("YYYY-MM-DD", window, cx, |this, text, typed, _, cx| {
                // Settled only: a date half typed is a different date, and
                // moving the whole plan to it on the way would reschedule
                // everything once per keystroke.
                if typed == Typed::Settled
                    && let Some(date) = crate::state::parse_date(&text)
                {
                    let current = this.shared.state.read(cx).project.start_date;
                    if current != date {
                        this.shared.state.edit(cx, |s| s.set_project_start(date));
                    }
                }
            }),
            default_folder: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.default_folder = text)
            }),
            issuer: field("https://auth.example.com", window, cx, |this, text, _, _, cx| {
                let value = text.trim().trim_end_matches('/').to_string();
                if this.shared.state.read(cx).idp_issuer != value {
                    this.shared.state.edit(cx, |s| s.idp_issuer = value);
                }
            }),
            client_id: field("alterion-open-project", window, cx, |this, text, _, _, cx| {
                let value = text.trim().to_string();
                if this.shared.state.read(cx).idp_client_id != value {
                    this.shared.state.edit(cx, |s| s.idp_client_id = value);
                }
            }),
            server: field("https://collaborate.example.com", window, cx, |this, text, _, _, cx| {
                let value = text.trim().trim_end_matches('/').to_string();
                if this.shared.state.read(cx).collaborate_server != value {
                    this.shared.state.edit(cx, |s| s.collaborate_server = value);
                }
            }),
            dunespan_origin: field("https://dunespan.example.com", window, cx, |_, _, _, _, _| {}),
            // Masked, so a token is never drawn on screen, put on the
            // clipboard, or caught in a screenshot of the Options page.
            dunespan_token: cx.new(|cx| TextInput::password("dsp_pm_...", cx)),
            invite: field("their.address@example.com", window, cx, |this, text, _, _, cx| {
                if this.shared.state.read(cx).invite_email != text {
                    this.shared.state.edit(cx, |s| s.invite_email = text);
                }
            }),
            copies: field("1", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    let wanted = text.trim().parse::<u16>().unwrap_or(1);
                    this.set_copies(wanted, cx);
                }
            }),
            pdf_target: field("", window, cx, |_, _, _, _, _| {}),
            margin: field("", window, cx, |this, text, _, _, cx| {
                // The single box sets every edge. The margins belong to Page
                // Setup, so the box and the dialog always agree.
                if let Ok(value) = text.trim().parse::<f32>() {
                    let value = value.clamp(0.0, 50.0);
                    let mut setup = crate::dialogs::page_setup::current(cx);
                    if setup.margins != Margins::all(value) {
                        setup.margins = Margins::all(value);
                        crate::dialogs::page_setup::set(setup, cx);
                    }
                    this.print.document = None;
                    cx.notify();
                }
            }),
            range_from: field("1", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    let wanted = text.trim().parse::<u32>().unwrap_or(1).max(1);
                    this.set_range(Some(wanted), None, cx);
                }
            }),
            range_to: field("1", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    let wanted = text.trim().parse::<u32>().unwrap_or(1).max(1);
                    this.set_range(None, Some(wanted), cx);
                }
            }),
            export_path: field("", window, cx, |_, _, _, _, _| {}),
            date_from: field("YYYY-MM-DD", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    this.set_dates(Some(text), None, cx);
                }
            }),
            date_to: field("YYYY-MM-DD", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    this.set_dates(None, Some(text), cx);
                }
            }),
        };

        // Page Setup is a dialog over this page; whatever it changes, the
        // document is made again so the preview shows it.
        cx.observe_global::<crate::dialogs::page_setup::PageSetupGlobal>(|this, cx| {
            this.print.document = None;
            cx.notify();
        })
        .detach();

        let browser = cx.new(|cx| FileBrowser::new(shared, Browse::Open, None, window, cx));
        let import_browser = cx.new(|cx| FileBrowser::new(shared, Browse::Pick, None, window, cx));
        let existing_browser = cx.new(|cx| FileBrowser::new(shared, Browse::Pick, None, window, cx));
        cx.subscribe(&existing_browser, |this, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            let path = path.clone();
            this.existing_open = false;
            this.state().edit(cx, |s| s.guard(PendingAction::NewFromExisting(path)));
            cx.notify();
        })
        .detach();
        cx.subscribe(&import_browser, |this, _, event: &BrowserEvent, cx| {
            let BrowserEvent::Picked(path) = event;
            this.choose_spreadsheet(path.clone());
            cx.notify();
        })
        .detach();

        Self {
            shared: shared.clone(),
            scroll: ScrollHandle::new(),
            page: None,
            options_page: None,
            fields,
            browser,
            import_browser,
            existing_browser,
            existing_open: false,
            recent: None,
            print: PrintState {
                options: PrintOptions::default(),
                queues: None,
                chosen: None,
                copies: 1,
                document: None,
                stage: Rc::new(Cell::new((700.0, 500.0))),
                zoom: Zoom::Page,
                current: 0,
                pages_scroll: UniformListScrollHandle::new(),
                settings_scroll: ScrollHandle::new(),
                setup_open: false,
            },
            export_format: Format::Pdf,
            export_pdf: PrintOptions::default(),
            template_scrub: TemplateScrub::default(),
            import: ImportState::default(),
            show_attributions: false,
            recording: None,
            displaced: None,
            interceptor: None,
            sharing_asked: None,
            details_open: false,
        }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// Start a page afresh, as the old build did by mounting its component.
    fn enter(&mut self, page: BackstagePage, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.show_attributions = false;
        self.stop_recording();
        match page {
            BackstagePage::Home => self.load_recent(cx),
            BackstagePage::New => {
                fill(&self.fields.search.clone(), "", cx);
                self.existing_open = false;
            }
            BackstagePage::Open => self.browser.update(cx, |b, cx| b.reset(Browse::Open, cx)),
            // Asked every time the page is entered: projects are made and
            // teams changed on DuneSpan, and nothing here would hear about it.
            BackstagePage::DuneSpan => {
                let state = self.state().clone();
                cx.defer(move |cx| crate::collaborate::list_dunespan(&state, cx));
            }
            BackstagePage::Save | BackstagePage::SaveAs => {
                self.browser.update(cx, |b, cx| b.reset(Browse::Save, cx))
            }
            BackstagePage::Print => self.enter_print(cx),
            BackstagePage::Export => self.enter_export(cx),
            BackstagePage::Import => {
                self.import = ImportState::default();
                self.import_browser.update(cx, |b, cx| b.reset(Browse::Pick, cx));
            }
            BackstagePage::Info | BackstagePage::About | BackstagePage::Options => {}
        }
    }

    /// Fill every field an Options page shows from the plan and the settings.
    fn enter_options(&mut self, page: OptionsPage, cx: &mut Context<Self>) {
        self.stop_recording();
        self.displaced = None;
        let (name, initials, company, currency, start, folder, issuer, client, server, invite) = {
            let s = self.state().read(cx);
            (
                s.user_name.clone(),
                s.user_initials.clone(),
                s.project.company.clone(),
                s.project.currency_symbol.clone(),
                s.project.start_date.format("%Y-%m-%d").to_string(),
                s.default_folder.clone(),
                s.idp_issuer.clone(),
                s.idp_client_id.clone(),
                s.collaborate_server.clone(),
                s.invite_email.clone(),
            )
        };
        let f = &self.fields;
        let pairs = [
            (f.user_name.clone(), name),
            (f.initials.clone(), initials),
            (f.company.clone(), company),
            (f.currency.clone(), currency),
            (f.start.clone(), start),
            (f.default_folder.clone(), folder),
            (f.issuer.clone(), issuer),
            (f.client_id.clone(), client),
            (f.server.clone(), server),
            (f.invite.clone(), invite),
        ];
        for (input, text) in pairs {
            fill(&input, text, cx);
        }

        if page == OptionsPage::Collaborate {
            self.sharing_asked = None;
            // Read the account back from the provider when this page is
            // opened. The window focus handler is the other trigger, and it is
            // the one that cannot be relied on: a compositor is under no
            // obligation to report focus the way an application expects.
            // Opening this page is a deliberate act by somebody who wants to
            // see their account. The staleness floor is shared with the focus
            // path, so opening the page repeatedly does not turn into a stream
            // of requests.
            let due = {
                let read = self.state().read(cx);
                read.session.is_some()
                    && read
                        .account_checked_at
                        .is_none_or(|at| at.elapsed() >= crate::state::ACCOUNT_RECHECK)
            };
            if due {
                let state = self.state().clone();
                cx.defer(move |cx| {
                    state.edit(cx, |s| s.account_checked_at = Some(web_time::Instant::now()));
                    crate::collaborate::refresh_account(&state, cx);
                });
            }
        }
    }

    /// Load the recent plans off the interface's thread. Files that no longer
    /// open are dropped rather than shown as broken cards.
    fn load_recent(&mut self, cx: &mut Context<Self>) {
        self.recent = None;
        let entries = self.state().read(cx).recent.clone();
        let show_critical = self.state().read(cx).show_critical;
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || {
                entries
                    .iter()
                    .take(6)
                    .filter_map(|entry| {
                        // Whatever the Open page will open, a preview card
                        // must show.
                        let mut project = persist::open_any(&entry.path).ok()?;
                        let _ = aop_core::schedule(&mut project);
                        Some((entry.name.clone(), entry.path.clone(), project))
                    })
                    .collect::<Vec<_>>()
            },
            move |loaded, cx| {
                // A recent plan is the planner's own and changes when they
                // save it, so its thumbnail is drawn here rather than taken
                // from the gallery's cache.
                let cards = loaded
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, path, project)| RecentCard {
                        name,
                        path,
                        tasks: project.tasks.len(),
                        finish: crate::state::format_date(project.finish_date),
                        thumbnail: thumbnail_of(&project, show_critical),
                    })
                    .collect();
                let _ = this.update(cx, |this, cx| {
                    this.recent = Some(Rc::new(cards));
                    cx.notify();
                });
            },
        );
    }

    fn enter_print(&mut self, cx: &mut Context<Self>) {
        let (show_critical, target) = {
            let s = self.state().read(cx);
            (
                s.show_critical,
                s.file_path
                    .as_ref()
                    .map(|p| p.with_extension("pdf"))
                    .unwrap_or_else(|| documents_dir().join(format!("{}.pdf", s.project.name)))
                    .display()
                    .to_string(),
            )
        };
        // The document starts out matching what is on screen, so a plan
        // showing the critical path prints it without the option having to be
        // found first.
        // The timescale prints at the width the view shows it, as Project's
        // does, so a long plan runs across pages rather than being squeezed.
        let day_width = Some(view_day_width(self.state().read(cx)));
        self.print.options = for_view(self.state().read(cx), PrintOptions { show_critical, day_width, ..PrintOptions::default() });
        self.print.chosen = None;
        self.print.copies = 1;
        self.print.document = None;
        self.print.queues = None;
        self.print.zoom = Zoom::Page;
        self.print.current = 0;
        self.print.setup_open = false;
        self.print.settings_scroll.set_offset(point(px(0.0), px(0.0)));
        fill(&self.fields.copies.clone(), "1", cx);
        fill(&self.fields.pdf_target.clone(), target, cx);
        let margin = crate::dialogs::page_setup::current(cx).margins.left_mm;
        fill(&self.fields.margin.clone(), margin.to_string(), cx);
        fill(&self.fields.date_from.clone(), "", cx);
        fill(&self.fields.date_to.clone(), "", cx);
        let pages = self.printed(cx).pages;
        fill(&self.fields.range_from.clone(), "1", cx);
        fill(&self.fields.range_to.clone(), pages.to_string(), cx);
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(cx, crate::spooler::printers, move |found, cx| {
            let _ = this.update(cx, |this, cx| {
                this.print.queues =
                    Some(found.unwrap_or(Err(crate::spooler::NoPrinters::NotRunning)));
                cx.notify();
            });
        });
    }

    fn enter_export(&mut self, cx: &mut Context<Self>) {
        let base = {
            let s = self.state().read(cx);
            s.file_path
                .as_ref()
                .map(|p| p.with_extension(""))
                .unwrap_or_else(|| documents_dir().join(s.project.name.clone()))
        };
        // A PDF export starts at the print defaults with the critical path as
        // the screen shows it, as the Print page does.
        let show_critical = self.state().read(cx).show_critical;
        let day_width = Some(view_day_width(self.state().read(cx)));
        self.export_pdf = for_view(self.state().read(cx), PrintOptions { show_critical, day_width, ..PrintOptions::default() });
        self.export_format = Format::Pdf;
        // Appended rather than set with `with_extension`, so a plan named
        // "Phase 1.2" does not lose the ".2".
        let target = format!("{}.{}", base.display(), Format::Pdf.extension());
        fill(&self.fields.export_path.clone(), target, cx);
    }

    // ------------------------------------------------------------- nav

    fn nav(&self, page: BackstagePage, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let state = self.state().clone();
        let item = |entry: BackstagePage, cx: &App| {
            let active = entry == page;
            let state = state.clone();
            let group: SharedString = format!("bs-{entry:?}").into();
            div()
                .id(SharedString::from(format!("bs-item-{entry:?}")))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(11.0))
                .px(px(18.0))
                .py(px(8.0))
                .border_l_2()
                .border_color(if active { c.accent } else { gpui::transparent_black() })
                .bg(if active { c.accent_dim } else { gpui::transparent_black() })
                .text_size(px(13.0))
                .text_color(if active { c.accent_bright } else { c.ink_soft })
                .when(!active, |d| d.hover(move |s| s.bg(c.hover).text_color(c.ink)))
                .on_click(move |_, _, cx| {
                    state.edit(cx, |s| s.backstage_message = None);
                    if entry == BackstagePage::Save {
                        crate::workspace::run_action(&state, Action::Save, cx);
                    } else {
                        state.edit(cx, |s| s.backstage = Some(entry));
                    }
                })
                .child(
                    div().w(px(16.0)).flex_none().flex().justify_center().child(
                        crate::icons::icon(entry.glyph(), 16.0, cx)
                            .text_color(if active { c.accent } else { c.ink_faint })
                            .group_hover(group, move |s| s.text_color(c.accent)),
                    ),
                )
                .child(entry.label())
        };
        let rule = || div().h(px(1.0)).mx(px(14.0)).my(px(7.0)).bg(c.line);
        let back = self.state().clone();
        let close = self.state().clone();

        div()
            .w(px(196.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .pt(px(6.0))
            .pb(px(10.0))
            .bg(c.surface_2)
            .border_r_1()
            .border_color(c.line)
            .child(
                div()
                    .id("bs-back")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(40.0))
                    .px(px(14.0))
                    .text_size(px(13.0))
                    .text_color(c.accent)
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, _, cx| {
                        back.edit(cx, |s| {
                            s.backstage = None;
                            s.backstage_message = None;
                        })
                    })
                    .child(crate::icons::icon("back", 18.0, cx).text_color(c.accent))
                    .child("Back"),
            )
            .children(
                BackstagePage::file_menu(self.state().read(cx).dunespan.is_some())
                    .into_iter()
                    .map(|entry| item(entry, cx)),
            )
            // Everything above is about the document; what follows is about
            // the application, so it sits at the foot of the list.
            .child(div().flex_1().min_h(px(12.0)))
            .child(rule())
            .child(item(BackstagePage::About, cx))
            .child(item(BackstagePage::Options, cx))
            .child(rule())
            .child(
                div()
                    .id("bs-close")
                    .flex()
                    .items_center()
                    .gap(px(11.0))
                    .px(px(18.0))
                    .py(px(8.0))
                    .border_l_2()
                    .border_color(gpui::transparent_black())
                    .text_size(px(13.0))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    .on_click(move |_, _, cx| close.edit(cx, |s| s.guard(PendingAction::CloseProject)))
                    .child(
                        div()
                            .w(px(16.0))
                            .flex()
                            .justify_center()
                            .child(crate::icons::icon("x", 16.0, cx).text_color(c.ink_faint)),
                    )
                    .child("Close"),
            )
    }

    // ------------------------------------------------------------- Info

    fn info(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let s = self.state().read(cx);
        let project = &s.project;
        let path = s
            .file_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("Not saved yet \u{00b7} .{}", persist::FILE_EXTENSION));
        let report = s.report.as_ref().ok();
        let dash = || "-".to_string();

        let figures = vec![
            ("Duration", report.map(|r| aop_core::format_duration(r.duration_minutes)).unwrap_or_else(dash)),
            ("Tasks", project.tasks.len().to_string()),
            ("Critical", report.map(|r| r.critical_task_count.to_string()).unwrap_or_else(dash)),
            ("Complete", format!("{}%", project.percent_complete())),
            ("Work", report.map(|r| format_work(r.total_work_minutes)).unwrap_or_else(dash)),
            (
                "Cost",
                report
                    .map(|r| format!("{}{:.2}", project.currency_symbol, r.total_cost))
                    .unwrap_or_else(dash),
            ),
        ];

        let leaf_count = (0..project.tasks.len()).filter(|&i| !project.is_summary(i)).count();
        let milestones = project.tasks.iter().filter(|t| t.is_milestone()).count();
        let summaries = project.tasks.len() - leaf_count;

        let schedule = vec![
            ("Start".to_string(), report.map(|r| format_date_long(r.start)).unwrap_or_else(dash)),
            ("Finish".to_string(), report.map(|r| format_date_long(r.finish)).unwrap_or_else(dash)),
            ("Calendar".to_string(), project.calendar.name.clone()),
            ("Holidays".to_string(), project.calendar.exceptions.len().to_string()),
            (
                "Baseline".to_string(),
                if project.has_baseline() { "Saved".into() } else { "Not set".into() },
            ),
        ];
        let contents = vec![
            ("Working tasks".to_string(), leaf_count.to_string()),
            ("Summary tasks".to_string(), summaries.to_string()),
            ("Milestones".to_string(), milestones.to_string()),
            ("Links".to_string(), project.links.len().to_string()),
            ("Resources".to_string(), project.resources.len().to_string()),
        ];
        let overallocated: Vec<(String, String)> = report
            .map(|r| {
                r.overallocations
                    .iter()
                    .map(|entry| {
                        (
                            entry.resource_name.clone(),
                            format!(
                                "{:.0}% peak \u{00b7} {} day(s) from {}",
                                entry.peak_units * 100.0,
                                entry.days,
                                entry.first_date
                            ),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let error = s.report.as_ref().err().cloned();
        let name = project.name.clone();
        let chart = (!project.tasks.is_empty())
            .then(|| crate::preview::mini_gantt(project, 720.0, 180.0, 34, &DARK, s.show_critical));

        div()
            .child(
                div()
                    .mb(px(20.0))
                    .child(title(name, cx).mb(px(0.0)))
                    .child(div().mt(px(5.0)).text_size(px(11.0)).text_color(c.ink_faint).child(path)),
            )
            .children(error.map(|message| info_alert(message.to_string(), cx)))
            .child({
                // Project's Info page has Protect Project; here the password
                // is what the file is encrypted under.
                let protected = s.file_password.is_some();
                let state = self.state().clone();
                div()
                    .mb(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Button::new("info-protect", if protected { "Change Password..." } else { "Protect with Password..." })
                            .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::ProtectPassword))),
                    )
                    .child(div().text_size(px(11.0)).text_color(c.ink_faint).child(if protected {
                        "Saved encrypted: the file does not open without its password."
                    } else {
                        "Anyone with the file can open it."
                    }))
            })
            .child(stat_tiles(figures, cx))
            .children(chart.map(|chart| {
                div()
                    .max_w(px(740.0))
                    .mb(px(20.0))
                    .bg(c.surface_2)
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .child(chart)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.0))
                    .max_w(px(740.0))
                    .child(info_card("Schedule", schedule, cx).flex_1().min_w(px(300.0)).max_w(px(440.0)))
                    .child(info_card("Contents", contents, cx).flex_1().min_w(px(300.0)).max_w(px(440.0))),
            )
            .when(!overallocated.is_empty(), |page| {
                page.child(
                    info_card("Overallocated resources", overallocated, cx)
                        .mt(px(18.0))
                        .max_w(px(720.0)),
                )
            })
            .into_any_element()
    }

    // ------------------------------------------------------------- Home

    fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let show_critical = self.state().read(cx).show_critical;
        // Blank first, then a few starters, the way the Office home screen
        // leads. Drawn once for the life of the process; see `gallery`.
        let built = gallery(show_critical);
        let to_new = self.state().clone();
        let to_open = self.state().clone();
        let section = |heading: &'static str, link: AnyElement, first: bool, cx: &App| {
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .w_full()
                .mt(px(if first { 18.0 } else { 26.0 }))
                .child(sub(heading, cx).mt(px(if first { 0.0 } else { 24.0 })))
                .child(link)
        };

        let templates = div().flex().flex_wrap().gap(px(16.0)).children(built.iter().map(|preview| {
            let id = preview.spec.id;
            let count = preview.spec.task_count();
            let state = self.state().clone();
            card(
                SharedString::from(format!("home-{id}")),
                preview.thumbnail.clone(),
                preview.spec.name,
                vec![(
                    if count > 0 { format!("{count} tasks").into() } else { "Start from nothing".into() },
                    true,
                )],
                cx,
                move |_, cx| pick_template(&state, id, cx),
            )
        }));

        let recent: AnyElement = match &self.recent {
            Some(cards) if !cards.is_empty() => div()
                .flex()
                .flex_wrap()
                .gap(px(16.0))
                .children(cards.iter().enumerate().map(|(index, entry)| {
                    let target = entry.path.clone();
                    let state = self.state().clone();
                    let folder = entry
                        .path
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    card(
                        ("recent", index),
                        entry.thumbnail.clone(),
                        entry.name.clone(),
                        vec![
                            (folder.into(), false),
                            (format!("{} tasks \u{00b7} ends {}", entry.tasks, entry.finish).into(), true),
                        ],
                        cx,
                        move |_, cx| state.edit(cx, |s| s.guard(PendingAction::Open(target.clone()))),
                    )
                }))
                .into_any_element(),
            // Nothing drawn while the plans load: a card that is about to be
            // replaced is only a flicker.
            None => div().into_any_element(),
            Some(_) => div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .p(px(22.0))
                .max_w(px(520.0))
                .border_1()
                .border_dashed()
                .border_color(c.line)
                .rounded(px(8.0))
                .text_size(px(12.0))
                .text_color(c.ink_soft)
                .child(crate::icons::icon("open", 26.0, cx).text_color(c.accent).flex_none())
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .mb(px(3.0))
                                .text_size(px(13.0))
                                .text_color(c.ink)
                                .child("No recent projects"),
                        )
                        .child("Plans you save appear here with a preview."),
                )
                .into_any_element(),
        };

        div()
            .child(title("Home", cx).mb(px(6.0)))
            .child(section(
                "New",
                link_button("home-more", "More templates \u{2192}", cx, move |_, cx| {
                    to_new.edit(cx, |s| s.backstage = Some(BackstagePage::New))
                })
                .into_any_element(),
                true,
                cx,
            ))
            .child(templates)
            .child(section(
                "Recent",
                link_button("home-browse", "Browse \u{2192}", cx, move |_, cx| {
                    to_open.edit(cx, |s| s.backstage = Some(BackstagePage::Open))
                })
                .into_any_element(),
                false,
                cx,
            ))
            .child(recent)
            .into_any_element()
    }

    // ------------------------------------------------------------- New

    fn new_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let needle = self.fields.search.read(cx).text().to_lowercase();
        let built = gallery(self.state().read(cx).show_critical);
        let cards = built
            .iter()
            .filter(|preview| {
                needle.is_empty()
                    || preview.spec.name.to_lowercase().contains(&needle)
                    || preview.spec.description.to_lowercase().contains(&needle)
            })
            .map(|preview| {
                let id = preview.spec.id;
                let count = preview.spec.task_count();
                let state = self.state().clone();
                let last = if count > 0 {
                    format!(
                        "{count} tasks \u{00b7} ends {}",
                        crate::state::format_date(preview.project.finish_date)
                    )
                } else {
                    "Start from nothing".to_string()
                };
                card(
                    SharedString::from(format!("new-{id}")),
                    preview.thumbnail.clone(),
                    preview.spec.name,
                    vec![(preview.spec.description.into(), false), (last.into(), true)],
                    cx,
                    move |_, cx| pick_template(&state, id, cx),
                )
            })
            .collect::<Vec<_>>();

        let open = self.existing_open;
        div()
            .child(title("New", cx))
            .child(div().max_w(px(430.0)).my(px(10.0)).child(self.fields.search.clone()))
            .child(div().mt(px(10.0)).flex().flex_wrap().gap(px(16.0)).children(cards))
            .child(
                div().mt(px(18.0)).child(
                    Button::new("new-from-existing", if open { "Cancel" } else { "New from existing project..." })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.existing_open = !this.existing_open;
                            if this.existing_open {
                                this.existing_browser.update(cx, |b, cx| b.reset(Browse::Pick, cx));
                            }
                            cx.notify();
                        })),
                ),
            )
            .when(open, |page| {
                page.child(
                    hint("Pick a plan: it opens as a new, untitled copy, and the original is left as it was.", cx)
                        .mb(px(8.0)),
                )
                .child(self.existing_browser.clone())
            })
            .into_any_element()
    }

    // ------------------------------------------------------------- Print

    /// The document at the current settings, made now if anything changed.
    fn printed(&mut self, cx: &mut Context<Self>) -> Rc<Printed> {
        if let Some(document) = &self.print.document {
            return document.clone();
        }
        let options = dressed(self.state().read(cx), &self.print.options, cx);
        let made = {
            let s = self.state().read(cx);
            let bytes = aop_core::pdf::render(&s.project, &options);
            let pages = aop_core::pdf::page_count(&s.project, &options);
            let grid = aop_core::pdf::chart_grid(&s.project, &options);
            let sheets = sheets::read(&bytes);
            Rc::new(Printed { bytes, pages, grid, sheets })
        };
        // With the entire project chosen, the Pages boxes show the whole
        // document, and a change of paper or of the plan can change how long
        // that is.
        if options.pages.is_none() {
            fill(&self.fields.range_to.clone(), made.pages.max(1).to_string(), cx);
        }
        self.print.document = Some(made.clone());
        made
    }

    /// Set the copy count, from the box or the stepper beside it, within what
    /// a print queue will sensibly take.
    fn set_copies(&mut self, wanted: u16, cx: &mut Context<Self>) {
        let wanted = wanted.clamp(1, 99);
        self.print.copies = wanted;
        fill(&self.fields.copies.clone(), wanted.to_string(), cx);
        cx.notify();
    }

    /// Change one end of the page range, as settling either Pages box does.
    ///
    /// The boxes always show the pages that will print, so typing into one is
    /// choosing specific pages, the way Project's boxes behave. Leaving them
    /// as they were leaves the entire project chosen rather than turning it
    /// into a range that happens to cover everything.
    fn set_range(&mut self, from: Option<u32>, to: Option<u32>, cx: &mut Context<Self>) {
        let total = self.printed(cx).pages.max(1) as u32;
        let now = self.print.options.pages;
        let (was_from, was_to) = now.unwrap_or((1, total));
        let range = (from.unwrap_or(was_from), to.unwrap_or(was_to));
        if (now.is_some() || range != (1, total)) && now != Some(range) {
            self.print.options.pages = Some(range);
            self.print.document = None;
            self.print.current = 0;
        }
        fill(&self.fields.range_from.clone(), range.0.to_string(), cx);
        fill(&self.fields.range_to.clone(), range.1.to_string(), cx);
        cx.notify();
    }

    /// Change one end of the timescale printed, as settling either Dates box
    /// does. Both boxes empty prints the whole timescale; one empty takes the
    /// plan's own start or finish for that end.
    fn set_dates(&mut self, from: Option<String>, to: Option<String>, cx: &mut Context<Self>) {
        let read = |input: &Entity<TextInput>, cx: &App| input.read(cx).text().trim().to_string();
        let from = from.unwrap_or_else(|| read(&self.fields.date_from, cx));
        let to = to.unwrap_or_else(|| read(&self.fields.date_to, cx));
        let dates = if from.trim().is_empty() && to.trim().is_empty() {
            None
        } else {
            let project = &self.state().read(cx).project;
            let parse = |text: &str, otherwise: chrono::NaiveDateTime| {
                crate::state::parse_date(text.trim()).unwrap_or(otherwise).date()
            };
            Some((parse(&from, project.start_date), parse(&to, project.finish_date)))
        };
        if self.print.options.dates != dates {
            self.print.options.dates = dates;
            self.print.options.pages = None;
            self.print.document = None;
            self.print.current = 0;
        }
        cx.notify();
    }

    /// Print the entire project, or start a range at the whole document
    /// rather than at whatever was typed and abandoned.
    fn choose_whole(&mut self, whole: bool, cx: &mut Context<Self>) {
        let total = self.printed(cx).pages.max(1) as u32;
        self.print.options.pages = (!whole).then_some((1, total));
        self.print.document = None;
        self.print.current = 0;
        fill(&self.fields.range_from.clone(), "1", cx);
        fill(&self.fields.range_to.clone(), total.to_string(), cx);
        cx.notify();
    }

    /// Where Print sends the document: what was picked, or else the system's
    /// default queue, or else a PDF when there are no queues to send to.
    /// `None` only while the printers are still being asked for.
    fn destination(&self) -> Option<Destination> {
        if let Some(chosen) = &self.print.chosen {
            return Some(chosen.clone());
        }
        match self.print.queues.as_ref()? {
            Ok(list) => Some(
                list.iter()
                    .find(|p| p.default)
                    .or_else(|| list.first())
                    .map_or(Destination::Pdf, |p| Destination::Queue(p.name.clone())),
            ),
            Err(_) => Some(Destination::Pdf),
        }
    }

    /// Turn the preview by some pages, and bring the page into view in the
    /// zooms that scroll.
    fn turn_page(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.print.document.as_ref().map_or(1, |d| d.sheets.pages.len()).max(1);
        self.print.current = self.print.current.saturating_add_signed(by).min(count - 1);
        self.reveal_current();
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.print.zoom = zoom;
        self.reveal_current();
        cx.notify();
    }

    /// Scroll the page on show into view. The single page zoom has nothing to
    /// scroll; the other two share one scroll, by page or by row of pages.
    fn reveal_current(&self) {
        let row = match self.print.zoom {
            Zoom::Page => return,
            Zoom::Width => self.print.current,
            Zoom::Pages => {
                let count = self.print.document.as_ref().map_or(1, |d| d.sheets.pages.len());
                let (columns, _) = grid(self.print.stage.get().0, count);
                self.print.current / columns
            }
        };
        self.print.pages_scroll.scroll_to_item(row, ScrollStrategy::Top);
    }

    /// The layout settings of the print or of the PDF export.
    fn paperwork(&self, which: Paperwork) -> PrintOptions {
        match which {
            Paperwork::Print => self.print.options.clone(),
            Paperwork::Export => self.export_pdf.clone(),
        }
    }

    /// Change the print or the export layout. A change to the print layout
    /// throws the document away, so the preview is made again to match.
    fn change_paperwork(&mut self, which: Paperwork, change: impl FnOnce(&mut PrintOptions), cx: &mut Context<Self>) {
        match which {
            Paperwork::Print => {
                change(&mut self.print.options);
                self.print.document = None;
            }
            Paperwork::Export => change(&mut self.export_pdf),
        }
        cx.notify();
    }

    /// The paper sizes, each with its measurements, since "A3" means little
    /// to somebody who buys Letter.
    fn paper_select(&self, which: Paperwork, cx: &mut Context<Self>) -> Select {
        let this = cx.entity().downgrade();
        let id = match which {
            Paperwork::Print => "print-paper",
            Paperwork::Export => "export-paper",
        };
        Select::new(
            id,
            self.paperwork(which).paper.name,
            PAPERS.iter().map(|p| Choice::new(p.name, format!("{} ({})", p.name, millimetres(p)))).collect(),
        )
        .on_change(move |value, _, cx| {
            if let Some(paper) = PAPERS.iter().find(|p| p.name == value) {
                let _ = this.update(cx, |this, cx| this.change_paperwork(which, |o| o.paper = *paper, cx));
            }
        })
    }

    /// Portrait and Landscape side by side, each drawn the way round it
    /// means, so the choice is seen rather than read.
    fn orientation_toggle(&self, which: Paperwork, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let now = self.paperwork(which).orientation;
        let id = match which {
            Paperwork::Print => "print-orientation",
            Paperwork::Export => "export-orientation",
        };
        let mut row = div().flex().gap(px(6.0));
        for (index, way) in [Orientation::Portrait, Orientation::Landscape].into_iter().enumerate() {
            let on = way == now;
            let this = cx.entity().downgrade();
            row = row.child(
                div()
                    .id((id, index))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if on { c.accent } else { c.line })
                    .bg(if on { c.accent_dim } else { c.surface_3 })
                    .text_size(px(12.0))
                    .text_color(if on { c.accent_bright } else { c.ink_soft })
                    .when(!on, |b| b.hover(move |s| s.border_color(c.accent_line).text_color(c.ink)))
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.change_paperwork(which, |o| o.orientation = way, cx));
                    })
                    .child(
                        crate::icons::icon(orientation_icon(way), 15.0, cx)
                            .text_color(if on { c.accent } else { c.ink_faint }),
                    )
                    .child(way.label()),
            );
        }
        row
    }

    /// Save As Template's four boxes, as Project's dialog sets them out.
    fn scrub_checks(&self, cx: &mut Context<Self>) -> Div {
        type Tick = fn(&mut TemplateScrub);
        let scrub = self.template_scrub;
        let rows: [(&'static str, bool, Tick); 4] = [
            ("Values of all baselines", scrub.baselines, |s| s.baselines = !s.baselines),
            ("Actual values", scrub.actuals, |s| s.actuals = !s.actuals),
            ("Resource rates", scrub.resource_rates, |s| s.resource_rates = !s.resource_rates),
            ("Fixed costs", scrub.fixed_costs, |s| s.fixed_costs = !s.fixed_costs),
        ];
        let mut list = div().flex().flex_col();
        for (index, (label, on, tick)) in rows.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            list = list.child(opt_check(
                ("template-scrub", index),
                label,
                on,
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        tick(&mut this.template_scrub);
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        list
    }

    /// What goes into the document, with a word when nothing does: the
    /// writer still makes a page, and a blank one is a surprise on paper.
    fn include_checks(&self, which: Paperwork, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let options = self.paperwork(which);
        let id = match which {
            Paperwork::Print => "print-include",
            Paperwork::Export => "export-include",
        };
        let usage = options.usage;
        let rows: [(&'static str, bool, Flip); 8] = [
            ("Gantt chart", options.include_chart, |o| o.include_chart = !o.include_chart),
            ("Task table", options.include_table, |o| o.include_table = !o.include_table),
            ("Resource sheet", options.include_resources, |o| o.include_resources = !o.include_resources),
            ("Task usage", usage.is_some_and(|u| !u.resources), |o| {
                o.usage = match o.usage {
                    Some(u) if !u.resources => None,
                    _ => Some(aop_core::pdf::UsagePrint { resources: false, period: aop_core::earned_value::Period::Week }),
                }
            }),
            ("Resource usage", usage.is_some_and(|u| u.resources), |o| {
                o.usage = match o.usage {
                    Some(u) if u.resources => None,
                    _ => Some(aop_core::pdf::UsagePrint { resources: true, period: aop_core::earned_value::Period::Week }),
                }
            }),
            ("Network diagram", matches!(options.view, Some(aop_core::pdf::ViewPrint::Network { .. })), |o| {
                o.view = match o.view {
                    Some(aop_core::pdf::ViewPrint::Network { .. }) => None,
                    _ => Some(aop_core::pdf::ViewPrint::Network { descriptive: false }),
                }
            }),
            ("Calendar", matches!(options.view, Some(aop_core::pdf::ViewPrint::Calendar)), |o| {
                o.view = match o.view {
                    Some(aop_core::pdf::ViewPrint::Calendar) => None,
                    _ => Some(aop_core::pdf::ViewPrint::Calendar),
                }
            }),
            ("Mark the critical path", options.show_critical, |o| o.show_critical = !o.show_critical),
        ];
        let mut list = div().flex().flex_col();
        for (index, (label, on, flip)) in rows.into_iter().enumerate() {
            let this = cx.entity().downgrade();
            list = list.child(opt_check(
                (id, index),
                label,
                on,
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.change_paperwork(which, flip, cx));
                },
                cx,
            ));
        }
        let empty = !(options.include_chart
            || options.include_table
            || options.include_resources
            || options.usage.is_some()
            || options.view.is_some());
        list.when(empty, |list| {
            list.child(
                div()
                    .mt(px(6.0))
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(c.warn)
                    .child("Nothing is chosen, so the document is a single blank page."),
            )
        })
    }

    /// The Print page, laid out the way Microsoft Project's is: the command
    /// and its settings in a column on the left, the pages as they will come
    /// out filling the rest.
    ///
    /// The document is produced by the application rather than by anything
    /// that draws the window, so what the preview shows and what the printer
    /// receives are the same bytes rather than two renderings that can
    /// disagree.
    fn print_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let document = self.printed(cx);
        let destination = self.destination();
        let settings = self.print_settings(&document, destination, cx);
        let preview = self.print_preview(&document, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(title("Print", cx).mb(px(16.0)))
            .children(alterion_shell::backstage::confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(22.0))
                    .child(settings)
                    .child(preview),
            )
            .into_any_element()
    }

    /// The left column: Print and the copy count, where it goes, then the
    /// settings as a stack of cards, each saying what it is set to.
    fn print_settings(
        &mut self,
        document: &Rc<Printed>,
        destination: Option<Destination>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = *cx.colours();
        let options = self.print.options.clone();
        let total = document.pages.max(1);
        let size_kb = document.bytes.len() as f64 / 1024.0;
        let to_pdf = destination == Some(Destination::Pdf);

        // ---- the command -------------------------------------------------
        let go = {
            let state = self.state().clone();
            let document = document.clone();
            let target = self.fields.pdf_target.clone();
            let copies = self.print.copies;
            let ready = destination.is_some();
            let destination = destination.clone();
            // A save that just worked reads "Saved" with a tick for a moment,
            // on the button that was pressed, as well as on the card.
            let just_saved = to_pdf && self.state().read(cx).saved.as_ref().is_some_and(|s| s.is_fresh());
            div()
                .id("print-go")
                .flex_1()
                .min_w_0()
                .h(px(64.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .rounded(px(10.0))
                .bg(c.accent)
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.on_accent)
                .when(!ready, |b| b.opacity(0.4))
                .when(ready, |b| b.hover(move |s| s.bg(c.accent_bright)))
                .on_click(move |_, _, cx| send(&state, destination.as_ref(), &document, &target, copies, cx))
                .child(
                    crate::icons::icon(
                        if just_saved {
                            "check"
                        } else if to_pdf {
                            "save-mono"
                        } else {
                            "printer"
                        },
                        22.0,
                        cx,
                    )
                    .text_color(c.on_accent),
                )
                .child(if just_saved {
                    "Saved"
                } else if to_pdf {
                    "Save PDF"
                } else {
                    "Print"
                })
        };
        let fewer = cx.entity().downgrade();
        let more = fewer.clone();
        let copies = self.print.copies;
        let stepper = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(small_caps("Copies", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        Button::icon_only("print-fewer", "minus")
                            .tooltip("Fewer copies")
                            .disabled(copies <= 1)
                            .on_click(move |_, _, cx| {
                                let _ = fewer.update(cx, |this, cx| this.set_copies(copies.saturating_sub(1), cx));
                            }),
                    )
                    .child(div().w(px(40.0)).child(self.fields.copies.clone()))
                    .child(
                        Button::icon_only("print-more", "plus")
                            .tooltip("More copies")
                            .disabled(copies >= 99)
                            .on_click(move |_, _, cx| {
                                let _ = more.update(cx, |this, cx| this.set_copies(copies + 1, cx));
                            }),
                    ),
            );

        // ---- where it goes -----------------------------------------------
        let printer = match &self.print.queues {
            None => card_shell(cx).child(card_head("printer", "Printer", "Looking for printers...", cx)),
            Some(found) => {
                let list: &[crate::spooler::Printer] = found.as_deref().unwrap_or(&[]);
                let mut choices: Vec<Choice> =
                    list.iter().map(|p| Choice::new(format!("queue:{}", p.name), p.name.clone())).collect();
                choices.push(Choice::new("pdf", "Save as PDF"));
                let value = match &destination {
                    Some(Destination::Queue(name)) => format!("queue:{name}"),
                    _ => "pdf".to_string(),
                };
                let this = cx.entity().downgrade();
                let select = Select::new("print-destination", value, choices).on_change(move |picked, _, cx| {
                    let chosen = match picked.strip_prefix("queue:") {
                        Some(name) => Destination::Queue(name.to_string()),
                        None => Destination::Pdf,
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.print.chosen = Some(chosen);
                        cx.notify();
                    });
                });
                let queue = match &destination {
                    Some(Destination::Queue(name)) => list.iter().find(|p| &p.name == name),
                    _ => None,
                };
                let head = match queue {
                    Some(queue) => {
                        let status = if queue.default {
                            format!("{} \u{00b7} Default printer", queue.status)
                        } else {
                            queue.status.clone()
                        };
                        card_head("printer", queue.name.clone(), status, cx)
                    }
                    None => card_head("file-pdf", "Save as PDF", "Writes the pages to a file", cx),
                };
                card_shell(cx)
                    .child(head)
                    .child(select)
                    .when(to_pdf, |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(small_caps("Save to", cx))
                                .child(self.fields.pdf_target.clone()),
                        )
                    })
                    .when_some(found.as_ref().err(), |card, reason| {
                        card.child(
                            div()
                                .text_size(px(10.5))
                                .line_height(px(15.0))
                                .text_color(c.ink_faint)
                                .child(reason.message()),
                        )
                    })
            }
        };

        // ---- what it prints ----------------------------------------------
        let whole = options.pages.is_none();
        let (first, last) = printed_range(options.pages, total);
        let this = cx.entity().downgrade();
        let range = Select::new(
            "print-range",
            if whole { "all" } else { "some" },
            vec![Choice::new("all", "Print Entire Project"), Choice::new("some", "Print Specific Pages")],
        )
        .on_change(move |picked, _, cx| {
            let whole = picked == "all";
            let _ = this.update(cx, |this, cx| this.choose_whole(whole, cx));
        });
        let range_card = card_shell(cx)
            .child(card_head(
                "entire-project",
                if whole { "Print Entire Project" } else { "Print Specific Pages" },
                if whole {
                    format!("All {total} page{}", plural(total))
                } else {
                    format!("Pages {first} to {last} of {total}")
                },
                cx,
            ))
            .child(range)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.5))
                    .text_color(c.ink_soft)
                    .child("Pages")
                    .child(div().w(px(56.0)).child(self.fields.range_from.clone()))
                    .child("to")
                    .child(div().w(px(56.0)).child(self.fields.range_to.clone()))
                    .child(div().text_color(c.ink_faint).child(format!("of {total}"))),
            );

        let orientation_card = card_shell(cx)
            .child(card_head(
                orientation_icon(options.orientation),
                format!("{} Orientation", options.orientation.label()),
                match options.orientation {
                    Orientation::Landscape => "Wider than tall, more of the timescale",
                    Orientation::Portrait => "Taller than wide, more tasks to a page",
                },
                cx,
            ))
            .child(self.orientation_toggle(Paperwork::Print, cx));

        let paper_card = card_shell(cx)
            .child(card_head("page-single", options.paper.name, millimetres(&options.paper), cx))
            .child(self.paper_select(Paperwork::Print, cx));

        // The stretch of timescale printed, and how wide a day is drawn:
        // Project's Dates From and To, with the timescale either as the view
        // shows it (running across pages) or squeezed onto one page across.
        let as_view = options.day_width.is_some();
        let this = cx.entity().downgrade();
        let width = Select::new(
            "print-timescale",
            if as_view { "view" } else { "fit" },
            vec![Choice::new("view", "Timescale as in the view"), Choice::new("fit", "Timescale on one page across")],
        )
        .on_change(move |picked, _, cx| {
            let as_view = picked == "view";
            let _ = this.update(cx, |this, cx| {
                let width = as_view.then(|| view_day_width(this.state().read(cx)));
                this.change_paperwork(Paperwork::Print, |o| o.day_width = width, cx);
            });
        });
        let dates_card = card_shell(cx)
            .child(card_head(
                "calendar",
                match options.dates {
                    None => "Entire Timescale".to_string(),
                    Some(_) => "Specific Dates".to_string(),
                },
                match options.dates {
                    None => "From the first task to the last".to_string(),
                    Some((from, to)) => format!("{} to {}", from.format("%d %b %Y"), to.format("%d %b %Y")),
                },
                cx,
            ))
            .child(width)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.5))
                    .text_color(c.ink_soft)
                    .child("Dates")
                    .child(div().w(px(96.0)).child(self.fields.date_from.clone()))
                    .child("to")
                    .child(div().w(px(96.0)).child(self.fields.date_to.clone())),
            );

        // Page Setup holds what Project keeps in its Page Setup dialog: the
        // margins here, and the rest (header, footer, legend, scaling, what
        // prints on each page) in the dialog itself. Folded away by default,
        // as the dialog is, since most prints never open it.
        let setup = crate::dialogs::page_setup::current(cx);
        let parts: Vec<&str> = [
            (options.include_chart, "chart"),
            (options.include_table, "table"),
            (options.include_resources, "resources"),
            (options.usage.is_some_and(|u| !u.resources), "task usage"),
            (options.usage.is_some_and(|u| u.resources), "resource usage"),
            (matches!(options.view, Some(aop_core::pdf::ViewPrint::Network { .. })), "network diagram"),
            (matches!(options.view, Some(aop_core::pdf::ViewPrint::Calendar)), "calendar"),
            (matches!(options.view, Some(aop_core::pdf::ViewPrint::Report { .. })), "report"),
        ]
        .into_iter()
        .filter_map(|(on, part)| on.then_some(part))
        .collect();
        let scale = match setup.scaling {
            aop_core::pdf::Scaling::AdjustTo(percent) => format!("{percent}%"),
            aop_core::pdf::Scaling::FitTo { wide, tall } => format!("fit {wide} by {tall}"),
        };
        let summary = format!(
            "{} mm margins \u{00b7} {scale} \u{00b7} {}",
            setup.margins.left_mm,
            if parts.is_empty() { "nothing chosen".to_string() } else { parts.join(", ") }
        );
        let state = self.state().clone();
        let open_dialog = Button::new("print-page-setup", "Page Setup...")
            .icon("settings")
            .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::PageSetup)));
        let open = self.print.setup_open;
        let this = cx.entity().downgrade();
        let setup_card = card_shell(cx)
            .child(
                div()
                    .id("print-setup")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.print.setup_open = !this.print.setup_open;
                            cx.notify();
                        });
                    })
                    .child(card_head("settings", "Page Setup", summary, cx).flex_1().min_w_0())
                    .child(
                        crate::icons::icon(if open { "caret-down" } else { "caret-right" }, 15.0, cx)
                            .text_color(c.ink_faint),
                    ),
            )
            .when(open, |card| {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(11.5))
                        .text_color(c.ink_soft)
                        .child(div().w(px(56.0)).child("Margins"))
                        .child(div().w(px(64.0)).child(self.fields.margin.clone()))
                        .child("mm on every edge"),
                )
                .child(self.include_checks(Paperwork::Print, cx))
                .child(open_dialog)
            });

        let column = div()
            .id("print-settings")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.print.settings_scroll)
            .pr(px(14.0))
            .pb(px(8.0))
            // The command comes first, with the copy count beside it, the way
            // Project puts them. Everything under it is what the command will
            // do, read top to bottom.
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(12.0))
                    .child(go)
                    .when(!to_pdf, |row| row.child(stepper)),
            )
            .child(section_head("Printer", cx))
            .child(printer)
            .child(section_head("Settings", cx))
            .child(range_card)
            .child(dates_card)
            .child(orientation_card)
            .child(paper_card)
            .child(setup_card)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.0))
                    .mt(px(4.0))
                    .px(px(2.0))
                    .text_size(px(11.0))
                    .child(div().text_color(c.ink_faint).child("Document"))
                    .child(
                        div()
                            .text_color(c.ink_soft)
                            .child(format!("{total} page{} \u{00b7} {size_kb:.0} KB", plural(total))),
                    ),
            );

        div()
            .w(px(330.0))
            .flex_none()
            .h_full()
            .relative()
            .child(column)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .child(Scrollbar::vertical("print-settings-bar", self.print.settings_scroll.clone())),
            )
            .into_any_element()
    }

    /// The right side: the pages that will print, at one of three zooms, with
    /// a bar to turn them and to change the zoom.
    fn print_preview(&mut self, document: &Rc<Printed>, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let total = document.pages.max(1);
        let count = document.sheets.pages.len();
        let (first, _) = printed_range(self.print.options.pages, total);
        let (page_w, page_h) = (document.sheets.width.max(1.0), document.sheets.height.max(1.0));
        let (stage_w, stage_h) = self.print.stage.get();
        let font = cx.theme().font.clone();
        let zoom = self.print.zoom;

        // Page width: every sheet as wide as the stage, one under another.
        let wide_w = (stage_w - PAD * 2.0).max(120.0);
        let wide_h = wide_w * page_h / page_w;
        let wide_row = wide_h + GAP;
        // While reading down the pages, the page on show is whichever has
        // scrolled to the top, unless a turn of the page is still on its way
        // there.
        if zoom == Zoom::Width && count > 0 {
            let scroll = self.print.pages_scroll.0.borrow();
            if scroll.deferred_scroll_to_item.is_none() {
                let down = -f32::from(scroll.base_handle.offset().y);
                self.print.current = ((down + wide_row * 0.4) / wide_row).floor().max(0.0) as usize;
            }
        }
        self.print.current = self.print.current.min(count.saturating_sub(1));
        let current = self.print.current;

        let stage: AnyElement = match zoom {
            _ if count == 0 => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.ink_soft)
                .child("Nothing to print.")
                .into_any_element(),
            Zoom::Page => {
                let fit = ((stage_w - PAD * 2.0) / page_w).min((stage_h - PAD * 2.0) / page_h).max(0.05);
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(sheet(document.clone(), current, page_w * fit, page_h * fit, font, c.line))
                    .into_any_element()
            }
            Zoom::Width => {
                let drawn = document.clone();
                let edge = c.line;
                uniform_list("print-pages", count, move |range, _, _| {
                    range
                        .map(|index| {
                            div()
                                .h(px(wide_row))
                                .pt(px(GAP))
                                .flex()
                                .justify_center()
                                .child(sheet(drawn.clone(), index, wide_w, wide_h, font.clone(), edge))
                        })
                        .collect()
                })
                .track_scroll(&self.print.pages_scroll)
                .size_full()
                .into_any_element()
            }
            Zoom::Pages => {
                let (columns, tile_w) = grid(stage_w, count);
                let tile_h = tile_w * page_h / page_w;
                let row_h = tile_h + GAP + 34.0;
                let rows = count.div_ceil(columns);
                let drawn = document.clone();
                let this = cx.entity().downgrade();
                uniform_list("print-grid", rows, move |range, _, _| {
                    range
                        .map(|row| {
                            let start = row * columns;
                            div()
                                .h(px(row_h))
                                .pt(px(GAP))
                                .flex()
                                .justify_center()
                                .gap(px(GAP))
                                .children((start..(start + columns).min(count)).map(|index| {
                                    let picked = index == current;
                                    let this = this.clone();
                                    div()
                                        .id(("print-tile", index))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(6.0))
                                        .on_click(move |_, _, cx| {
                                            let _ = this.update(cx, |this, cx| {
                                                this.print.current = index;
                                                this.set_zoom(Zoom::Page, cx);
                                            });
                                        })
                                        .child(
                                            div()
                                                .p(px(3.0))
                                                .rounded(px(5.0))
                                                .border_2()
                                                .border_color(if picked { c.accent } else { gpui::transparent_black() })
                                                .when(!picked, |frame| frame.hover(move |s| s.border_color(c.accent_line)))
                                                .child(sheet(drawn.clone(), index, tile_w, tile_h, font.clone(), c.line)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(if picked { c.accent_bright } else { c.ink_faint })
                                                .child(format!("Page {}", first + index)),
                                        )
                                }))
                        })
                        .collect()
                })
                .track_scroll(&self.print.pages_scroll)
                .size_full()
                .into_any_element()
            }
        };

        // Measures the stage, so the pages are drawn to fit it. A size that
        // moved asks for one more frame.
        let measured = self.print.stage.clone();
        let measure = canvas(
            move |bounds, window, _| {
                let now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let was = measured.get();
                if (now.0 - was.0).abs() > 1.0 || (now.1 - was.1).abs() > 1.0 {
                    measured.set(now);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        // ---- the bar under the pages -------------------------------------
        let back = cx.entity().downgrade();
        let on = back.clone();
        let turner = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .child(
                Button::icon_only("print-back", "caret-left")
                    .tooltip("Previous page")
                    .disabled(current == 0)
                    .on_click(move |_, _, cx| {
                        let _ = back.update(cx, |this, cx| this.turn_page(-1, cx));
                    }),
            )
            .child(
                div()
                    .min_w(px(92.0))
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(c.ink)
                    .child(format!("Page {} of {total}", first + current)),
            )
            .child(
                Button::icon_only("print-on", "caret-right")
                    .tooltip("Next page")
                    .disabled(current + 1 >= count)
                    .on_click(move |_, _, cx| {
                        let _ = on.update(cx, |this, cx| this.turn_page(1, cx));
                    }),
            );
        let zoom_button = |id: &'static str, glyph: &'static str, tip: &'static str, to: Zoom, cx: &mut Context<Self>| {
            let this = cx.entity().downgrade();
            Button::icon_only(id, glyph)
                .icon_size(16.0)
                .tooltip(tip)
                .selected(zoom == to)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.set_zoom(to, cx));
                })
        };
        let zooms = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .child(zoom_button("zoom-page", "page-single", "One page", Zoom::Page, cx))
            .child(zoom_button("zoom-width", "zoom-in", "Page width", Zoom::Width, cx))
            .child(zoom_button("zoom-pages", "apps", "Multiple pages", Zoom::Pages, cx));
        // Project previews a plan as so many pages across by so many down:
        // the chart's grid, before the table and resource pages after it.
        let (across, down) = document.grid;
        let shape = format!("{} \u{00b7} {across} across, {down} down", self.print.options.paper.name);

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c.surface_2)
            .border_1()
            .border_color(c.line)
            .rounded(px(10.0))
            .overflow_hidden()
            .child(div().flex_1().min_h_0().relative().child(measure).child(stage))
            .child(
                div()
                    .flex_none()
                    .h(px(42.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .bg(c.surface)
                    .border_t_1()
                    .border_color(c.line)
                    .child(turner)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_center()
                            .text_size(px(11.0))
                            .text_color(c.ink_faint)
                            .child(shape),
                    )
                    .child(zooms),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------- Export

    /// Pick a format, and carry the file name across to it: whatever folder
    /// or name was typed for one format is still wanted for the next.
    fn choose_format(&mut self, format: Format, cx: &mut Context<Self>) {
        self.export_format = format;
        let input = self.fields.export_path.clone();
        let text = input.read(cx).text().trim().to_string();
        let stem = Format::GROUPS
            .iter()
            .flat_map(|(_, formats)| formats.iter())
            .find_map(|known| text.strip_suffix(&format!(".{}", known.extension())))
            .unwrap_or(&text);
        fill(&input, format!("{stem}.{}", format.extension()), cx);
        cx.notify();
    }

    /// The Export page: the formats as cards on the left, grouped by what
    /// they are for, and the chosen one on the right with what it holds, its
    /// settings where it has any, and where it is written.
    fn export_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let chosen = self.export_format;

        let mut list = div().w(px(280.0)).flex_none().flex().flex_col();
        for (group, (heading, formats)) in Format::GROUPS.iter().enumerate() {
            let mut cards = div().flex().flex_col().gap(px(8.0));
            for &format in formats.iter() {
                cards = cards.child(format_card(format, format == chosen, cx.entity().downgrade(), cx));
            }
            list = list.child(section_head(heading, cx).when(group == 0, |h| h.mt(px(0.0)))).child(cards);
        }
        let to_save_as = self.state().clone();
        let list = list.child(
            div()
                .mt(px(20.0))
                .px(px(2.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .text_color(c.ink_faint)
                .child(div().min_w_0().child(format!("A .{} file this app reopens is made with", persist::FILE_EXTENSION)))
                .child(link_button("export-save-as", "Save As", cx, move |_, cx| {
                    to_save_as.edit(cx, |s| s.backstage = Some(BackstagePage::SaveAs))
                })),
        );

        let state = self.state().clone();
        let input = self.fields.export_path.clone();
        let pdf = self.export_pdf.clone();
        let scrub = self.template_scrub;
        // "Exported" with a tick for a moment after it worked, beside the card.
        let just_saved = self.state().read(cx).saved.as_ref().is_some_and(|s| s.is_fresh());
        let go = Button::new("export-go", if just_saved { "Exported" } else { "Export" })
            .primary()
            .icon(if just_saved { "check" } else { "export" })
            .on_click(move |_, _, cx| {
                let path = PathBuf::from(input.read(cx).text().trim().to_string());
                export(&state, chosen, path, pdf.clone(), scrub, cx);
            });

        let panel = div()
            .flex_1()
            .min_w_0()
            .max_w(px(620.0))
            .px(px(24.0))
            .pt(px(22.0))
            .pb(px(24.0))
            .bg(c.surface_2)
            .border_1()
            .border_color(c.line)
            .rounded(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .pb(px(18.0))
                    .border_b_1()
                    .border_color(c.line_soft)
                    .child(
                        div()
                            .size(px(48.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.0))
                            .bg(c.accent_dim)
                            .child(crate::icons::icon(chosen.icon(), 24.0, cx).text_color(c.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::LIGHT)
                                    .text_color(c.ink)
                                    .child(chosen.name()),
                            )
                            .child(div().text_size(px(12.0)).text_color(c.ink_soft).child(chosen.blurb())),
                    )
                    .child(extension_chip(chosen, cx)),
            )
            .child(section_head("What is included", cx))
            .child(div().flex().flex_col().gap(px(2.0)).children(chosen.contents().iter().map(|line| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(9.0))
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(c.ink)
                    .child(div().pt(px(2.0)).child(crate::icons::icon("check", 13.0, cx).text_color(c.accent)))
                    .child(div().flex_1().min_w_0().child(*line))
            })))
            .children(chosen.note().map(|note| opt_note(note, cx).mt(px(14.0)).mb(px(0.0))))
            .when(chosen == Format::Template, |panel| {
                panel.child(section_head("Choose the data you do not want saved in the template", cx)).child(self.scrub_checks(cx))
            })
            .when(chosen == Format::VisualReports, |panel| {
                let state = self.state().clone();
                let period = state.read(cx).visual_reports_period;
                panel.child(section_head("Summarise", cx)).child(labelled(
                    "Time period",
                    Select::new(
                        "visual-period",
                        period.label(),
                        aop_core::earned_value::Period::ALL.iter().map(|p| Choice::plain(p.label())).collect(),
                    )
                    .width(160.0)
                    .on_change(move |value, _, cx| {
                        if let Some(period) = aop_core::earned_value::Period::ALL.into_iter().find(|p| p.label() == value) {
                            state.edit(cx, |s| s.visual_reports_period = period);
                        }
                    }),
                    cx,
                ))
            })
            .when(matches!(chosen, Format::Pdf | Format::Xps), |panel| {
                panel
                    .child(section_head("Layout", cx))
                    .child(labelled("Paper", self.paper_select(Paperwork::Export, cx), cx))
                    .child(labelled("Orientation", self.orientation_toggle(Paperwork::Export, cx), cx))
                    .child(labelled("Include", self.include_checks(Paperwork::Export, cx), cx))
                    .child(labelled("Page Setup", {
                        let state = self.state().clone();
                        Button::new("export-page-setup", "Header, footer, legend, scaling...")
                            .icon("settings")
                            .on_click(move |_, _, cx| state.edit(cx, |s| s.dialog = Some(Dialog::PageSetup)))
                    }, cx))
                    .child(hint(
                        "Every page of the document is written, with the same Page Setup as Print. To save a few pages or a range of dates, or to see them first, use Print and choose Save as PDF.",
                        cx,
                    ))
            })
            .child(section_head("Save to", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().flex_1().min_w_0().child(self.fields.export_path.clone()))
                    .child(go),
            );

        div()
            .child(title("Export", cx))
            .children(alterion_shell::backstage::confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .child(div().flex().items_start().gap(px(22.0)).child(list).child(panel))
            .into_any_element()
    }
}

// ------------------------------------------------- Print and Export pieces

/// Turns one of the document's parts on or off.
type Flip = fn(&mut PrintOptions);

/// Space around the preview's pages, and between them.
const PAD: f32 = 28.0;
const GAP: f32 = 20.0;

/// How many pages the multiple pages zoom puts across a stage this wide, and
/// how wide each is drawn: as many as fit at a size whose words can still be
/// made out, never wider than reads as a thumbnail.
fn grid(stage_w: f32, count: usize) -> (usize, f32) {
    let usable = (stage_w - PAD * 2.0).max(60.0);
    let columns = (((usable + GAP) / (190.0 + GAP)).floor() as usize).clamp(1, count.max(1));
    let tile_w = ((usable - GAP * (columns - 1) as f32) / columns as f32).clamp(60.0, 320.0);
    (columns, tile_w)
}

/// The pages a range prints, one based and inclusive, read the way
/// `aop_core::pdf` reads it: a range running backwards is turned round and
/// one running past the end is pulled back, rather than printing nothing.
fn printed_range(range: Option<(u32, u32)>, total: usize) -> (usize, usize) {
    let total = total.max(1);
    match range {
        None => (1, total),
        Some((from, to)) => {
            let (from, to) = (from.min(to), from.max(to));
            ((from.max(1) as usize).min(total), (to.max(1) as usize).min(total))
        }
    }
}

/// A paper's size in millimetres, the way it is printed on the packet.
fn millimetres(paper: &Paper) -> String {
    let mm = |points: f32| (points * 25.4 / 72.0).round();
    format!("{} x {} mm", mm(paper.width), mm(paper.height))
}

fn orientation_icon(way: Orientation) -> &'static str {
    match way {
        Orientation::Portrait => "page-portrait",
        Orientation::Landscape => "page-landscape",
    }
}

/// One sheet of the preview, on its paper, with an edge and a shadow so white
/// paper still reads as a sheet against a light theme.
fn sheet(document: Rc<Printed>, index: usize, width: f32, height: f32, font: SharedString, edge: Hsla) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .border_1()
        .border_color(edge)
        .shadow_md()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| sheets::paint(&document.sheets, index, bounds, &font, window, cx),
            )
            .size_full(),
        )
}

/// Send the document where Print was pointed: a queue, or a file.
fn send(
    state: &Entity<AppState>,
    destination: Option<&Destination>,
    document: &Printed,
    target: &Entity<TextInput>,
    copies: u16,
    cx: &mut App,
) {
    match destination {
        // Still asking which printers there are; the button says so by
        // being dimmed.
        None => {}
        Some(Destination::Queue(queue)) => {
            let title = state.read(cx).project.name.clone();
            let outcome = crate::spooler::spool(queue, &title, &document.bytes, copies);
            state.edit(cx, |s| match outcome {
                Ok(said) => s.status = said,
                Err(complaint) => {
                    s.dialog = Some(Dialog::Message { title: "Could not print".into(), body: complaint })
                }
            });
        }
        Some(Destination::Pdf) => {
            let path = PathBuf::from(target.read(cx).text().trim().to_string());
            let outcome = crate::spooler::save(&path, &document.bytes);
            saved_or_said(state, outcome, "Could not save", cx);
        }
    }
}

/// Report a PDF written from the File menu. The status bar is under the File
/// menu, so success is a card over it (and the Save button's tick), and a
/// failure is a dialog. Both go to the log, which is where a report of "it
/// did nothing" is looked into.
fn saved_or_said(state: &Entity<AppState>, outcome: Result<PathBuf, String>, failed: &str, cx: &mut App) {
    match outcome {
        Ok(written) => {
            state.edit(cx, |s| {
                s.backstage_message = None;
                s.announce_saved(written);
            });
        }
        Err(complaint) => {
            log::warn!("{failed}: {complaint}");
            state.edit(cx, |s| {
                s.backstage_message = None;
                s.dialog = Some(Dialog::Message { title: failed.to_string(), body: complaint });
            });
        }
    }
}

/// How wide a day is in the view on screen, in points: what the printed
/// timescale is drawn at, before Page Setup's scaling.
fn view_day_width(state: &AppState) -> f32 {
    // The screen's pixels are taken at 96 to the inch and paper's points at
    // 72, so a timescale prints the size it looks.
    (state.zoom.px_per_day() * 0.75) as f32
}

/// The print or export settings with what they do not hold themselves: Page
/// Setup's header, footer, legend, margins and scaling, and what the codes in
/// them stand for (the file, the view, the moment of printing).
/// What Print starts out printing: the view on screen, as Project prints
/// the current view. A usage view prints its timephased work at the
/// chart's timescale, a resource view the resource sheet, anything else the
/// chart and the task table.
fn for_view(state: &AppState, options: PrintOptions) -> PrintOptions {
    use crate::state::ViewKind;
    let period = crate::reporting::period_for(state.zoom);
    match state.view {
        ViewKind::TaskUsage => PrintOptions {
            include_chart: false,
            include_resources: false,
            usage: Some(aop_core::pdf::UsagePrint { resources: false, period }),
            ..options
        },
        ViewKind::ResourceUsage | ViewKind::ResourceGraph | ViewKind::ResourceAllocation => PrintOptions {
            include_chart: false,
            include_table: false,
            include_resources: false,
            usage: Some(aop_core::pdf::UsagePrint { resources: true, period }),
            ..options
        },
        ViewKind::ResourceSheet | ViewKind::ResourceForm | ViewKind::TeamPlanner => {
            PrintOptions { include_chart: false, include_table: false, include_resources: true, ..options }
        }
        ViewKind::TaskSheet => PrintOptions { include_chart: false, include_resources: false, ..options },
        ViewKind::NetworkDiagram | ViewKind::DescriptiveNetwork => PrintOptions {
            include_chart: false,
            include_table: false,
            include_resources: false,
            view: Some(aop_core::pdf::ViewPrint::Network { descriptive: state.view == ViewKind::DescriptiveNetwork }),
            ..options
        },
        ViewKind::CalendarView => PrintOptions {
            include_chart: false,
            include_table: false,
            include_resources: false,
            view: Some(aop_core::pdf::ViewPrint::Calendar),
            ..options
        },
        ViewKind::Report => PrintOptions {
            include_chart: false,
            include_table: false,
            include_resources: false,
            view: Some(aop_core::pdf::ViewPrint::Report { kind: state.report_page, period }),
            ..options
        },
        _ => options,
    }
}

fn dressed(state: &AppState, options: &PrintOptions, cx: &App) -> PrintOptions {
    let mut options = options.clone();
    options.setup = crate::dialogs::page_setup::current(cx);
    options.stamp = Stamp {
        file: state
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| state.project.name.clone()),
        view: state.view.label().to_string(),
        printed: Some(chrono::Local::now().naive_local()),
    };
    options
}

/// Write the plan in the chosen format, with the writer that format already
/// has. Each reports the same way: a line on the page when it worked, a
/// dialog when it did not.
fn export(
    state: &Entity<AppState>,
    format: Format,
    path: PathBuf,
    pdf: PrintOptions,
    scrub: TemplateScrub,
    cx: &mut App,
) {
    let path = path.with_extension(format.extension());
    match format {
        Format::Pdf => {
            let pdf = dressed(state.read(cx), &pdf, cx);
            let bytes = aop_core::pdf::render(&state.read(cx).project, &pdf);
            let outcome = crate::spooler::save(&path, &bytes);
            saved_or_said(state, outcome, "Could not export", cx);
        }
        Format::Xps => {
            let pdf = dressed(state.read(cx), &pdf, cx);
            let bytes = aop_core::xps::render(&state.read(cx).project, &pdf, XPS_FONT);
            let outcome = crate::spooler::save(&path, &bytes);
            saved_or_said(state, outcome, "Could not export", cx);
        }
        Format::Html => state.edit(cx, |s| s.export_html_to(path)),
        Format::Excel => state.edit(cx, |s| s.export_excel_to(path)),
        Format::VisualReports => {
            let options = aop_core::visual_reports::VisualOptions { period: state.read(cx).visual_reports_period };
            let outcome = aop_core::visual_reports::save_with(&path, &state.read(cx).project, &options).map(|()| path.clone());
            saved_or_said(state, outcome.map_err(|e| e.to_string()), "Could not export", cx);
        }
        Format::Csv => state.edit(cx, |s| s.export_csv_to(path)),
        Format::ProjectXml => export_project_xml(state, path, cx),
        Format::Mpp => export_mpp(state, path, None, cx),
        Format::Template => export_mpp(state, path, Some(scrub), cx),
    }
}

/// The font XPS text is set in: XPS has no standard fonts, so the document
/// carries one (Inter, under the SIL Open Font License, which allows it).
const XPS_FONT: &[u8] = include_bytes!("../assets/fonts/InterVariable.ttf");

/// Export in the format with this extension, through the Export page's own
/// writer, for the browser build's tests. False for an extension it lacks.
#[cfg(target_family = "wasm")]
pub fn export_for_tests(state: &Entity<AppState>, extension: &str, path: PathBuf, cx: &mut App) -> bool {
    let Some(format) = Format::GROUPS
        .iter()
        .flat_map(|(_, formats)| formats.iter().copied())
        .find(|format| format.extension() == extension)
    else {
        return false;
    };
    export(state, format, path, PrintOptions::default(), TemplateScrub::default(), cx);
    true
}

/// A format on the Export page: its glyph, its name, what it is for in a
/// line, and the extension it is written with.
fn format_card(format: Format, picked: bool, this: WeakEntity<Backstage>, cx: &App) -> Stateful<Div> {
    let c = *cx.colours();
    div()
        .id(("export-format", format as usize))
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if picked { c.accent } else { c.line })
        .bg(if picked { c.accent_dim } else { c.surface_2 })
        .when(!picked, |card| card.hover(move |s| s.border_color(c.accent_line).bg(c.surface_3)))
        .on_click(move |_, _, cx| {
            let _ = this.update(cx, |this, cx| this.choose_format(format, cx));
        })
        .child(
            div()
                .size(px(36.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(if picked { c.accent } else { c.surface_3 })
                .child(
                    crate::icons::icon(format.icon(), 18.0, cx)
                        .text_color(if picked { c.on_accent } else { c.accent }),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .child(format.name()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(c.ink_faint)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(format.blurb()),
                ),
        )
        .child(extension_chip(format, cx))
}

/// The extension a format is written with, as a small pill.
fn extension_chip(format: Format, cx: &App) -> Div {
    let c = cx.colours();
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .border_1()
        .border_color(c.line)
        .rounded(px(999.0))
        .text_size(px(9.5))
        .text_color(c.ink_faint)
        .child(format!(".{}", format.extension()))
}

/// The raised card each print setting sits in.
fn card_shell(cx: &App) -> Div {
    let c = cx.colours();
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .mb(px(10.0))
        .p(px(12.0))
        .bg(c.surface_2)
        .border_1()
        .border_color(c.line)
        .rounded(px(8.0))
}

/// The top of a settings card: a glyph, what the setting is now in words
/// large enough to read at a glance, and a line saying more. Microsoft
/// Project stacks its print settings the same way.
fn card_head(
    glyph: &'static str,
    heading: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let c = cx.colours();
    div()
        .flex()
        .items_center()
        .gap(px(11.0))
        .child(
            div()
                .size(px(34.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(c.accent_dim)
                .child(crate::icons::icon(glyph, 18.0, cx).text_color(c.accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(heading.into()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(c.ink_faint)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(detail.into()),
                ),
        )
}

/// A group heading in the accent, in capitals, as the Info page's cards are
/// headed.
fn section_head(text: &str, cx: &App) -> Div {
    div()
        .mt(px(20.0))
        .mb(px(9.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colours().accent)
        .child(text.to_uppercase())
}

/// A small label over a control, in the quiet capitals the Info page's
/// figures are labelled in.
fn small_caps(text: &str, cx: &App) -> Div {
    div().text_size(px(9.5)).text_color(cx.colours().ink_faint).child(text.to_uppercase())
}

/// A label and its control on one line, narrow enough for the export panel.
fn labelled(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    let c = cx.colours();
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .mb(px(10.0))
        .child(
            div()
                .w(px(84.0))
                .flex_none()
                .pt(px(5.0))
                .text_size(px(12.0))
                .text_color(c.ink_soft)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// Write the plan as a Microsoft Project `.mpp`.
///
/// The writer lays out a compound document, which on a large plan is long
/// enough to stall the window, so it runs on a worker against a copy of the
/// plan. Reported the way the XML export is: a line on the page when it
/// worked, a dialog when it did not.
///
/// With a scrub it is Save As Template: the same layout under `.mpt`, with
/// the values Project's Save As Template dialog was asked to clear cleared.
fn export_mpp(state: &Entity<AppState>, path: PathBuf, template: Option<TemplateScrub>, cx: &mut App) {
    let path = path.with_extension(if template.is_some() { "mpt" } else { "mpp" });
    let project = match &template {
        Some(scrub) => templates::scrub(&state.read(cx).project, scrub),
        None => state.read(cx).project.clone(),
    };
    state.edit(cx, |app| app.status = format!("Writing {}", path.display()));
    let state = state.clone();
    let target = path.clone();
    crate::cloud::off_thread(
        cx,
        move || aop_core::mpp_write::save(&project, &target).map_err(|error| error.to_string()),
        move |written, cx| {
            let written = written.unwrap_or_else(|| Err("the writer stopped unexpectedly".to_string()));
            state.edit(cx, |app| match written {
                Ok(()) => {
                    app.backstage_message = Some(
                        "Views, hyperlinks and custom field names are not saved in .mpp; use XML for a complete copy."
                            .to_string(),
                    );
                    app.announce_saved(path);
                }
                Err(error) => {
                    app.backstage_message = None;
                    app.dialog = Some(Dialog::Message {
                        title: "Could not export".into(),
                        body: format!("{}: {error}", path.display()),
                    });
                }
            });
        },
    );
}

/// Write the plan as Microsoft Project XML.
///
/// Reporting matches the other exports: a line on the page when it worked, a
/// dialog when it did not. The plan is only borrowed for as long as the
/// document takes to build, so the write itself is not holding the state open.
fn export_project_xml(state: &Entity<AppState>, path: PathBuf, cx: &mut App) {
    let path = path.with_extension("xml");
    let written = aop_core::mspdi_write::save(&path, &state.read(cx).project);
    state.edit(cx, |app| match written {
        Ok(()) => {
            app.backstage_message = None;
            app.announce_saved(path);
        }
        Err(error) => {
            app.backstage_message = None;
            app.dialog = Some(Dialog::Message {
                title: "Could not export".into(),
                body: format!("{}: {error}", path.display()),
            });
        }
    });
}

// ------------------------------------------------------------------ Import

/// How many rows of real data are shown under each heading.
const SAMPLES: usize = 3;

impl Backstage {
    /// Read the workbook once, on the click. Every later change of sheet,
    /// heading row or column works on what is already in memory, so
    /// correcting a guess never waits on the disk.
    fn choose_spreadsheet(&mut self, path: PathBuf) {
        let import = &mut self.import;
        import.trouble = None;
        import.outcome = None;
        match aop_core::sheet::survey(&path) {
            Ok(found) => {
                // The sheet most likely to be the plan is the first one this
                // can find a name column in. A workbook usually opens on a
                // cover sheet, and the plan is behind it.
                let best = found
                    .iter()
                    .position(|sheet| Mapping::guess(sheet).column_of(SheetField::Name).is_some())
                    .unwrap_or(0);
                import.mapping = found.get(best).map(Mapping::guess);
                import.sheets = found;
                import.which = best;
                import.source = Some(path);
            }
            Err(error) => {
                import.source = None;
                import.sheets = Vec::new();
                import.mapping = None;
                import.trouble = Some(error.to_string());
            }
        }
    }

    fn plan_name(&self) -> String {
        self.import
            .source
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "Imported plan".to_string())
    }

    /// What the chosen mapping would import, worked out once per change.
    fn import_outcome(&mut self) -> Option<Result<Report, String>> {
        if let Some(outcome) = &self.import.outcome {
            return outcome.clone();
        }
        let name = self.plan_name();
        let import = &self.import;
        let outcome = (|| {
            let map = import.mapping.clone()?;
            let sheet = import.sheets.get(import.which)?;
            Some(
                aop_core::sheet::read(sheet, &map, &name)
                    .map(|import| import.report)
                    .map_err(|error| error.to_string()),
            )
        })();
        self.import.outcome = Some(outcome.clone());
        outcome
    }

    /// Change the mapping, and forget what the old one would have imported.
    fn remap(this: &gpui::WeakEntity<Self>, cx: &mut App, change: impl FnOnce(&mut ImportState)) {
        let _ = this.update(cx, |this, cx| {
            change(&mut this.import);
            this.import.outcome = None;
            cx.notify();
        });
    }

    /// The Import page: a plan somebody else wrote, as a spreadsheet.
    ///
    /// Holiday calendars used to sit here too and no longer do. A `.ics` is
    /// not a plan, and importing one is an edit to a calendar rather than a new
    /// document, so it belongs where calendars are edited: Change Working
    /// Time.
    fn import_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let head = div()
            .child(title("Import", cx))
            .children(alterion_shell::backstage::confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .child(sub("Spreadsheet", cx));

        let Some(path) = self.import.source.clone() else {
            return head
                .child(
                    hint(
                        "A plan somebody keeps in a spreadsheet of their own: any headings, any column order, \
                         and whatever else is in the file. Nothing is imported until the mapping is right and you say so.",
                        cx,
                    )
                    .mt(px(0.0))
                    .mb(px(10.0)),
                )
                .children(self.import.trouble.clone().map(|message| info_alert(message, cx)))
                .child(self.import_browser.clone())
                .into_any_element();
        };

        let outcome = self.import_outcome();
        let import = &self.import;
        let Some(sheet) = import.sheets.get(import.which) else {
            return head.into_any_element();
        };
        let Some(map) = import.mapping.clone() else {
            return head.into_any_element();
        };
        let this = cx.entity().downgrade();

        let heading_row = map.heading_row;
        let dates_mapped =
            map.column_of(SheetField::Start).is_some() || map.column_of(SheetField::Finish).is_some();
        let evidence = map.evidence(sheet);

        // The first rows, so the heading row can be picked out by eye rather
        // than counted. Blank rows are skipped: nobody chooses one.
        let candidates: Vec<(usize, String)> = sheet
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.iter().any(|cell| !cell.is_empty()))
            .take(12)
            .map(|(index, row)| {
                let text = row
                    .iter()
                    .take(8)
                    .map(|cell| cell.text())
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join("  |  ");
                (index, text)
            })
            .collect();

        let placed = map.columns.iter().filter(|field| field.is_some()).count();
        // Nothing mapped means nothing to show, and an empty step with a
        // button under it is worse than the long list. That only happens on a
        // sheet this could make no sense of at all, which is exactly when
        // every column is worth looking at.
        let all_columns = import.every_column || placed == 0;
        let shown: Vec<usize> = (0..sheet.width)
            .filter(|column| all_columns || map.columns.get(*column).copied().flatten().is_some())
            .collect();
        let hidden = sheet.width.saturating_sub(shown.len());
        let width = sheet.width;

        let mut field_choices = vec![Choice::new("", "Leave this column out")];
        field_choices.extend(SheetField::ALL.iter().map(|field| Choice::new(field.code(), field.label())));

        let sheet_choices: Vec<Choice> = import
            .sheets
            .iter()
            .enumerate()
            .map(|(index, sheet)| Choice::new(index.to_string(), format!("{} ({} rows)", sheet.name, sheet.rows.len())))
            .collect();
        let sheet_count = import.sheets.len();

        // Sampled here rather than for the whole sheet: reading three values
        // out of a column means walking it until three turn up, and an empty
        // column is walked to the end.
        let columns = shown.into_iter().map(|column| {
            let heading = sheet.heading(heading_row, column);
            let code = map
                .columns
                .get(column)
                .copied()
                .flatten()
                .map(|field| field.code().to_string())
                .unwrap_or_default();
            let samples = sheet.samples(column, heading_row + 1, SAMPLES);
            let on = !code.is_empty();
            let this = this.clone();
            div()
                .flex_1()
                .min_w(px(210.0))
                .max_w(px(300.0))
                .px(px(10.0))
                .pt(px(9.0))
                .pb(px(8.0))
                .border_1()
                .border_color(if on { c.accent_line } else { c.line })
                .bg(if on { c.accent_dim } else { c.surface_3 })
                .rounded(px(4.0))
                .child(
                    div()
                        .mb(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(heading),
                )
                .child(
                    Select::new(("imp-col", column), code, field_choices.clone()).on_change(move |picked, _, cx| {
                        let field = SheetField::from_code(picked);
                        Backstage::remap(&this, cx, |import| {
                            if let Some(map) = import.mapping.as_mut() {
                                map.assign(column, field);
                            }
                        });
                    }),
                )
                .child(
                    div()
                        .mt(px(7.0))
                        .text_size(px(11.0))
                        .line_height(px(17.0))
                        .text_color(c.ink_faint)
                        .when(samples.is_empty(), |d| d.child("(no data)"))
                        .children(samples.into_iter().map(|value| {
                            div().whitespace_nowrap().overflow_hidden().text_ellipsis().child(value)
                        })),
                )
        });

        let rows = div()
            .id("imp-rows")
            .max_h(px(190.0))
            .max_w(px(860.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(4.0))
            .children(candidates.into_iter().enumerate().map(|(position, (index, text))| {
                let on = index == heading_row;
                let this = this.clone();
                div()
                    .id(("imp-row", index))
                    .flex()
                    .items_baseline()
                    .gap(px(12.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .when(position > 0, |r| r.border_t_1().border_color(c.line_soft))
                    .text_size(px(12.0))
                    .bg(if on { c.selection } else { gpui::transparent_black() })
                    .text_color(if on { c.ink } else { c.ink_soft })
                    .when(!on, |r| r.hover(move |s| s.bg(c.hover)))
                    .on_click(move |_, _, cx| {
                        // Correcting the heading row re-reads the headings
                        // under it, since the whole point of moving it is that
                        // the old row was not the headings.
                        Backstage::remap(&this, cx, |import| {
                            let Some(sheet) = import.sheets.get(import.which) else { return };
                            let mut map = import.mapping.clone().unwrap_or_else(|| Mapping::guess(sheet));
                            map.heading_row = index;
                            map.columns = aop_core::sheet::guess_columns(sheet, index);
                            import.mapping = Some(map);
                        });
                    })
                    .child(div().w(px(58.0)).flex_none().text_color(c.ink_faint).child(format!("Row {}", index + 1)))
                    .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().child(text))
            }));

        let date_hint = if evidence.contradictory() {
            "This sheet contradicts itself: some dates can only be day first and others can only be month first. Whichever you choose, some of them will come in wrong, so it is worth a look at the file.".to_string()
        } else if evidence.proves_day_first > 0 {
            format!(
                "{} date(s) in this sheet can only be day first, so that is what it was written in. {} more could be read either way and follow the setting above.",
                evidence.proves_day_first, evidence.ambiguous
            )
        } else if evidence.proves_month_first > 0 {
            format!(
                "{} date(s) in this sheet can only be month first, so that is what it was written in. {} more could be read either way and follow the setting above.",
                evidence.proves_month_first, evidence.ambiguous
            )
        } else if evidence.ambiguous > 0 {
            format!(
                "Nothing in this sheet settles the question: all {} of its numeric dates could be read either way. The setting above decides, and dates written as 2026-03-12 or 12 Mar 2026 ignore it.",
                evidence.ambiguous
            )
        } else {
            "Every date here says which way round it is, so the setting above changes nothing.".to_string()
        };

        let step = |text: &'static str| {
            div()
                .mt(px(22.0))
                .mb(px(6.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.ink)
                .child(text)
        };

        let file = path.display().to_string();
        let again = this.clone();
        let pick_sheet = this.clone();
        let toggle_columns = this.clone();
        let dates = this.clone();
        let unit = this.clone();
        let every = import.every_column;
        let trouble = import.trouble.clone();
        let state = self.state().clone();

        let outcome_view: Option<AnyElement> = match outcome {
            None => None,
            Some(Err(message)) => Some(info_alert(message, cx).into_any_element()),
            Some(Ok(report)) => {
                let tasks = report.tasks;
                let target = path.clone();
                let title_of_plan = self.plan_name();
                let build = this.clone();
                Some(
                    div()
                        .child(summary(&report, cx))
                        .child(
                            hint(
                                "Importing replaces the plan that is open. Nothing has happened yet, and if there is unsaved work you will be asked about it first.",
                                cx,
                            )
                            .mt(px(14.0))
                            .mb(px(8.0)),
                        )
                        .child(
                            Button::new("imp-go", format!("Import {tasks} task(s)"))
                                .primary()
                                .disabled(tasks == 0)
                                .on_click(move |_, _, cx| {
                                    // Built again here rather than held from
                                    // the preview: the plan that arrives has
                                    // to be the one the numbers on screen
                                    // describe.
                                    let Some(Some(built)) = build
                                        .update(cx, |this, _| {
                                            let sheet = this.import.sheets.get(this.import.which)?;
                                            let map = this.import.mapping.clone()?;
                                            Some(aop_core::sheet::read(sheet, &map, &title_of_plan))
                                        })
                                        .ok()
                                    else {
                                        return;
                                    };
                                    match built {
                                        Ok(import) => {
                                            let note = format!(
                                                "Imported {} tasks from {}. Save As to keep it as a .{} file.",
                                                import.report.tasks,
                                                target.display(),
                                                persist::FILE_EXTENSION
                                            );
                                            state.edit(cx, |s| s.stage_import(import.project, target.clone(), note));
                                        }
                                        Err(error) => {
                                            let _ = build.update(cx, |this, cx| {
                                                this.import.trouble = Some(error.to_string());
                                                cx.notify();
                                            });
                                        }
                                    }
                                }),
                        )
                        .into_any_element(),
                )
            }
        };

        head.child(
            field_row("File", cx)
                .child(read_only(file, cx))
                .child(Button::new("imp-another", "Choose another").on_click(move |_, _, cx| {
                    Backstage::remap(&again, cx, |import| {
                        import.source = None;
                        import.sheets = Vec::new();
                        import.mapping = None;
                    });
                })),
        )
        .when(sheet_count > 1, |page| {
            page.child(
                field_row("Sheet", cx).child(
                    Select::new("imp-sheet", import.which.to_string(), sheet_choices).on_change(move |picked, _, cx| {
                        if let Ok(index) = picked.parse::<usize>() {
                            Backstage::remap(&pick_sheet, cx, |import| {
                                import.which = index;
                                import.mapping = import.sheets.get(index).map(Mapping::guess);
                            });
                        }
                    }),
                ),
            )
        })
        .child(step("The heading row"))
        .child(
            hint(
                "Guessed from the first row that reads like headings. Title blocks and logos sit above it more often than not.",
                cx,
            )
            .mt(px(0.0))
            .mb(px(8.0)),
        )
        .child(rows)
        .child(step("The columns"))
        .child(
            hint(
                "Every guess can be changed, and a column left out changes nothing in the plan. The rows under each heading are the file's own.",
                cx,
            )
            .mt(px(0.0))
            .mb(px(8.0)),
        )
        .when(hidden > 0 || every, |page| {
            page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .my(px(10.0))
                    .child(
                        Button::new(
                            "imp-all",
                            if all_columns {
                                "Show only the columns with a guess".to_string()
                            } else {
                                format!("Show all {width} columns")
                            },
                        )
                        .on_click(move |_, _, cx| {
                            Backstage::remap(&toggle_columns, cx, |import| import.every_column = !import.every_column)
                        }),
                    )
                    .when(hidden > 0, |row| {
                        row.child(hint(
                            format!(
                                "{hidden} column(s) this made nothing of are not shown. A timeline drawn across the sheet lands here."
                            ),
                            cx,
                        ).mt(px(0.0)))
                    }),
            )
        })
        .child(div().flex().flex_wrap().gap(px(10.0)).max_w(px(1100.0)).children(columns))
        .when(dates_mapped, |page| {
            page.child(step("Dates"))
                .child(
                    field_row("Read 12/03/2026 as", cx).child(
                        Select::new(
                            "imp-dates",
                            map.date_order.code(),
                            DateOrder::ALL.iter().map(|order| Choice::new(order.code(), order.label())).collect(),
                        )
                        .on_change(move |picked, _, cx| {
                            if let Some(order) = DateOrder::from_code(picked) {
                                Backstage::remap(&dates, cx, |import| {
                                    if let Some(map) = import.mapping.as_mut() {
                                        map.date_order = order;
                                    }
                                });
                            }
                        }),
                    ),
                )
                .child(hint(date_hint, cx).mt(px(0.0)).mb(px(10.0)))
        })
        .when(map.column_of(SheetField::Duration).is_some(), |page| {
            page.child(
                field_row("A bare number in Duration is", cx).child(
                    Select::new(
                        "imp-unit",
                        map.duration_unit.plural(),
                        aop_core::DurationUnit::ALL.iter().map(|unit| Choice::plain(unit.plural())).collect(),
                    )
                    .on_change(move |picked, _, cx| {
                        if let Some(chosen) = aop_core::DurationUnit::from_plural(picked) {
                            Backstage::remap(&unit, cx, |import| {
                                if let Some(map) = import.mapping.as_mut() {
                                    map.duration_unit = chosen;
                                }
                            });
                        }
                    }),
                ),
            )
        })
        .child(step("What will be imported"))
        .children(outcome_view)
        .children(trouble.map(|message| info_alert(message, cx)))
        .into_any_element()
    }
}

/// What the import will do, before any of it happens.
fn summary(report: &Report, cx: &App) -> Div {
    let c = *cx.colours();
    let figures = vec![
        ("Tasks", report.tasks.to_string()),
        ("Resources", report.resources.to_string()),
        ("Links", report.links.to_string()),
        ("Rows skipped", (report.blank_rows + report.skipped_rows).to_string()),
        ("Columns ignored", report.ignored.len().to_string()),
        ("Deepest level", report.deepest.to_string()),
    ];

    let mut lines = vec![("Outline".to_string(), report.structure.label().to_string())];
    if !report.ignored.is_empty() {
        lines.push(("Left out".into(), report.ignored.join(", ")));
    }
    if report.assumed_dates > 0 {
        lines.push((
            "Dates assumed".into(),
            format!("{} date(s) could be read either way and follow the setting above", report.assumed_dates),
        ));
    }
    if report.dropped_links > 0 {
        lines.push((
            "Dependencies lost".into(),
            format!(
                "{} named a row that is not in this import, or were the other dependency column contradicting itself",
                report.dropped_links
            ),
        ));
    }
    if report.looped_links > 0 {
        lines.push((
            "Dependency loops".into(),
            format!(
                "{} would have made a task wait for itself. A plan with one of those in it cannot be scheduled at all, so they were left out and listed below",
                report.looped_links
            ),
        ));
    }
    if report.work_unplaced > 0 {
        lines.push((
            "Work not placed".into(),
            format!("{} row(s) give an amount of work with nobody on the task to do it", report.work_unplaced),
        ));
    }

    let notices = report.notices.clone();
    let unlisted = report.unlisted_notices;
    div()
        .child(stat_tiles(figures, cx))
        .child(info_card("", lines, cx).mt(px(14.0)).max_w(px(760.0)))
        .when(!notices.is_empty(), |d| {
            let row = move |d: Div| {
                d.px(px(10.0)).py(px(5.0)).border_b_1().border_color(c.line_soft).text_size(px(11.5))
            };
            d.child(
                div()
                    .mt(px(22.0))
                    .mb(px(6.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.ink)
                    .child("Rows and cells that could not be read"),
            )
            .child(
                div()
                    .id("imp-notices")
                    .max_h(px(240.0))
                    .max_w(px(860.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .children(notices.into_iter().map(move |notice| {
                        row(div().flex().items_baseline().gap(px(10.0)))
                            .child(
                                div()
                                    .w(px(150.0))
                                    .flex_none()
                                    .text_color(c.ink_faint)
                                    .child(format!("Row {} \u{00b7} {}", notice.row, notice.heading)),
                            )
                            .child(
                                div()
                                    .w(px(160.0))
                                    .flex_none()
                                    .text_color(c.ink)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(notice.value.clone()),
                            )
                            .child(div().flex_1().text_color(c.ink_soft).child(notice.why.clone()))
                    }))
                    .when(unlisted > 0, |list| {
                        list.child(row(div()).text_color(c.ink_soft).child(format!("and {unlisted} more")))
                    }),
            )
        })
}

// ------------------------------------------------------------------ About

/// Attribution rows, grouped the way the Dunespan About panel groups them.
const ATTRIBUTIONS: [AttributionGroup; 5] = [
    (
        "Application",
        &[
            ("gpui", "Apache-2.0", "https://github.com/zed-industries/zed"),
            ("ureq", "MIT / Apache-2.0", "https://github.com/algesten/ureq"),
            ("sha2", "MIT / Apache-2.0", "https://github.com/RustCrypto/hashes"),
        ],
    ),
    (
        "Scheduling core",
        &[
            ("chrono", "MIT / Apache-2.0", "https://github.com/chronotope/chrono"),
            ("serde", "MIT / Apache-2.0", "https://github.com/serde-rs/serde"),
            ("serde_json", "MIT / Apache-2.0", "https://github.com/serde-rs/json"),
            ("rmp-serde", "MIT", "https://github.com/3Hren/msgpack-rust"),
            ("flate2", "MIT / Apache-2.0", "https://github.com/rust-lang/flate2-rs"),
        ],
    ),
    (
        "Reading and writing files",
        &[
            ("alterion-mpp-parser", "Apache-2.0", "https://gitlab.com/alterion-software/alterion-mpp-parser"),
            ("cfb", "MIT", "https://github.com/mdsteele/rust-cfb"),
            ("quick-xml", "MIT", "https://github.com/tafia/quick-xml"),
            ("calamine", "MIT", "https://github.com/tafia/calamine"),
            ("rust_xlsxwriter", "MIT / Apache-2.0", "https://github.com/jmcnamara/rust_xlsxwriter"),
            ("pdf-writer", "MIT / Apache-2.0", "https://github.com/typst/pdf-writer"),
        ],
    ),
    ("Artwork", &[("Lucide", "ISC", "https://github.com/lucide-icons/lucide")]),
    (
        "Dictionaries",
        &[(
            "LibreOffice dictionaries",
            "downloaded on request, licensed per language",
            "https://github.com/LibreOffice/dictionaries",
        )],
    ),
];

impl Backstage {
    fn about_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let support = self.state().clone();
        let updates = self.state().clone();
        alterion_shell::backstage::about_page(
            alterion_shell::backstage::About {
                kind: persist::FILE_TYPE_NAME,
                formats: vec![
                    ("File format".into(), format!(".{} ({})", persist::FILE_EXTENSION, persist::FILE_TYPE_NAME)),
                    ("Engine".into(), "AOP Project Engine v2".into()),
                    ("Calendars".into(), "Working time shifts, weekends and holidays".into()),
                ],
                skipped: self.state().read(cx).skip_version.clone(),
                attributions: &ATTRIBUTIONS,
                show_attributions: self.show_attributions,
                on_attributions: Rc::new(move |show, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.show_attributions = show;
                        cx.notify();
                    });
                }),
                on_support: Box::new(move |cx| support.edit(cx, |s| s.show_support())),
                on_updates: Box::new(move |cx| {
                    crate::updates::ask_in_background(&updates, cx);
                    updates.edit(cx, |s| s.dialog = Some(Dialog::UpdateAvailable));
                }),
            },
            cx,
        )
    }
}

// ---------------------------------------------------------------- Options

/// A tick box on an Options page that flips one field of the plan's state.
fn state_check(
    state: &Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut AppState),
    cx: &App,
) -> Stateful<Div> {
    let state = state.clone();
    opt_check(id, label, on, move |_, cx| state.edit(cx, flip), cx)
}

/// `.opt-static`: a bordered list of label and value rows that cannot be
/// changed here.
fn static_rows(rows: Vec<(AnyElement, String)>, cx: &App) -> Div {
    let c = *cx.colours();
    let count = rows.len();
    div()
        .border_1()
        .border_color(c.line)
        .rounded(px(5.0))
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(move |(index, (label, value))| {
            div()
                .flex()
                .justify_between()
                .gap(px(14.0))
                .px(px(12.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .when(index + 1 < count, |r| r.border_b_1().border_color(c.line_soft))
                .child(label)
                .child(div().min_w_0().text_color(c.ink_soft).child(value))
        }))
}

impl Backstage {
    fn options_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let page = self.state().read(cx).options_page;
        let nav = div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .border_1()
            .border_color(c.line)
            .rounded(px(6.0))
            .overflow_hidden()
            .children(OptionsPage::ORDER.into_iter().map(|entry| {
                let active = entry == page;
                let state = self.state().clone();
                div()
                    .id(SharedString::from(format!("opt-{entry:?}")))
                    .px(px(14.0))
                    .py(px(9.0))
                    .border_l_2()
                    .border_color(if active { c.accent } else { gpui::transparent_black() })
                    .bg(if active { c.accent_dim } else { gpui::transparent_black() })
                    .text_size(px(12.5))
                    .text_color(if active { c.accent_bright } else { c.ink_soft })
                    .when(!active, |d| d.hover(move |s| s.bg(c.hover).text_color(c.ink)))
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.options_page = entry))
                    .child(entry.label())
            }));

        let body = match page {
            OptionsPage::General => self.opt_general(cx),
            OptionsPage::Display => self.opt_display(cx),
            // The options the scheduling work adds are drawn by
            // `project_options`, under the ones this page has always had.
            OptionsPage::Schedule => div()
                .child(self.opt_schedule(cx))
                .child(crate::project_options::schedule_page(self.state(), cx))
                .into_any_element(),
            OptionsPage::Calculation => crate::project_options::calculation_page(self.state(), cx),
            OptionsPage::Proofing => crate::project_options::proofing_page(self.state(), cx),
            OptionsPage::Language => crate::project_options::language_page(self.state(), cx),
            OptionsPage::Save => self.opt_save(cx),
            OptionsPage::Advanced => div()
                .child(self.opt_advanced(cx))
                .child(crate::project_options::advanced_page(self.state(), cx))
                .into_any_element(),
            OptionsPage::Collaborate => self.opt_collaborate(cx),
            OptionsPage::Keyboard => self.opt_keyboard(cx),
            OptionsPage::CustomizeRibbon => self.opt_ribbon(cx),
            OptionsPage::QuickAccess => self.opt_quick_access(cx),
        };

        div()
            .child(title("Options", cx))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(26.0))
                    .max_w(px(940.0))
                    .child(nav)
                    .child(div().flex_1().min_w_0().child(body)),
            )
            .into_any_element()
    }

    fn opt_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (name, default_view, update_check, patch_notes, support_page, skipped, collaborate) = {
            let s = state.read(cx);
            (
                s.user_name.clone(),
                s.default_view,
                s.update_check,
                s.patch_notes,
                s.support_page,
                s.skip_version.clone(),
                s.collaborate,
            )
        };
        // The name on the account, while there is one. It is the name written
        // against every change in a shared plan, so it is the name to show
        // here: somebody who calls themselves one thing in this box and
        // appears to their colleagues as another has no way of finding that
        // out. Filtered the same way `display_name` filters it, so what is
        // shown here is exactly what will be written against a change.
        let from_server = state
            .read(cx)
            .account
            .as_ref()
            .map(|account| account.name.trim().to_string())
            .filter(|name| !name.is_empty());

        let mut page = div().child(opt_head("Personalize your copy of Alterion Open Project", true, cx));
        page = match &from_server {
            Some(server_name) => page
                .child(setting(
                    "User name",
                    "From your Alterion account. Changed on your account page, in Options under Alterion Collaborate.",
                    read_only(server_name.clone(), cx),
                    cx,
                ))
                .child(opt_aside("This is the name other people see against your changes in a shared plan.", cx))
                // Not thrown away, and said so. Somebody who typed a name here
                // before signing in should be able to see that it is still
                // there rather than wonder what happened to it.
                .when(!name.trim().is_empty() && name.trim() != server_name, |page| {
                    page.child(opt_aside(
                        format!(
                            "The name you typed here, {name}, is kept on this machine and used again when you sign out."
                        ),
                        cx,
                    ))
                }),
            None => page
                .child(setting("User name", "Stored as the project author", self.fields.user_name.clone(), cx))
                .when(collaborate, |page| {
                    page.child(opt_aside(
                        "Signing in shows your account name here instead, since that is the one your colleagues see. This one is kept either way.",
                        cx,
                    ))
                }),
        };

        let views = [
            (ViewKind::GanttChart, "Gantt Chart"),
            (ViewKind::TrackingGantt, "Tracking Gantt"),
            (ViewKind::TaskSheet, "Task Sheet"),
            (ViewKind::TaskUsage, "Task Usage"),
            (ViewKind::NetworkDiagram, "Network Diagram"),
            (ViewKind::CalendarView, "Calendar"),
            (ViewKind::ResourceSheet, "Resource Sheet"),
        ];
        let view_state = state.clone();
        let skip_state = state.clone();
        let forget_state = state.clone();
        let (ai_access, ai_always) = {
            let s = state.read(cx);
            (s.ai_access, s.ai_always_allow)
        };

        page.child(setting(
            "Initials",
            "",
            div().max_w(px(110.0)).child(self.fields.initials.clone()),
            cx,
        ))
        .child(setting("Company", "", self.fields.company.clone(), cx))
        .child(opt_head("Project view", false, cx))
        .child(setting(
            "Default view",
            "Opened when a plan is created",
            Select::new(
                "opt-default-view",
                format!("{default_view:?}"),
                views.iter().map(|(kind, label)| Choice::new(format!("{kind:?}"), *label)).collect(),
            )
            .on_change(move |value, _, cx| {
                let kind = views
                    .iter()
                    .find(|(kind, _)| format!("{kind:?}") == value)
                    .map(|(kind, _)| *kind)
                    .unwrap_or(ViewKind::GanttChart);
                view_state.edit(cx, |s| {
                    s.default_view = kind;
                    s.view = kind;
                });
            }),
            cx,
        ))
        .child(opt_head("Updates", false, cx))
        // A page is always the version its server has, so the browser build
        // has no update to look for; what changed is still worth showing.
        .when(cfg!(not(target_family = "wasm")), |page| {
            page.child(opt_note(
                "Nothing is downloaded or installed without being asked for. Turning the check off stops it happening at all, including at start up.",
                cx,
            ))
            .child(state_check(&state, "opt-update-check", "Check for a newer version", update_check, |s| {
                s.update_check = !s.update_check
            }, cx))
        })
        .child(state_check(&state, "opt-patch-notes", "Show what changed after an update", patch_notes, |s| {
            s.patch_notes = !s.patch_notes
        }, cx))
        .child(state_check(
            &state,
            "opt-support-page",
            "Offer the support page after an update",
            support_page,
            |s| s.support_page = !s.support_page,
            cx,
        ))
        // Only while there is one. A row saying nothing is skipped would be a
        // permanent fixture explaining a feature nobody had used, and the
        // reason this is here at all is the opposite case: a skip that cannot
        // be found again is somebody quietly not being offered a fix.
        .when(!skipped.is_empty(), |page| {
            page.child(setting(
                "Skipped version",
                "Not offered again. Anything newer still is.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().text_size(px(10.5)).text_color(cx.colours().ink_faint).child(format!("v{skipped}")))
                    .child(Button::new("opt-unskip", "Offer it again").on_click(move |_, _, cx| {
                        skip_state.edit(cx, |s| s.offer_the_skipped_version_again())
                    })),
                cx,
            ))
        })
        // The assistant connects through a local socket, which a page in a
        // browser does not have, so the browser build has nothing to offer.
        .when(cfg!(not(target_family = "wasm")), |page| {
            page.child(opt_head("AI assistant", false, cx))
                .child(opt_note(
                    "An assistant such as Claude Code can connect from this computer through alterion-mcp to read and edit the open plan. You are asked the first time it connects, and its changes can be undone like your own.",
                    cx,
                ))
                .child(state_check(&state, "opt-ai-access", "Let AI assistants connect", ai_access, |s| {
                    s.ai_access = !s.ai_access
                }, cx))
        })
        // Only while there is something to forget, for the same reason the
        // skipped version above is only shown while there is one.
        .when(ai_always && cfg!(not(target_family = "wasm")), |page| {
            page.child(setting(
                "Always allowed",
                "Assistants connect without asking.",
                Button::new("opt-ai-forget", "Forget").on_click(move |_, _, cx| {
                    crate::mcp::forget();
                    forget_state.edit(cx, |s| s.ai_always_allow = false);
                }),
                cx,
            ))
        })
        .into_any_element()
    }

    fn opt_display(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (date_format, outline, summary_task, timeline, theme) = {
            let s = state.read(cx);
            (s.date_format, s.show_outline_number, s.project.show_project_summary, s.show_timeline, s.theme)
        };
        let sample = crate::state::DATE_FORMATS.get(date_format).map(|f| f.0).unwrap_or("Mon 17/08/26");
        let theme_state = state.clone();
        let date_state = state.clone();

        div()
            .child(opt_head("Appearance", true, cx))
            .child(setting(
                "Theme",
                "System follows the desktop and changes with it",
                Select::new(
                    "opt-theme",
                    theme.label(),
                    crate::theme::ThemeChoice::ORDER.iter().map(|choice| Choice::plain(choice.label())).collect(),
                )
                .on_change(move |value, _, cx| {
                    theme_state.edit(cx, |s| s.theme = crate::theme::ThemeChoice::from_label(value))
                }),
                cx,
            ))
            .child(opt_head("Calendar and currency", false, cx))
            .child(setting(
                "Currency symbol",
                "Used by cost columns and reports",
                div().max_w(px(110.0)).child(self.fields.currency.clone()),
                cx,
            ))
            .child(setting(
                "Date format",
                "Applies to every date column",
                Select::new(
                    "opt-date-format",
                    sample,
                    crate::state::DATE_FORMATS.iter().map(|f| Choice::plain(f.0)).collect(),
                )
                .on_change(move |value, _, cx| {
                    if let Some(index) = crate::state::DATE_FORMATS.iter().position(|f| f.0 == value) {
                        date_state.edit(cx, |s| s.date_format = index);
                        crate::state::set_date_format(index);
                    }
                }),
                cx,
            ))
            .child(opt_head("Show these elements", false, cx))
            .child(state_check(
                &state,
                "opt-outline",
                "Outline numbers in the Task Name column",
                outline,
                |s| s.show_outline_number = !s.show_outline_number,
                cx,
            ))
            .child(state_check(&state, "opt-summary", "Project summary task", summary_task, |s| {
                s.project.show_project_summary = !s.project.show_project_summary
            }, cx))
            .child(state_check(&state, "opt-timeline", "Timeline band", timeline, |s| {
                s.show_timeline = !s.show_timeline
            }, cx))
            .into_any_element()
    }

    fn opt_schedule(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (mode, calendar_name, near_days) = {
            let s = state.read(cx);
            (
                s.new_tasks_mode,
                s.project.calendar.name.clone(),
                s.project.near_critical_slack_minutes / aop_core::MINUTES_PER_DAY,
            )
        };
        let near_state = state.clone();
        let mode_state = state.clone();
        let calendar_state = state.clone();

        div()
            .child(opt_head("Scheduling options for this project", true, cx))
            .child(setting(
                "New tasks created as",
                "Manual tasks ignore their links",
                Select::new(
                    "opt-task-mode",
                    mode.label(),
                    vec![
                        Choice::plain(aop_core::TaskMode::Auto.label()),
                        Choice::plain(aop_core::TaskMode::Manual.label()),
                    ],
                )
                .on_change(move |value, _, cx| {
                    let manual = value.starts_with("Manually");
                    mode_state.edit(cx, |s| {
                        s.new_tasks_mode =
                            if manual { aop_core::TaskMode::Manual } else { aop_core::TaskMode::Auto }
                    });
                }),
                cx,
            ))
            .child(setting(
                "Project start date",
                "",
                div().max_w(px(190.0)).child(self.fields.start.clone()),
                cx,
            ))
            .child(setting(
                "Calendar",
                "Edit it from Project, Change Working Time",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(read_only(calendar_name, cx))
                    .child(Button::new("opt-working-time", "Change Working Time...").on_click(move |_, _, cx| {
                        calendar_state.edit(cx, |s| {
                            s.backstage = None;
                            s.dialog = Some(Dialog::ChangeWorkingTime);
                        })
                    })),
                cx,
            ))
            .child(opt_head("Calculation options for this project", false, cx))
            .child(setting(
                "Tasks are near critical if slack is less than or equal to",
                "Days above the critical threshold. Near-critical bars are drawn in their own colour.",
                Select::new(
                    "opt-near-critical",
                    near_days.to_string(),
                    crate::project_options::NEAR_CRITICAL_DAYS
                        .iter()
                        .map(|days| Choice::new(days.to_string(), format!("{days} days")))
                        .collect(),
                )
                .width(120.0)
                .on_change(move |value, _, cx| {
                    if let Ok(days) = value.parse::<i64>() {
                        near_state.edit(cx, |s| s.set_near_critical_slack_days(days));
                    }
                }),
                cx,
            ))
            .into_any_element()
    }

    fn opt_save(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(opt_head("Save projects", true, cx))
            .child(setting(
                "Save files in this format",
                "",
                read_only(format!("{} (*.{})", persist::FILE_TYPE_NAME, persist::FILE_EXTENSION), cx),
                cx,
            ))
            .child(setting(
                "Default file location",
                "Where Open and Save As start",
                self.fields.default_folder.clone(),
                cx,
            ))
            .child(setting(
                "Auto save every",
                "Saves a plan that already has a file while it has unsaved changes. Untitled plans are kept by crash recovery.",
                self.autosave_select(cx).into_any_element(),
                cx,
            ))
            .into_any_element()
    }

    fn autosave_select(&self, cx: &mut Context<Self>) -> Select {
        const CHOICES: [(u32, &str); 7] =
            [(0, "Off"), (1, "1 minute"), (5, "5 minutes"), (10, "10 minutes"), (15, "15 minutes"), (20, "20 minutes"), (30, "30 minutes")];
        let now = self.state().read(cx).autosave_minutes;
        let label = CHOICES.iter().find(|(m, _)| *m == now).map_or("Off", |(_, l)| l);
        let state = self.state().clone();
        Select::new("opt-autosave", label, CHOICES.iter().map(|(_, l)| Choice::plain(*l)).collect())
            .on_change(move |picked, _, cx| {
                let minutes = CHOICES.iter().find(|(_, l)| *l == picked).map_or(0, |(m, _)| *m);
                state.edit(cx, |s| {
                    s.autosave_minutes = minutes;
                    s.autosaved_at = None;
                });
            })
    }

    fn opt_advanced(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (critical, slack, baseline) = {
            let s = state.read(cx);
            (s.show_critical, s.show_slack, s.show_baseline)
        };
        let reset = state.clone();
        div()
            .child(opt_head("Display options for this project", true, cx))
            .child(state_check(&state, "opt-critical", "Show the critical path in red", critical, |s| {
                s.show_critical = !s.show_critical
            }, cx))
            .child(state_check(&state, "opt-slack", "Show slack on the chart", slack, |s| {
                s.show_slack = !s.show_slack
            }, cx))
            .child(state_check(&state, "opt-baseline", "Show baseline bars", baseline, |s| {
                s.show_baseline = !s.show_baseline
            }, cx))
            .child(opt_head("Undo", false, cx))
            .child(static_rows(vec![(div().child("Levels of undo").into_any_element(), "60".into())], cx))
            .child(opt_head("Reset", false, cx))
            .child(Button::new("opt-reset-display", "Reset display options").danger().on_click(move |_, _, cx| {
                reset.edit(cx, |s| {
                    s.show_critical = false;
                    s.show_slack = false;
                    s.show_baseline = false;
                    s.show_outline_number = false;
                    s.show_timeline = true;
                    s.date_format = 0;
                    crate::state::set_date_format(0);
                    s.note("Display options reset");
                })
            }))
            .into_any_element()
    }

    fn opt_ribbon(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let collapsed = state.read(cx).ribbon_collapsed;
        let mut rows: Vec<(AnyElement, String)> = crate::state::RibbonTab::ORDER
            .iter()
            .map(|tab| (div().child(format!("{} tab", tab.label())).into_any_element(), "Shown".to_string()))
            .collect();
        rows.push((div().child("Format tab").into_any_element(), "Contextual".into()));
        div()
            .child(opt_head("Customize the Ribbon", true, cx))
            .child(state_check(&state, "opt-collapse-ribbon", "Collapse the ribbon", collapsed, |s| {
                s.ribbon_collapsed = !s.ribbon_collapsed
            }, cx))
            .child(static_rows(rows, cx).mt(px(14.0)))
            .child(hint(
                "Adding and removing individual ribbon commands is not available in this build. The Quick Access Toolbar is fully customizable.",
                cx,
            ))
            .into_any_element()
    }

    fn opt_quick_access(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let qat = self.state().read(cx).qat.clone();
        let rows = qat
            .iter()
            .copied()
            .map(|command| {
                (
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .child(crate::icons::icon(command.glyph(), 15.0, cx).text_color(c.accent))
                        .child(command.label())
                        .into_any_element(),
                    "On the toolbar".to_string(),
                )
            })
            .collect();
        let customise = self.state().clone();
        let reset = self.state().clone();
        div()
            .child(opt_head("Customize the Quick Access Toolbar", true, cx))
            .child(static_rows(rows, cx))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .mt(px(16.0))
                    .child(Button::new("qat-customise", "Customize...").primary().on_click(move |_, _, cx| {
                        customise.edit(cx, |s| {
                            s.backstage = None;
                            s.dialog = Some(Dialog::CustomizeQat);
                        })
                    }))
                    .child(Button::new("qat-reset", "Reset").on_click(move |_, _, cx| reset.edit(cx, |s| s.reset_qat()))),
            )
            .into_any_element()
    }

    // ------------------------------------------------------- Collaborate

    /// Alterion Collaborate: which servers, and who this copy is signed in as.
    ///
    /// Three addresses and no secret. Everything else about a provider comes
    /// from its own discovery document, so somebody running their own changes
    /// the address and nothing else follows. There are no defaults either: the
    /// identity provider is self hosted, and shipping one address as the out
    /// of the box answer would point every copy that never changed it at
    /// somebody else's server.
    ///
    /// Nothing here is a client secret. This is a native application doing
    /// authorization code with PKCE, and a secret compiled into a desktop
    /// binary is a secret every copy of the binary carries.
    fn opt_collaborate(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (on, working, message, linked, cannot_publish) = {
            let s = state.read(cx);
            (s.collaborate, s.working, s.cloud_message.clone(), s.link.clone(), s.publish_blocked())
        };
        let toggle = state.clone();
        let page = div()
            .child(opt_head("Alterion Collaborate", true, cx))
            .child(opt_note(
                "Sign in to keep a plan on a server, see who changed what, and work on it with other people at the same time. Everything stays on this machine until you do.",
                cx,
            ))
            .child(opt_check("opt-collaborate", "Offer signing in and syncing", on, move |_, cx| {
                toggle.edit(cx, |s| {
                    s.collaborate = !s.collaborate;
                    // Start up skips the token store when this is off, so
                    // turning it on part way through a session is the other
                    // moment a sign in from last time can be picked up. Reads a
                    // file and no more, so it costs nothing when there is
                    // nothing there.
                    if s.collaborate && s.account.is_none() {
                        s.restore_session();
                    }
                    if s.collaborate && s.dunespan.is_none() {
                        s.restore_dunespan();
                    }
                })
            }, cx));
        if !on {
            return page.into_any_element();
        }

        let unlink = state.clone();
        let publish = state.clone();
        let plan: AnyElement = match &linked {
            Some(link) => div()
                .child(opt_note(
                    format!(
                        "This plan is on the server as {}. What is waiting to go, and whether the server agrees this is the latest version, are in History and Sync on the View tab.",
                        link.project
                    ),
                    cx,
                ))
                .child(self.shared_with(cx))
                .child(
                    opt_actions()
                        .child(Button::new("opt-unlink", "Unlink this plan from the server").on_click(
                            move |_, _, cx| unlink.edit(cx, |s| s.unlink_plan()),
                        ))
                        .child(opt_why(
                            "Nothing is removed from either side. This copy stops syncing and forgets how far it had read, which is what to do when the plan on the server turns out to be a different one.",
                            cx,
                        )),
                )
                .into_any_element(),
            None => div()
                .child(opt_note(
                    "This plan is on this machine only. Putting it on the server uploads it as it stands and shares it with whoever you give access to.",
                    cx,
                ))
                .child(match &cannot_publish {
                    Some(why) => opt_actions()
                        .child(Button::new("opt-publish", "Put this plan on the server").disabled(true))
                        .child(opt_why(why.clone(), cx)),
                    None => opt_actions().child(
                        Button::new("opt-publish", "Put this plan on the server")
                            .on_click(move |_, _, cx| crate::collaborate::publish(&publish, cx)),
                    ),
                })
                .into_any_element(),
        };

        page.child(sep(cx))
            .child(setting(
                "Identity provider URL",
                "The address you sign in at. Everything else about it, including where the browser goes, is read from its own discovery document. Whoever runs your Collaborate server issues this address; running your own means putting it here.",
                self.fields.issuer.clone(),
                cx,
            ))
            .child(setting(
                "Client ID",
                "How this copy identifies itself to the identity provider. Your provider issues it when the application is registered. It is not a password, and there is no client secret to fill in: this application signs in with PKCE, and a secret inside a program anyone can download is not a secret.",
                self.fields.client_id.clone(),
                cx,
            ))
            .child(setting(
                "AOP Collaborate server URL",
                "The server plans are kept and synced on. A separate address from the identity provider, and usually a separate machine: they go wrong one at a time. Whoever runs it gives you this address.",
                self.fields.server.clone(),
                cx,
            ))
            .child(sep(cx))
            .child(self.dunespan_options(cx))
            .child(sep(cx))
            .child(opt_head("This machine", true, cx))
            .child(self.account_card(cx))
            .children(match (working, message) {
                (Some(working), _) => Some(opt_note(working.waiting(), cx)),
                (None, Some(message)) => Some(opt_note(message, cx)),
                _ => None,
            })
            .child(sep(cx))
            .child(opt_head("This plan", true, cx))
            .child(plan)
            .into_any_element()
    }

    /// DuneSpan: connect with an address and a token, or disconnect.
    ///
    /// A token rather than a sign in, because DuneSpan has no OAuth client for
    /// desktop applications and offers a personal access token instead. The
    /// address is not a secret and is shown; the token is never shown again
    /// once it has been accepted, and is kept sealed to this machine beside
    /// the Alterion sign in rather than in the settings file.
    fn dunespan_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (connected, working, message) = {
            let s = state.read(cx);
            (
                s.dunespan.as_ref().map(|connection| connection.origin.clone()),
                s.working,
                s.dunespan_message.clone(),
            )
        };
        let busy = working.is_some();
        let page = div().child(opt_head("DuneSpan", true, cx));
        let page = match connected {
            Some(origin) => {
                let disconnect = state.clone();
                let open = state.clone();
                page.child(opt_note(
                    format!(
                        "Connected to DuneSpan at {origin}. Its PM projects open with File, then Open from DuneSpan, and sync, stream and keep your offline changes exactly as any shared plan does. Who is on a project's team is arranged on DuneSpan."
                    ),
                    cx,
                ))
                .child(
                    opt_actions()
                        .child(
                            Button::new("dunespan-open", "Open from DuneSpan")
                                .primary()
                                .on_click(move |_, _, cx| {
                                    open.edit(cx, |s| s.backstage = Some(BackstagePage::DuneSpan))
                                }),
                        )
                        .child(
                            Button::new("dunespan-disconnect", "Disconnect")
                                .disabled(busy)
                                .on_click(move |_, _, cx| disconnect.edit(cx, |s| s.disconnect_dunespan())),
                        )
                        .child(opt_why(
                            "Disconnecting forgets the token on this machine. It goes on working until you revoke it, on DuneSpan's PM projects page in the Desktop app panel.",
                            cx,
                        )),
                )
            }
            None => {
                let connect = state.clone();
                let origin = self.fields.dunespan_origin.clone();
                let token = self.fields.dunespan_token.clone();
                page.child(opt_note(
                    "Open the plans of your DuneSpan PM projects here, and work on them live with the rest of the project's team. Create a token on DuneSpan's PM projects page, in the Desktop app panel, and paste it below with the address you open DuneSpan at.",
                    cx,
                ))
                .child(setting(
                    "DuneSpan address",
                    "The address you open DuneSpan at in a browser, for example https://dunespan.example.com.",
                    self.fields.dunespan_origin.clone(),
                    cx,
                ))
                .child(setting(
                    "Desktop app token",
                    "Starts with dsp_pm_. It lets this copy open your PM projects and nothing else on DuneSpan, and you can revoke it there at any time. It is kept sealed to this machine, not in the settings file.",
                    self.fields.dunespan_token.clone(),
                    cx,
                ))
                .child(
                    opt_actions().child(
                        Button::new(
                            "dunespan-connect",
                            if working == Some(Working::ConnectingDuneSpan) { "Connecting..." } else { "Connect" },
                        )
                        .primary()
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            let typed_origin = origin.read(cx).text().to_string();
                            let typed_token = token.read(cx).text().to_string();
                            crate::collaborate::connect_dunespan(&connect, cx, typed_origin, typed_token);
                        }),
                    ),
                )
            }
        };
        page.children(message.map(|message| opt_note(message, cx))).into_any_element()
    }

    /// Open from DuneSpan: the PM projects this connection can open.
    ///
    /// Opening one is opening a shared plan, by the same path a link takes,
    /// so everything that happens after the press is what already happens.
    fn dunespan_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let state = self.state().clone();
        let (origin, projects, message, working) = {
            let s = state.read(cx);
            (
                s.dunespan.as_ref().map(|connection| connection.origin.clone()),
                s.dunespan_projects.clone(),
                s.dunespan_message.clone(),
                s.working,
            )
        };
        let head = div().child(title("Open from DuneSpan", cx));
        let Some(origin) = origin else {
            return head
                .child(hint(
                    "DuneSpan is not connected. Connect it in Options, under Alterion Collaborate, with the address you open it at and a token from its PM projects page.",
                    cx,
                ))
                .into_any_element();
        };
        let busy = working.is_some();
        let refresh = state.clone();
        let head = head
            .child(sub(format!("Projects on {origin}"), cx))
            .child(
                opt_actions()
                    .child(
                        Button::new("dunespan-refresh", "Refresh")
                            .disabled(busy)
                            .on_click(move |_, _, cx| crate::collaborate::list_dunespan(&refresh, cx)),
                    )
                    .child(opt_why(
                        "Projects are made, and teams changed, on DuneSpan. A plan you can only look at opens read only: your changes stay on this machine.",
                        cx,
                    )),
            )
            .children(message.map(|message| info_alert(message, cx)));

        let cell = move |d: Div| d.px(px(7.0)).py(px(5.0)).border_1().border_color(c.grid_line);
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
        let body = match projects {
            None => hint(
                if working == Some(Working::ListingDuneSpan) {
                    "Asking DuneSpan which projects you can open..."
                } else {
                    "Not read yet."
                },
                cx,
            )
            .into_any_element(),
            Some(projects) if projects.is_empty() => hint(
                "There are no PM projects here that you can open. Create one on DuneSpan, or ask to be added to a project's team, then press Refresh.",
                cx,
            )
            .into_any_element(),
            Some(projects) => div()
                .mt(px(12.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .flex()
                        .child(header("Project", None))
                        .child(header("What you can do", Some(132.0)))
                        .child(header("", Some(96.0))),
                )
                .children(projects.into_iter().map(|project| {
                    let state = state.clone();
                    let id = project.id.clone();
                    let name = if project.name.trim().is_empty() { project.id.clone() } else { project.name.clone() };
                    div()
                        .flex()
                        .child(cell(div()).flex_1().min_w_0().child(name))
                        .child(
                            cell(div())
                                .w(px(132.0))
                                .flex_none()
                                .child(crate::cloud::dunespan::role_words(&project.role)),
                        )
                        .child(
                            cell(div()).w(px(96.0)).flex_none().child(
                                Button::new(SharedString::from(format!("ds-open-{id}")), "Open")
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| {
                                        crate::collaborate::open_from_dunespan(&state, cx, id.clone())
                                    }),
                            ),
                        )
                }))
                .into_any_element(),
        };
        head.child(body).into_any_element()
    }

    /// Who a plan is shared with, and the only place any of it can be changed.
    ///
    /// **Why here and not in History and Sync.** That panel answers questions
    /// about the copy on screen: what is waiting to go, whether the server
    /// agrees this is the latest version, which version to go back to, and
    /// who happens to be looking at it right now. Those are all facts about a
    /// moment. Who has access is not a fact about a moment, it is an
    /// arrangement, and it is changed in the same breath as putting the plan
    /// on a server and taking it off again. History and Sync goes on saying
    /// who is *here*; this says who may *come*.
    ///
    /// **Addresses.** The server sends them to the owner and to nobody else,
    /// so an editor sees who is in the plan and not what their addresses are,
    /// and sees no pending invitations at all. What is not in the answer
    /// cannot be drawn.
    fn shared_with(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let state = self.state().clone();

        // Read the list when this page is opened on a plan it has not been
        // read for. Not kept fresh afterwards, on purpose: somebody else can
        // change the sharing from their own machine and nothing here would
        // hear about it, so a list that refreshed itself would only be wrong
        // less obviously. The Refresh button is how somebody asks again.
        let wanted = {
            let read = state.read(cx);
            let project = read.link.as_ref().map(|link| link.project.clone());
            (project.is_some() && project != read.sharing_for && read.sharing_blocked().is_none())
                .then_some(project)
                .flatten()
        };
        if let Some(project) = wanted
            && self.sharing_asked.as_ref() != Some(&project)
        {
            self.sharing_asked = Some(project);
            let asking = state.clone();
            cx.defer(move |cx| crate::collaborate::sharing(&asking, cx));
        }

        let (sharing, message, working, role, blocked) = {
            let s = state.read(cx);
            (s.sharing.clone(), s.sharing_message.clone(), s.working, s.invite_role.clone(), s.sharing_blocked())
        };
        let busy = working.is_some();

        // `.assign-table`: a header row and bordered cells.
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

        let mut page = div().child(sep(cx)).child(opt_head("Shared with", true, cx));
        page = match sharing {
            None => page.child(opt_note(
                match &blocked {
                    Some(why) => why.clone(),
                    None if busy => "Asking the server who this plan is shared with...".to_string(),
                    None => "Not read yet.".to_string(),
                },
                cx,
            )),
            Some(sharing) => {
                let owner = sharing.you_own_it();
                let you = sharing.you.clone();
                let owner_subject = sharing.owner.clone();
                let members = div()
                    .mt(px(12.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .child(header("Who", None))
                            .child(header("What they can do", Some(132.0)))
                            .when(owner, |row| row.child(header("", Some(96.0)))),
                    )
                    .children(sharing.members.iter().map(|member| {
                        let label = who_is(member, &owner_subject, &you);
                        let is_owner = member.subject == owner_subject;
                        let subject = member.subject.clone();
                        let removing = label.clone();
                        let state = state.clone();
                        div()
                            .flex()
                            .child(cell(div()).flex_1().min_w_0().child(label))
                            .child(cell(div()).w(px(132.0)).flex_none().child(what_they_can_do(&member.role)))
                            .when(owner, |row| {
                                // The owner is not offered a button that would
                                // refuse. A plan whose owner has been removed
                                // is one nobody can share and nobody can
                                // delete.
                                row.child(cell(div()).w(px(96.0)).flex_none().when(!is_owner, |d| {
                                    d.child(
                                        Button::new(SharedString::from(format!("rm-{subject}")), "Remove")
                                            .danger()
                                            .disabled(busy)
                                            .on_click(move |_, _, cx| {
                                                crate::collaborate::remove_member(
                                                    &state,
                                                    cx,
                                                    subject.clone(),
                                                    removing.clone(),
                                                )
                                            }),
                                    )
                                }))
                            })
                    }));

                let invites: AnyElement = match &sharing.invites {
                    // Null rather than empty, from a server that does not send
                    // other people's addresses to people who cannot act on
                    // them. Said plainly, because a heading with nothing under
                    // it reads as "nobody has been invited".
                    None => hint(
                        "Invitations that have not been taken up yet are shown to whoever made the plan and to nobody else.",
                        cx,
                    )
                    .into_any_element(),
                    Some(waiting) if waiting.is_empty() => {
                        hint("No invitations are waiting to be taken up.", cx).into_any_element()
                    }
                    Some(waiting) => div()
                        .child(
                            div()
                                .mt(px(14.0))
                                .mb(px(6.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Waiting to be taken up"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .child(header("Address", None))
                                        .child(header("Would be able to", Some(132.0)))
                                        .child(header("Invited", Some(96.0)))
                                        .child(header("", Some(96.0))),
                                )
                                .children(waiting.iter().map(|invitation| {
                                    let email = invitation.email.clone();
                                    let state = state.clone();
                                    div()
                                        .flex()
                                        .child(cell(div()).flex_1().min_w_0().child(invitation.email.clone()))
                                        .child(
                                            cell(div())
                                                .w(px(132.0))
                                                .flex_none()
                                                .child(what_they_can_do(&invitation.role)),
                                        )
                                        .child(cell(div()).w(px(96.0)).flex_none().child(invitation.sent_on.to_string()))
                                        .child(
                                            cell(div()).w(px(96.0)).flex_none().child(
                                                Button::new(SharedString::from(format!("wd-{email}")), "Withdraw")
                                                    .disabled(busy)
                                                    .on_click(move |_, _, cx| {
                                                        crate::collaborate::cancel_invite(&state, cx, email.clone())
                                                    }),
                                            ),
                                        )
                                })),
                        )
                        .into_any_element(),
                };

                let editor = state.clone();
                let viewer = state.clone();
                let invite = state.clone();
                page.child(opt_note(
                    if owner {
                        "You made this plan, so you decide who else can reach it. Invite somebody by their email address; they join the first time they open the plan while signed in with that address. Nobody is looked up: until they turn up holding their own sign in, this application knows nothing about the address you typed."
                    } else {
                        "Whoever made this plan decides who can reach it. Ask them to invite somebody, or to change what you can do here."
                    },
                    cx,
                ))
                .child(members)
                .child(invites)
                .when(owner, |page| {
                    page.child(sep(cx))
                        .child(
                            div()
                                .mb(px(8.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Invite somebody"),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .mb(px(14.0))
                                .child(div().flex_1().min_w_0().child(self.fields.invite.clone()))
                                // Two buttons rather than a list to choose
                                // from. There are two answers, and what each
                                // one means is shorter written out than
                                // explained underneath.
                                .child(
                                    Button::new("invite-editor", "Can edit")
                                        .kind(if role == "editor" {
                                            crate::controls::ButtonKind::Primary
                                        } else {
                                            crate::controls::ButtonKind::Normal
                                        })
                                        .on_click(move |_, _, cx| editor.edit(cx, |s| s.invite_role = "editor".into())),
                                )
                                .child(
                                    Button::new("invite-viewer", "Can only look")
                                        .kind(if role == "viewer" {
                                            crate::controls::ButtonKind::Primary
                                        } else {
                                            crate::controls::ButtonKind::Normal
                                        })
                                        .on_click(move |_, _, cx| viewer.edit(cx, |s| s.invite_role = "viewer".into())),
                                )
                                .child(
                                    Button::new("invite-go", "Invite")
                                        .primary()
                                        .disabled(busy)
                                        .on_click(move |_, _, cx| crate::collaborate::invite(&invite, cx)),
                                ),
                        )
                        .child(hint(
                            "The address has to be the one they sign in with, and their identity provider has to have confirmed it: an address nobody has confirmed is one anybody could have typed, so the server will not admit somebody on the strength of it. Send them the share link as well, so their copy knows which plan to ask for.",
                            cx,
                        ))
                })
            }
        };

        let refresh = state.clone();
        page.children(message.map(|message| opt_note(message, cx)))
            .child(match &blocked {
                Some(why) => opt_actions()
                    .child(Button::new("sharing-refresh", "Refresh").disabled(true))
                    .child(opt_why(why.clone(), cx)),
                None => opt_actions()
                    .child(
                        Button::new("sharing-refresh", "Refresh")
                            .on_click(move |_, _, cx| crate::collaborate::sharing(&refresh, cx)),
                    )
                    .child(opt_why(
                        "Read when this page opens, and not kept up to date afterwards. Somebody else can change this from their own machine and nothing here would hear about it.",
                        cx,
                    )),
            })
            .into_any_element()
    }

    /// Who this copy is signed in as, and the one place to do anything about
    /// it.
    ///
    /// A card rather than a paragraph, because "who am I signed in as" is a
    /// thing people look at rather than read. Everything that is true but
    /// reassuring lives under Details. Managing the account itself happens in
    /// the browser, at the provider: a desktop application that collects a
    /// password is a place credentials can be taken with nothing gained, so
    /// there is nothing to edit here, on purpose.
    fn account_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let state = self.state().clone();
        let (account, device, working, signed_in_at, manage, cannot_sign_in, issuer) = {
            let s = state.read(cx);
            (
                s.account.clone(),
                s.device.clone(),
                s.working,
                // Read off the session rather than off the settings: what
                // matters here is which provider this sign in actually came
                // from, which is not necessarily what the boxes above say.
                s.session_summary(),
                s.account_page_url(),
                s.sign_in_blocked(),
                s.idp_issuer.clone(),
            )
        };
        let shell = || {
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .px(px(16.0))
                .py(px(14.0))
                .mb(px(12.0))
                .bg(c.surface_2)
                .border_1()
                .border_color(c.line)
                .rounded(px(8.0))
        };
        let avatar = |nobody: bool| {
            div()
                .size(px(44.0))
                .flex_none()
                .rounded(px(999.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .bg(if nobody { c.surface_3 } else { c.accent_dim })
                .border_1()
                .border_color(if nobody { c.line } else { c.accent_line })
                .text_color(if nobody { c.ink_faint } else { c.accent_bright })
        };
        let who = |name: String, email: Option<String>| {
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name),
                )
                .children(email.map(|email| {
                    div()
                        .mt(px(2.0))
                        .text_size(px(11.5))
                        .text_color(c.ink_soft)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(email)
                }))
        };

        let Some(account) = account else {
            let sign_in = state.clone();
            let button = match (working, cannot_sign_in) {
                // The wait is the whole reason this state is drawn: a browser
                // opens somewhere else and this window looks asleep. A button
                // that says nothing gets pressed twice, and the second press
                // is a second sign in.
                (Some(Working::SigningIn), _) => {
                    Button::new("sign-in", "Waiting for your browser...").primary().disabled(true)
                }
                (_, Some(_)) => Button::new("sign-in", "Sign in with your browser").primary().disabled(true),
                (_, None) => Button::new("sign-in", "Sign in with your browser")
                    .primary()
                    .on_click(move |_, _, cx| crate::collaborate::sign_in(&sign_in, cx)),
            };
            let aside = match (working, cannot_sign_in) {
                (Some(Working::SigningIn), _) => "Your browser has opened. Finish signing in there and this window will carry on by itself.".to_string(),
                (_, Some(why)) => why.to_string(),
                (_, None) => format!("This opens your browser at {issuer}. Come back here when it says you are done."),
            };
            return div()
                .child(
                    shell()
                        .child(avatar(true).child(crate::icons::icon("account", 22.0, cx).text_color(c.ink_faint)))
                        .child(who(
                            "Not signed in".into(),
                            Some("Nothing leaves this machine until somebody signs in.".into()),
                        ))
                        .child(div().flex_none().flex().items_center().gap(px(8.0)).child(button)),
                )
                .child(opt_aside(aside, cx).ml(px(0.0)).mt(px(0.0)))
                .into_any_element();
        };

        let initials = account.initials();
        let face: AnyElement = match &account.picture {
            // Fetched by the image loader; nothing here waits on it, and the
            // initials stand in when it cannot be had. The address was
            // checked for a safe scheme where the claim was read.
            Some(url) => {
                let fallback = initials.clone();
                img(url.clone())
                    .size_full()
                    .with_fallback(move || {
                        div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(fallback.clone()).into_any_element()
                    })
                    .into_any_element()
            }
            // The ordinary case today: the provider serves no picture, so the
            // initials are the picture rather than a placeholder waiting for
            // one.
            None => div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials)
                .into_any_element(),
        };

        let busy = working.is_some();
        let manage_offered = manage.is_some();
        let open = state.clone();
        let refresh = state.clone();
        let sign_out = state.clone();
        let this = cx.entity().downgrade();
        let expanded = self.details_open;

        div()
            .child(
                shell()
                    .child(avatar(false).child(face))
                    .child(who(
                        account.name.clone(),
                        (!account.email.is_empty()).then(|| account.email.clone()),
                    ))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .children(manage.map(|url| {
                                Button::new("manage-account", "Manage account").primary().disabled(busy).on_click(
                                    move |_, _, cx| {
                                        // Handing an address to the desktop is
                                        // a spawn and no more: nothing here
                                        // goes near the network or waits for
                                        // the browser.
                                        match crate::cloud::oauth::open_in_browser(&url) {
                                            // Remembered, so that coming back
                                            // to this window is taken as "they
                                            // may have changed something" and
                                            // the details are read again.
                                            Ok(()) => open.edit(cx, |s| s.account_page_opened = true),
                                            Err(why) => open.edit(cx, |s| s.cloud_message = Some(why.to_string())),
                                        }
                                    },
                                )
                            }))
                            // A way to ask, rather than wait to be told.
                            // Opening this page already refreshes, and
                            // returning to the window usually does, but
                            // somebody who has just changed their picture in
                            // a browser wants a button, not a rule about when
                            // it happens by itself.
                            .child(Button::new("account-refresh", "Refresh").disabled(busy).on_click(move |_, _, cx| {
                                // Stamped here so the automatic triggers do
                                // not immediately ask again on top of this.
                                refresh.edit(cx, |s| s.account_checked_at = Some(web_time::Instant::now()));
                                crate::collaborate::refresh_account(&refresh, cx);
                            }))
                            // Reachable, and deliberately quieter than managing
                            // the account: signing out is the rarer of the two
                            // and the one nobody wants to press by accident.
                            .child(
                                Button::new("sign-out", "Sign out")
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| crate::collaborate::sign_out(&sign_out, cx)),
                            ),
                    ),
            )
            .when(manage_offered, |d| {
                d.child(
                    opt_aside(
                        "Your name, address and picture are changed on your account page, in your browser. This application never asks for your password.",
                        cx,
                    )
                    .ml(px(0.0))
                    .mt(px(0.0)),
                )
            })
            // Collapsed, because these are answers to questions nobody asks
            // twice.
            .child(
                div()
                    .mb(px(14.0))
                    .child(
                        div()
                            .id("acct-details")
                            .py(px(3.0))
                            .text_size(px(11.5))
                            .text_color(c.ink_soft)
                            .hover(move |s| s.text_color(c.ink))
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.details_open = !this.details_open;
                                    cx.notify();
                                });
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(crate::icons::icon(
                                if expanded { "caret-down" } else { "caret-right" },
                                11.0,
                                cx,
                            ))
                            .child("Details"),
                    )
                    .when(expanded, |d| {
                        let line = |text: String| {
                            div()
                                .mt(px(6.0))
                                .ml(px(14.0))
                                .max_w(px(560.0))
                                .text_size(px(11.0))
                                .line_height(px(17.0))
                                .text_color(c.ink_faint)
                                .child(text)
                        };
                        d.children(signed_in_at.map(|(at, until)| {
                            line(format!(
                                "Signed in at {at}. This pass lasts until {until}, and is renewed by itself before then."
                            ))
                        }))
                        .children(device.map(|device| {
                            line(format!(
                                "Tied to this machine ({device}), so the stored sign in is no use on another one. Replace the hardware and you simply sign in again."
                            ))
                        }))
                        .child(line(format!(
                            "Where the sign in is kept: {}",
                            crate::cloud::tokens::store().describe()
                        )))
                    }),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------- Keyboard

    /// Every command the keyboard can reach, bound or not.
    ///
    /// Listing the unbound ones is the point: a list of only what is already
    /// bound tells you what the keyboard does, not what it could do. The list
    /// is generated from the action table, so a command added later turns up
    /// here without anyone remembering to add it.
    fn opt_keyboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let keys = self.state().read(cx).keys.clone();
        let mono = cx.theme().mono.clone();
        let this = cx.entity().downgrade();
        let reset_all = self.state().clone();
        let reset_this = this.clone();

        let groups = Action::GROUPS.iter().enumerate().map(|(position, group)| {
            let actions: Vec<Action> = Action::ALL.iter().copied().filter(|a| a.group() == *group).collect();
            let count = actions.len();
            div()
                .when(position > 0, |d| d.mt(px(26.0)))
                .child(opt_head(*group, true, cx).mb(px(9.0)))
                .child(
                    div()
                        .border_1()
                        .border_color(c.line)
                        .rounded(px(6.0))
                        .overflow_hidden()
                        .children(actions.into_iter().enumerate().map(|(index, action)| {
                            let binding = keys.binding(action);
                            let listening = self.recording == Some(action);
                            let record = this.clone();
                            let clear = this.clone();
                            let reset = this.clone();
                            div()
                                .id(SharedString::from(format!("key-{action:?}")))
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .px(px(12.0))
                                .py(px(7.0))
                                .when(index + 1 < count, |r| r.border_b_1().border_color(c.line_soft))
                                .bg(if listening { c.accent_dim } else { gpui::transparent_black() })
                                .when(!listening, |r| r.hover(move |s| s.bg(c.hover)))
                                .child(div().flex_1().min_w_0().text_size(px(12.0)).text_color(c.ink).child(action.label()))
                                .when(keys.is_customised(action), |r| {
                                    r.child(
                                        div()
                                            .id(SharedString::from(format!("key-changed-{action:?}")))
                                            .flex_none()
                                            .px(px(7.0))
                                            .py(px(1.0))
                                            .border_1()
                                            .border_color(c.accent_line)
                                            .rounded(px(999.0))
                                            .text_size(px(9.5))
                                            .text_color(c.accent)
                                            .tooltip(crate::controls::Tooltip::text("Changed from the default"))
                                            .child("CHANGED"),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("key-bind-{action:?}")))
                                        .min_w(px(190.0))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .border_1()
                                        .border_color(if listening { c.accent } else { c.line })
                                        .rounded(px(5.0))
                                        .bg(c.surface_3)
                                        .text_size(px(11.5))
                                        .hover(move |s| s.border_color(c.accent_line))
                                        .on_click(move |_, _, cx| {
                                            let _ = record.update(cx, |this, cx| this.start_recording(action, cx));
                                        })
                                        .child(if listening {
                                            div().text_color(c.accent_bright).child("Press keys, Escape to cancel")
                                        } else if let Some(binding) = binding {
                                            div().font_family(mono.clone()).text_size(px(11.0)).text_color(c.ink).child(binding)
                                        } else {
                                            div().italic().text_color(c.ink_faint).child("Not assigned")
                                        }),
                                )
                                .child(
                                    Button::icon_only(SharedString::from(format!("key-clear-{action:?}")), "x")
                                        .icon_size(13.0)
                                        .tooltip("Remove this shortcut")
                                        .on_click(move |_, _, cx| {
                                            let _ = clear.update(cx, |this, cx| {
                                                this.stop_recording();
                                                this.shared.state.edit(cx, |s| s.keys.clear(action));
                                            });
                                        }),
                                )
                                .child(
                                    Button::icon_only(SharedString::from(format!("key-reset-{action:?}")), "undo")
                                        .icon_size(13.0)
                                        .tooltip("Put the default back")
                                        .on_click(move |_, _, cx| {
                                            let _ = reset.update(cx, |this, cx| {
                                                this.stop_recording();
                                                this.shared.state.edit(cx, |s| s.keys.reset(action));
                                            });
                                        }),
                                )
                        })),
                )
        });

        div()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(16.0))
                    .child(opt_head("Keyboard shortcuts", true, cx).mb(px(0.0)).flex_1())
                    .child(Button::new("keys-reset-all", "Reset all").on_click(move |_, _, cx| {
                        reset_all.edit(cx, |s| s.keys.reset_all());
                        let _ = reset_this.update(cx, |this, cx| {
                            this.stop_recording();
                            this.displaced = None;
                            cx.notify();
                        });
                    })),
            )
            .child(
                hint(
                    "Click a shortcut and press the keys you want. A key press already in use is taken from whatever had it.",
                    cx,
                )
                .mt(px(6.0))
                .mb(px(16.0)),
            )
            .children(self.displaced.map(|(taken, from)| {
                opt_note(format!("{} took that key press from {}, which now has none.", taken.label(), from.label()), cx)
            }))
            .children(groups)
            .into_any_element()
    }

    /// Wait for the next key press and bind it to `action`.
    ///
    /// The press is taken before the keymap sees it, which is exactly what
    /// lets a key that is already in use be captured instead of running.
    fn start_recording(&mut self, action: Action, cx: &mut Context<Self>) {
        self.displaced = None;
        self.recording = Some(action);
        if self.interceptor.is_none() {
            let this = cx.entity().downgrade();
            self.interceptor = Some(cx.intercept_keystrokes(move |event, _window, cx| {
                let Some(view) = this.upgrade() else { return };
                let Some(action) = view.read(cx).recording else { return };
                let keystroke = &event.keystroke;
                if keystroke.key == "escape" {
                    view.update(cx, |this, cx| {
                        this.recording = None;
                        cx.notify();
                    });
                    cx.stop_propagation();
                    return;
                }
                // A modifier on its own is not a shortcut, and is left to
                // pass so the next key can arrive with it held.
                let Some(pressed) = crate::keymap::shortcut_for(keystroke) else { return };
                let state = view.read(cx).shared.state.clone();
                let taken = state.edit(cx, |s| s.keys.bind(action, &pressed));
                view.update(cx, |this, cx| {
                    this.displaced = taken.map(|from| (action, from));
                    this.recording = None;
                    cx.notify();
                });
                cx.stop_propagation();
            }));
        }
        cx.notify();
    }

    /// Stop listening for a shortcut. The interceptor stays registered and
    /// does nothing while nothing is recording; it is dropped when the page is
    /// left, never from inside its own callback.
    fn stop_recording(&mut self) {
        self.recording = None;
    }
}

/// What to call a member on screen.
///
/// The address when there is one, which there is for anybody who came in by an
/// invitation and for nobody else. The subject is never shown: it is a UUID an
/// identity provider minted, it means nothing to the person reading it, and a
/// row labelled with one is a row nobody can safely press Remove on.
fn who_is(member: &crate::cloud::collab::Member, owner: &str, you: &str) -> String {
    if member.subject == you {
        return "You".to_string();
    }
    match member.email.as_deref() {
        Some(email) => email.to_string(),
        None if member.subject == owner => "Whoever made this plan".to_string(),
        // Reachable only for a membership that predates invitations, or one
        // written into the database by hand. Saying so is better than showing
        // an identifier that looks like it might mean something.
        None => "Somebody added before invitations existed".to_string(),
    }
}

/// A role, said as what it lets somebody do.
fn what_they_can_do(role: &str) -> &'static str {
    match role {
        "owner" => "Everything",
        "editor" => "Edit the plan",
        "viewer" => "Look, not change",
        _ => "Something this copy does not know",
    }
}

// --------------------------------------------------------------- rendering

impl Render for Backstage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (page, options_page) = {
            let s = self.state().read(cx);
            (s.backstage.unwrap_or(BackstagePage::Home), s.options_page)
        };
        if self.page != Some(page) {
            self.page = Some(page);
            self.options_page = None;
            if page != BackstagePage::Options || self.recording.is_none() {
                self.interceptor = None;
            }
            self.enter(page, cx);
        }
        // A workbook picked from Open lands here with its mapping showing,
        // whether or not this page was already up.
        if page == BackstagePage::Import
            && let Some(path) = self.state().update(cx, |s, _| s.import_request.take())
        {
            self.choose_spreadsheet(path);
        }
        if page == BackstagePage::Export && self.state().update(cx, |s, _| std::mem::take(&mut s.visual_reports_request)) {
            self.choose_format(Format::VisualReports, cx);
        }
        if page == BackstagePage::Options && self.options_page != Some(options_page) {
            self.options_page = Some(options_page);
            self.interceptor = None;
            self.enter_options(options_page, cx);
        }

        let c = *cx.colours();
        let nav = self.nav(page, cx);
        let body = match page {
            BackstagePage::Home => self.home(cx),
            BackstagePage::Info => self.info(cx),
            BackstagePage::New => self.new_page(cx),
            BackstagePage::Open | BackstagePage::Save | BackstagePage::SaveAs => {
                self.browser.clone().into_any_element()
            }
            BackstagePage::Print => self.print_page(cx),
            BackstagePage::Export => self.export_page(cx),
            BackstagePage::Import => self.import_page(cx),
            BackstagePage::DuneSpan => self.dunespan_page(cx),
            BackstagePage::About => self.about_page(cx),
            BackstagePage::Options => self.options_view(cx),
        };

        // The print page fills the window and scrolls its own columns, so the
        // preview can be as tall as there is room for; every other page is a
        // column that scrolls as a whole.
        let content = if page == BackstagePage::Print {
            div().size_full().pt(px(26.0)).px(px(40.0)).pb(px(40.0)).child(body).into_any_element()
        } else {
            div()
                .size_full()
                .relative()
                .child(
                    div()
                        .id("bs-body")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .pt(px(26.0))
                        .px(px(40.0))
                        .pb(px(40.0))
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .child(Scrollbar::vertical("bs-scrollbar", self.scroll.clone())),
                )
                .into_any_element()
        };

        // The File menu covers the whole window, title bar included, so its
        // navigation runs from the top edge to the bottom. The strip above
        // the page keeps what the title bar did: drag to move, double click
        // to maximise, and the window buttons.
        let strip = div()
            .h(px(metrics::TITLE_BAR_H))
            .flex_none()
            .flex()
            .items_center()
            .child(crate::chrome::drag_region(div()))
            .when(!crate::chrome::platform_draws_buttons(), |strip| {
                strip.child(crate::chrome::window_buttons(crate::workspace::guarded_quit(self.state()), window, cx))
            });
        let nav = div()
            .h_full()
            .flex_none()
            // Room for the traffic lights, which macOS draws over this corner.
            .when(crate::chrome::platform_draws_buttons(), |nav| nav.pt(px(metrics::TITLE_BAR_H)))
            .child(nav);
        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(strip)
            .child(div().flex_1().min_h_0().child(content));

        div()
            .id("backstage")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .bg(c.bg)
            .text_color(c.ink)
            .occlude()
            // Nothing behind the File menu answers a right click.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(nav)
            .child(content)
    }
}

// ------------------------------------------------------------- the browser

/// What a file browser is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browse {
    /// The Open page: a file is opened through the unsaved work guard.
    Open,
    /// The Save As page: a file sets the name, and Save writes.
    Save,
    /// Borrowed by another page: a file is handed over as
    /// [`BrowserEvent::Picked`] and the page it sits in supplies its own
    /// heading.
    Pick,
}

/// What a borrowed browser tells whoever holds it.
#[derive(Debug, Clone)]
pub enum BrowserEvent {
    Picked(PathBuf),
}

/// A minimal file browser so Open and Save As work without a native dialog.
///
/// The Import page borrows it in [`Browse::Pick`], so that a file visible on
/// the Open page is visible on the Import page as well. `accept` narrows the
/// list to particular extensions for a caller that wants something Open
/// cannot open, such as a holiday calendar; Change Working Time borrows it
/// that way, which is why this is public.
pub struct FileBrowser {
    shared: Shared,
    mode: Browse,
    accept: Option<Vec<String>>,
    dir: PathBuf,
    folder: Entity<TextInput>,
    filename: Entity<TextInput>,
    /// The folder's contents, read when the folder changes rather than on
    /// every frame.
    listing: Option<(PathBuf, Listing)>,
    /// Where the listing is scrolled, so the scrollbar beside it can show
    /// and move it.
    scroll: UniformListScrollHandle,
}

/// A folder's entries: the name shown, the path, and whether it is a folder.
type Listing = Rc<Vec<(String, PathBuf, bool)>>;

impl EventEmitter<BrowserEvent> for FileBrowser {}

/// The height of one row of the listing.
const BROWSER_ROW: f32 = 36.0;

/// Roughly what the page puts above and below the listing: title, recent
/// plans, the folder row and the notes under it.
const BROWSER_CHROME: f32 = 330.0;

/// The listing never shrinks below this, however small the window.
const BROWSER_MIN: f32 = 216.0;

impl FileBrowser {
    pub fn new(
        shared: &Shared,
        mode: Browse,
        accept: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = field("", window, cx, |this: &mut Self, text, typed, _, cx| {
            if typed == Typed::Settled {
                let candidate = PathBuf::from(text);
                if alterion_fs::is_dir(&candidate) && candidate != this.dir {
                    this.go(candidate, cx);
                }
            }
        });
        // Enter saves, as it did, through the subscription below; the focus
        // merely leaving the box does not, so nothing is done here.
        let filename = field("", window, cx, |_: &mut Self, _, _, _, _| {});
        let mut this = Self {
            shared: shared.clone(),
            mode,
            accept,
            dir: documents_dir(),
            folder,
            filename,
            listing: None,
            scroll: UniformListScrollHandle::new(),
        };
        cx.subscribe(&this.filename, |this, _, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Submit {
                this.save(cx);
            }
        })
        .detach();
        this.reset(mode, cx);
        this
    }

    /// Start again from where the plan lives, as the old component did each
    /// time it was mounted.
    pub fn reset(&mut self, mode: Browse, cx: &mut Context<Self>) {
        self.mode = mode;
        let (dir, name) = {
            let s = self.shared.state.read(cx);
            (
                s.file_path.as_ref().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(documents_dir),
                s.file_path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| s.project.name.clone()),
            )
        };
        fill(&self.filename.clone(), name, cx);
        self.go(dir, cx);
    }

    /// Narrow the listing to these extensions, or widen it again with `None`.
    pub fn accept(&mut self, accept: Option<Vec<String>>, cx: &mut Context<Self>) {
        self.accept = accept;
        self.listing = None;
        cx.notify();
    }

    fn go(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        fill(&self.folder.clone(), dir.display().to_string(), cx);
        self.dir = dir;
        self.listing = None;
        cx.notify();
    }

    /// Folders first, then the files this browser offers, both by name.
    fn listing(&mut self) -> Rc<Vec<(String, PathBuf, bool)>> {
        if let Some((dir, list)) = &self.listing
            && *dir == self.dir
        {
            return list.clone();
        }
        let saving = self.mode == Browse::Save;
        let mut folders = Vec::new();
        let mut files = Vec::new();
        if let Ok(entries) = alterion_fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let offered = match &self.accept {
                    Some(wanted) => path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| wanted.iter().any(|want| extension.eq_ignore_ascii_case(want))),
                    None => crate::state::offered_in_browser(&path, saving),
                };
                if alterion_fs::is_dir(&path) {
                    folders.push((name, path, true));
                } else if offered {
                    files.push((name, path, false));
                }
            }
        }
        folders.sort_by_key(|a| a.0.to_lowercase());
        files.sort_by_key(|a| a.0.to_lowercase());
        folders.extend(files);
        let list = Rc::new(folders);
        self.listing = Some((self.dir.clone(), list.clone()));
        list
    }

    /// Write the plan to the folder under the typed name.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.mode != Browse::Save {
            return;
        }
        let name = self.filename.read(cx).text().trim().to_string();
        let name = if name.is_empty() { "Project1".to_string() } else { name };
        let target = self.dir.join(name);
        // A name ending in .mpp is a request for Microsoft Project's format,
        // and .mpt for its template, which are exports: the plan keeps its own
        // file, so nothing here changes which file Save writes to next. A
        // template saved this way keeps everything, as Project's does with
        // its Save As Template boxes left clear.
        if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mpp")) {
            export_mpp(&self.shared.state, target, None, cx);
            return;
        }
        if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mpt")) {
            export_mpp(&self.shared.state, target, Some(TemplateScrub::default()), cx);
            return;
        }
        // Ask before writing over somebody's file. `save_to` writes without
        // looking, so Save As silently replaced whatever was already there,
        // which is the kind of loss nobody notices until they need the file.
        if alterion_fs::path_exists(&target) {
            let beside = crate::state::free_name_beside(&target).unwrap_or_else(|| target.clone());
            self.shared.state.edit(cx, |s| s.dialog = Some(Dialog::ConfirmOverwrite { path: target, beside }));
            return;
        }
        self.shared.state.edit(cx, |s| s.save_to(target));
    }
}

/// Project XML gets its own glyph so it is obvious what a row is.
fn glyph_for(path: &std::path::Path) -> &'static str {
    match path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("xml") | Some("mpp") => "export",
        _ => "new",
    }
}

impl Render for FileBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let embedded = self.mode == Browse::Pick;
        let saving = self.mode == Browse::Save;
        let recent = self.shared.state.read(cx).recent.clone();
        let list = self.listing();
        let this = cx.entity().downgrade();

        let row = move |d: Stateful<Div>| {
            d.flex()
                .items_center()
                .gap(px(12.0))
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(4.0))
                .w_full()
                .text_color(c.ink)
                .hover(move |s| s.bg(c.hover))
        };

        let recent_list = (!saving && !embedded && !recent.is_empty()).then(|| {
            div()
                .child(sub("Recent", cx))
                .child(div().max_w(px(680.0)).children(recent.iter().enumerate().map(|(index, entry)| {
                    let path = entry.path.clone();
                    let state = self.shared.state.clone();
                    row(div().id(("recent-row", index)))
                        .on_click(move |_, _, cx| state.edit(cx, |s| s.guard(PendingAction::Open(path.clone()))))
                        .child(crate::icons::icon("open", 22.0, cx).text_color(c.accent).flex_none())
                        .child(
                            div()
                                .min_w_0()
                                .child(div().text_size(px(13.0)).child(entry.name.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(c.ink_faint)
                                        .child(entry.path.display().to_string()),
                                ),
                        )
                })))
        });

        let up = this.clone();
        let home = this.clone();
        let roots = crate::state::browser_roots();
        let mut folder_row = field_row("Folder", cx)
            .child(div().flex_1().min_w_0().child(self.folder.clone()))
            .child(Button::new("browse-up", "Up").on_click(move |_, _, cx| {
                let _ = up.update(cx, |this, cx| {
                    if let Some(parent) = this.dir.parent().map(PathBuf::from) {
                        this.go(parent, cx);
                    }
                });
            }))
            // Home, because the folder box can be typed into and walked out
            // of, and there should always be one press back to somewhere with
            // plans in it.
            .child(Button::new("browse-home", "Home").on_click(move |_, _, cx| {
                let _ = home.update(cx, |this, cx| this.go(documents_dir(), cx));
            }));
        // In the browser the folders here are the page's own disk, so a plan
        // on the person's computer has to be brought onto it first: it is
        // copied into this folder and, when it is one this browser opens,
        // opened.
        #[cfg(target_family = "wasm")]
        if !saving {
            let upload = this.clone();
            folder_row = folder_row.child(
                Button::new("browse-upload", "Upload\u{2026}").icon("open").on_click(move |_, _, cx| {
                    let picked = alterion_shell::web::pick_file("");
                    let _ = upload.update(cx, |_, cx| {
                        cx.spawn(async move |this, cx| {
                            let Some((name, bytes)) = picked.await else { return };
                            let _ = this.update(cx, |this, cx| {
                                let path = this.dir.join(&name);
                                if let Err(why) = alterion_fs::write(&path, &bytes) {
                                    crate::applog::applog!("upload: {name} not kept: {why}");
                                    return;
                                }
                                this.listing = None;
                                cx.notify();
                                if crate::state::offered_in_browser(&path, false) {
                                    let state = this.shared.state.clone();
                                    state.edit(cx, |s| s.guard(PendingAction::Open(path)));
                                }
                            });
                        })
                        .detach();
                    });
                }),
            );
        }
        // Empty on any platform with a single root. On Windows the parent of
        // `C:\` is nothing, so without these a plan on another drive cannot be
        // navigated to at all.
        for (index, (label, root)) in roots.into_iter().enumerate() {
            let to = this.clone();
            folder_row = folder_row.child(Button::new(("browse-root", index), label).on_click(move |_, _, cx| {
                let _ = to.update(cx, |this, cx| this.go(root.clone(), cx));
            }));
        }

        let save_row = saving.then(|| {
            let save = this.clone();
            div()
                .child(
                    field_row("File name", cx)
                        .child(div().flex_1().min_w_0().child(self.filename.clone()))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(c.ink_faint)
                                .child(format!(".{}", persist::FILE_EXTENSION)),
                        ),
                )
                .child(field_row("", cx).child(Button::new("browse-save", "Save").primary().on_click(
                    move |_, _, cx| {
                        let _ = save.update(cx, |this, cx| this.save(cx));
                    },
                )))
        });

        let count = list.len();
        // The listing takes the height the window leaves it. A fixed 320 px
        // showed nine rows with no scrollbar, so folders that sort late
        // (any name in Japanese, for one) looked as if they were missing.
        let room = (f32::from(window.viewport_size().height) - BROWSER_CHROME).max(BROWSER_MIN);
        let height = (count as f32 * BROWSER_ROW).min(room);
        let shown = list.clone();
        let mode = self.mode;
        let state = self.shared.state.clone();
        let files = uniform_list("browse-list", count, move |range, _, cx| {
            range
                .map(|index| {
                    let (name, path, is_dir) = shown[index].clone();
                    let target = path.clone();
                    let this = this.clone();
                    let state = state.clone();
                    let glyph = if is_dir { "folder" } else { glyph_for(&path) };
                    row(div().id(("browse-row", index)))
                        .h(px(BROWSER_ROW))
                        .on_click(move |_, _, cx| {
                            if is_dir {
                                let _ = this.update(cx, |this, cx| this.go(target.clone(), cx));
                                return;
                            }
                            match mode {
                                Browse::Pick => {
                                    let _ = this.update(cx, |_, cx| cx.emit(BrowserEvent::Picked(target.clone())));
                                }
                                Browse::Save => {
                                    let stem = target
                                        .file_stem()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let _ = this.update(cx, |this, cx| fill(&this.filename.clone(), stem, cx));
                                }
                                Browse::Open => {
                                    state.edit(cx, |s| s.guard(PendingAction::Open(target.clone())))
                                }
                            }
                        })
                        .child(crate::icons::icon(glyph, 20.0, cx).text_color(c.accent))
                        .child(div().text_size(px(13.0)).child(name))
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .h(px(height))
        .flex_1();
        let base = self.scroll.0.borrow().base_handle.clone();
        let files = div()
            .flex()
            .max_w(px(692.0))
            .child(files)
            .child(div().w(px(12.0)).h(px(height)).child(Scrollbar::vertical("browse-bar", base)));

        div()
            .when(!embedded, |d| {
                d.child(title(if saving { "Save As" } else { "Open" }, cx))
                    .children(alterion_shell::backstage::confirmation(self.shared.state.read(cx).backstage_message.clone(), cx))
            })
            .children(recent_list)
            .when(!embedded, |d| d.child(sub("Browse", cx)))
            .child(folder_row)
            .children(save_row)
            .child(div().mt(px(10.0)).child(files))
            .when(!embedded, |d| {
                let mut text = format!(
                    "{APP_NAME} plans are stored as .{} files, a compact binary container.",
                    persist::FILE_EXTENSION
                );
                if saving {
                    text.push_str(
                        "\nEnd the name with .mpp to write a Microsoft Project file instead, or .mpt for a Project template. Views, hyperlinks and custom field names are not saved in .mpp; use XML for a complete copy.",
                    );
                } else {
                    text.push_str(&format!(
                        "\nMicrosoft Project plans open here too, both .mpp and XML Format (*.xml). They come in as a new plan, so use Save As to keep one as a .{} file.",
                        persist::FILE_EXTENSION
                    ));
                }
                d.child(hint(text, cx))
            })
    }
}

// --------------------------------------------------------- the print sheets

/// Reading back the document `aop_core::pdf` writes, so the preview can draw
/// exactly what the printer is sent.
///
/// Not a PDF reader. It understands the dozen operators that module emits
/// (colours, line widths, rectangles, straight paths, and single lines of
/// text) in the uncompressed streams it writes, and anything else is skipped.
/// That narrowness is safe because the bytes only ever come from that one
/// writer in the same build.
mod sheets {
    use gpui::{
        App, Bounds, Hsla, Pixels, SharedString, TextAlign, TextRun, Window, fill, font, point, px, size,
    };

    type Rgb = (f32, f32, f32);

    pub enum Op {
        Fill { paths: Vec<Vec<(f32, f32)>>, colour: Rgb },
        Stroke { paths: Vec<Vec<(f32, f32)>>, colour: Rgb, width: f32 },
        Text { x: f32, y: f32, size: f32, bold: bool, colour: Rgb, text: String },
    }

    /// Every page of a document, in points, origin at the bottom left.
    pub struct Document {
        pub width: f32,
        pub height: f32,
        pub pages: Vec<Vec<Op>>,
    }

    pub fn read(bytes: &[u8]) -> Document {
        let (width, height) = media_box(bytes).unwrap_or((842.0, 595.0));
        let mut pages = Vec::new();
        let mut at = 0;
        while let Some(start) = find(bytes, b"stream\n", at) {
            let body = start + b"stream\n".len();
            let Some(end) = find(bytes, b"endstream", body) else { break };
            pages.push(operators(&bytes[body..end]));
            at = end + b"endstream".len();
        }
        Document { width, height, pages }
    }

    fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
        haystack.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
    }

    fn media_box(bytes: &[u8]) -> Option<(f32, f32)> {
        let start = find(bytes, b"/MediaBox [", 0)? + b"/MediaBox [".len();
        let end = find(bytes, b"]", start)?;
        let numbers: Vec<f32> = std::str::from_utf8(&bytes[start..end])
            .ok()?
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        match numbers.as_slice() {
            [x0, y0, x1, y1] => Some((x1 - x0, y1 - y0)),
            _ => None,
        }
    }

    enum Token {
        Number(f32),
        Name(String),
        Text(String),
        Operator(String),
    }

    fn tokens(stream: &[u8]) -> Vec<Token> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < stream.len() {
            let b = stream[i];
            if b.is_ascii_whitespace() {
                i += 1;
            } else if b == b'(' {
                // A literal string: nested brackets balance, and a backslash
                // escapes the next character. Bytes are Latin-1, which is how
                // the writer encoded them.
                let mut depth = 1;
                let mut text = String::new();
                i += 1;
                while i < stream.len() && depth > 0 {
                    let b = stream[i];
                    match b {
                        b'\\' if i + 1 < stream.len() => {
                            i += 1;
                            if stream[i].is_ascii_digit() {
                                // Up to three octal digits, which is how a
                                // byte outside printable ASCII is written.
                                let mut value = 0u32;
                                let mut digits = 0;
                                while digits < 3 && i < stream.len() && (b'0'..=b'7').contains(&stream[i]) {
                                    value = value * 8 + u32::from(stream[i] - b'0');
                                    i += 1;
                                    digits += 1;
                                }
                                i -= 1;
                                text.push(char::from_u32(value & 0xff).unwrap_or('?'));
                            } else {
                                text.push(match stream[i] {
                                    b'n' => '\n',
                                    b'r' => '\r',
                                    b't' => '\t',
                                    other => other as char,
                                });
                            }
                        }
                        b'(' => {
                            depth += 1;
                            text.push('(');
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                text.push(')');
                            }
                        }
                        other => text.push(other as char),
                    }
                    i += 1;
                }
                out.push(Token::Text(text));
            } else {
                let start = i;
                while i < stream.len() && !stream[i].is_ascii_whitespace() && stream[i] != b'(' {
                    i += 1;
                }
                let word = String::from_utf8_lossy(&stream[start..i]).to_string();
                if let Some(name) = word.strip_prefix('/') {
                    out.push(Token::Name(name.to_string()));
                } else if let Ok(number) = word.parse::<f32>() {
                    out.push(Token::Number(number));
                } else {
                    out.push(Token::Operator(word));
                }
            }
        }
        out
    }

    fn operators(stream: &[u8]) -> Vec<Op> {
        let mut ops = Vec::new();
        let mut numbers: Vec<f32> = Vec::new();
        let mut name = String::new();
        let mut text = String::new();
        let mut fill_colour: Rgb = (0.0, 0.0, 0.0);
        let mut stroke_colour: Rgb = (0.0, 0.0, 0.0);
        let mut line_width = 1.0;
        let mut paths: Vec<Vec<(f32, f32)>> = Vec::new();
        let (mut font_size, mut bold, mut at) = (10.0, false, (0.0, 0.0));
        // The current transformation, as scale and offset: Page Setup's
        // scaling draws the view through one `cm`, inside a `q` and `Q`.
        // Nothing the writer makes rotates or skews, so four numbers are
        // the whole of it.
        let mut ctm: (f32, f32, f32, f32) = (1.0, 1.0, 0.0, 0.0);
        let mut saved: Vec<(f32, f32, f32, f32)> = Vec::new();
        let place = |ctm: (f32, f32, f32, f32), x: f32, y: f32| (ctm.0 * x + ctm.2, ctm.1 * y + ctm.3);
        let last3 = |n: &[f32]| -> Option<Rgb> {
            let k = n.len();
            (k >= 3).then(|| (n[k - 3], n[k - 2], n[k - 1]))
        };
        for token in tokens(stream) {
            match token {
                Token::Number(n) => numbers.push(n),
                Token::Name(n) => name = n,
                Token::Text(t) => text = t,
                Token::Operator(op) => {
                    let k = numbers.len();
                    match op.as_str() {
                        "rg" => fill_colour = last3(&numbers).unwrap_or(fill_colour),
                        "RG" => stroke_colour = last3(&numbers).unwrap_or(stroke_colour),
                        "w" if k >= 1 => line_width = numbers[k - 1] * ctm.0,
                        "q" => saved.push(ctm),
                        "Q" => ctm = saved.pop().unwrap_or((1.0, 1.0, 0.0, 0.0)),
                        "cm" if k >= 6 => {
                            let (a, d, e, f) = (numbers[k - 6], numbers[k - 3], numbers[k - 2], numbers[k - 1]);
                            ctm = (ctm.0 * a, ctm.1 * d, ctm.0 * e + ctm.2, ctm.1 * f + ctm.3);
                        }
                        "re" if k >= 4 => {
                            let (x, y, w, h) = (numbers[k - 4], numbers[k - 3], numbers[k - 2], numbers[k - 1]);
                            let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
                            paths.push(corners.iter().map(|&(x, y)| place(ctm, x, y)).collect());
                        }
                        "m" if k >= 2 => paths.push(vec![place(ctm, numbers[k - 2], numbers[k - 1])]),
                        "l" if k >= 2 => {
                            if let Some(path) = paths.last_mut() {
                                path.push(place(ctm, numbers[k - 2], numbers[k - 1]));
                            }
                        }
                        "h" => {
                            if let Some(path) = paths.last_mut()
                                && let Some(first) = path.first().copied()
                            {
                                path.push(first);
                            }
                        }
                        "f" | "F" | "f*" => {
                            ops.push(Op::Fill { paths: std::mem::take(&mut paths), colour: fill_colour })
                        }
                        "S" => ops.push(Op::Stroke {
                            paths: std::mem::take(&mut paths),
                            colour: stroke_colour,
                            width: line_width,
                        }),
                        "n" => paths.clear(),
                        "Tf" if k >= 1 => {
                            font_size = numbers[k - 1] * ctm.0;
                            bold = name == "F2";
                        }
                        "Td" if k >= 2 => at = place(ctm, numbers[k - 2], numbers[k - 1]),
                        "BT" => at = (0.0, 0.0),
                        "Tj" => ops.push(Op::Text {
                            x: at.0,
                            y: at.1,
                            size: font_size,
                            bold,
                            colour: fill_colour,
                            text: std::mem::take(&mut text),
                        }),
                        _ => {}
                    }
                    numbers.clear();
                }
            }
        }
        ops
    }

    fn colour((r, g, b): Rgb) -> Hsla {
        gpui::Rgba { r, g, b, a: 1.0 }.into()
    }

    /// Draw one page into `bounds`, on white, scaled to fit its width.
    pub fn paint(
        document: &Document,
        index: usize,
        bounds: Bounds<Pixels>,
        family: &SharedString,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Paper is white whatever the theme: this is the sheet as it will
        // come out of the printer.
        window.paint_quad(fill(bounds, gpui::white()));
        let Some(page) = document.pages.get(index) else { return };
        let scale = f32::from(bounds.size.width) / document.width.max(1.0);
        let to_screen = |(x, y): (f32, f32)| {
            point(bounds.left() + px(x * scale), bounds.top() + px((document.height - y) * scale))
        };
        for op in page {
            match op {
                Op::Fill { paths, colour: rgb } => {
                    for path in paths {
                        // A rectangle is the common case and paints crisply
                        // as a quad; anything else goes through a path.
                        if path.len() == 4 && path[0].1 == path[1].1 && path[1].0 == path[2].0 {
                            let a = to_screen(path[0]);
                            let b = to_screen(path[2]);
                            let origin = point(a.x.min(b.x), a.y.min(b.y));
                            let extent = size((a.x - b.x).abs(), (a.y - b.y).abs());
                            window.paint_quad(fill(Bounds { origin, size: extent }, colour(*rgb)));
                        } else if path.len() >= 3 {
                            let mut builder = gpui::PathBuilder::fill();
                            builder.move_to(to_screen(path[0]));
                            for p in &path[1..] {
                                builder.line_to(to_screen(*p));
                            }
                            builder.close();
                            if let Ok(built) = builder.build() {
                                window.paint_path(built, colour(*rgb));
                            }
                        }
                    }
                }
                Op::Stroke { paths, colour: rgb, width } => {
                    for path in paths.iter().filter(|p| p.len() >= 2) {
                        let mut builder = gpui::PathBuilder::stroke(px((width * scale).max(0.5)));
                        builder.move_to(to_screen(path[0]));
                        for p in &path[1..] {
                            builder.line_to(to_screen(*p));
                        }
                        if let Ok(built) = builder.build() {
                            window.paint_path(built, colour(*rgb));
                        }
                    }
                }
                Op::Text { x, y, size: points, bold, colour: rgb, text } => {
                    let font_size = px((points * scale).max(1.0));
                    let mut face = font(family.clone());
                    if *bold {
                        face.weight = gpui::FontWeight::BOLD;
                    }
                    let run = TextRun {
                        len: text.len(),
                        font: face,
                        color: colour(*rgb),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(text.clone().into(), font_size, &[run], None);
                    // The writer gives the baseline; a line is painted from
                    // its top, so it is lifted by roughly the ascent.
                    let base = to_screen((*x, *y));
                    let origin = point(base.x, base.y - font_size * 0.8);
                    let _ = shaped.paint(origin, font_size, TextAlign::Left, None, window, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PDF written from the File menu says so where the File menu is: the
    /// report was "it does not save", and the file had been written all along
    /// with only the status bar, under the File menu, saying so.
    #[gpui::test]
    fn an_exported_pdf_is_announced_over_the_file_menu(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("aop-export-announced-{}", std::process::id()));
        let _ = alterion_fs::remove_dir_all(&dir);
        let state = cx.new(|_| {
            let mut state = AppState::new();
            let (_, project) = build_previews().into_iter().next().expect("a template");
            state.project = project;
            state.backstage = Some(BackstagePage::Export);
            state
        });
        let target = dir.join("plan.pdf");
        cx.update(|cx| {
            export(&state, Format::Pdf, target.clone(), PrintOptions::default(), TemplateScrub::default(), cx)
        });

        let saved = state.read_with(cx, |s, _| s.saved.clone()).expect("the save is announced");
        assert_eq!(saved.path, target);
        assert_eq!(saved.file_name(), "plan.pdf");
        assert!(saved.is_fresh(), "the Save button reads Saved for a moment");
        assert!(state.read_with(cx, |s, _| s.dialog.is_none()), "no error dialog for a save that worked");
        let bytes = alterion_fs::read(&target).expect("the file is there");
        assert!(bytes.starts_with(b"%PDF-"), "a PDF, not something else with the extension");
        let _ = alterion_fs::remove_dir_all(&dir);
    }

    /// Save As XPS writes an XPS package, the PDF's pages with the font in it.
    #[gpui::test]
    fn an_exported_xps_is_a_package_with_its_font(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("aop-export-xps-{}", std::process::id()));
        let _ = alterion_fs::remove_dir_all(&dir);
        let state = cx.new(|_| {
            let mut state = AppState::new();
            let (_, project) = build_previews().into_iter().next().expect("a template");
            state.project = project;
            state
        });
        let target = dir.join("plan.xps");
        cx.update(|cx| export(&state, Format::Xps, target.clone(), PrintOptions::default(), TemplateScrub::default(), cx));
        assert!(state.read_with(cx, |s, _| s.dialog.is_none()), "no error dialog");
        let bytes = alterion_fs::read(&target).expect("the file there");
        assert!(bytes.starts_with(b"PK\x03\x04"), "a zip package");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("FixedDocumentSequence.fdseq") && text.contains(".odttf"));
        let _ = alterion_fs::remove_dir_all(&dir);
    }

    /// A save that fails is a dialog, and nothing claims it worked.
    #[gpui::test]
    fn a_pdf_that_cannot_be_written_says_why(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        // A file where the folder would have to be.
        let blocker = std::env::temp_dir().join(format!("aop-export-blocked-{}", std::process::id()));
        alterion_fs::write(&blocker, b"not a folder").expect("written");
        cx.update(|cx| {
            export(&state, Format::Pdf, blocker.join("plan.pdf"), PrintOptions::default(), TemplateScrub::default(), cx)
        });
        assert!(state.read_with(cx, |s, _| s.saved.is_none()));
        assert!(state.read_with(cx, |s, _| matches!(&s.dialog, Some(Dialog::Message { title, .. }) if title == "Could not export")));
        let _ = alterion_fs::remove_file(&blocker);
    }

    /// The preview is only worth having if it reads back the document the
    /// printer is sent: one drawn page per printed page, with the plan's words
    /// on them.
    #[test]
    fn the_preview_reads_every_page_the_printer_is_sent() {
        let (_, project) = build_previews()
            .into_iter()
            .max_by_key(|(spec, _)| spec.task_count())
            .expect("a template");
        let options = PrintOptions::default();
        let bytes = aop_core::pdf::render(&project, &options);
        let read = sheets::read(&bytes);
        assert_eq!(read.pages.len(), aop_core::pdf::page_count(&project, &options));
        assert!(read.width > read.height, "landscape by default");
        let words: Vec<&str> = read
            .pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                sheets::Op::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            project.tasks.iter().take(3).all(|task| words.iter().any(|w| w.contains(task.name.as_str()))),
            "the task names are on the page"
        );
        assert!(read.pages.iter().flatten().any(|op| matches!(op, sheets::Op::Fill { .. })));
    }

    #[test]
    fn the_preview_draws_a_scaled_page_at_the_size_it_prints() {
        // Page Setup's scaling draws the view through a transformation; the
        // preview has to apply it, or a page printed at half size would be
        // previewed at full size and run off the sheet.
        let stream = b"q\n0.5 0 0 0.5 20 30 cm\nBT\n/F1 10 Tf\n100 200 Td\n(Scaled) Tj\nET\n0 0 10 10 re\nf\nQ\nBT\n/F1 8 Tf\n5 5 Td\n(Plain) Tj\nET\n";
        let mut document = b"/MediaBox [0 0 842 595]\nstream\n".to_vec();
        document.extend_from_slice(stream);
        document.extend_from_slice(b"endstream");
        let read = sheets::read(&document);
        let ops = &read.pages[0];
        let texts: Vec<(f32, f32, f32, &str)> = ops
            .iter()
            .filter_map(|op| match op {
                sheets::Op::Text { x, y, size, text, .. } => Some((*x, *y, *size, text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec![(70.0, 130.0, 5.0, "Scaled"), (5.0, 5.0, 8.0, "Plain")]);
        let square = ops.iter().find_map(|op| match op {
            sheets::Op::Fill { paths, .. } => paths.first().cloned(),
            _ => None,
        });
        assert_eq!(square.unwrap()[2], (25.0, 35.0));
    }

    #[test]
    fn a_role_is_said_as_what_it_lets_somebody_do() {
        assert_eq!(what_they_can_do("viewer"), "Look, not change");
        assert_eq!(what_they_can_do("nonsense"), "Something this copy does not know");
    }
}

