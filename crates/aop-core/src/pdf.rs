//! The plan as a PDF, drawn directly rather than through a browser.
//!
//! Printing needs a real document, not a web page and a hope that whatever
//! renders it agrees with us. Everything here is drawn from the same geometry
//! the on-screen chart uses, so what comes out of a printer is what was on the
//! screen rather than a second implementation that drifts from it.
//!
//! Text is set in Helvetica, one of the fourteen typefaces every PDF reader is
//! required to have. That means no font file is embedded and none has to be
//! shipped: a plan printed here opens the same on a machine that has never seen
//! this application.

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};

use crate::model::Project;

mod views;
pub use views::ViewPrint;
use crate::{format_duration_with, format_work};

/// Which way round the paper goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Landscape,
    Portrait,
}

impl Orientation {
    pub const ORDER: [Orientation; 2] = [Orientation::Landscape, Orientation::Portrait];

    pub fn label(self) -> &'static str {
        match self {
            Orientation::Landscape => "Landscape",
            Orientation::Portrait => "Portrait",
        }
    }
}

/// A paper size, in PostScript points (72 to the inch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub name: &'static str,
    pub width: f32,
    pub height: f32,
}

pub const A4: Paper = Paper {
    name: "A4",
    width: 595.28,
    height: 841.89,
};
pub const LETTER: Paper = Paper {
    name: "Letter",
    width: 612.0,
    height: 792.0,
};
pub const A3: Paper = Paper {
    name: "A3",
    width: 841.89,
    height: 1190.55,
};

pub const PAPERS: [Paper; 3] = [A4, LETTER, A3];

/// Where Page Setup's margins sit, in millimetres from each edge of the paper.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Margins {
    pub top_mm: f32,
    pub bottom_mm: f32,
    pub left_mm: f32,
    pub right_mm: f32,
}

impl Margins {
    /// The same margin on every edge, which is what the Print page's single
    /// margin box sets.
    pub fn all(mm: f32) -> Self {
        Margins { top_mm: mm, bottom_mm: mm, left_mm: mm, right_mm: mm }
    }
}

impl Default for Margins {
    /// Half an inch on every edge, Microsoft Project's own default.
    fn default() -> Self {
        Margins::all(12.7)
    }
}

/// Which pages get a border drawn round the printable area: Page Setup's
/// "Borders around" choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Borders {
    /// A box round every page, Project's default.
    #[default]
    EveryPage,
    /// Only the edges that are on the outside of the printed whole, so pages
    /// laid out side by side read as one bordered sheet.
    OuterPages,
    None,
}

impl Borders {
    pub const ORDER: [Borders; 3] = [Borders::EveryPage, Borders::OuterPages, Borders::None];

    pub fn label(self) -> &'static str {
        match self {
            Borders::EveryPage => "Every page",
            Borders::OuterPages => "Outer pages",
            Borders::None => "None",
        }
    }
}

/// How large the view is drawn on the paper: Page Setup's Scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scaling {
    /// A percentage of normal size, which Project keeps between 10 and 500.
    AdjustTo(u16),
    /// As large as fits in this many pages across and this many down. Like
    /// Project, this only ever shrinks: a plan that already fits prints at
    /// full size.
    FitTo { wide: u16, tall: u16 },
}

impl Default for Scaling {
    fn default() -> Self {
        Scaling::AdjustTo(100)
    }
}

/// Where the legend goes: Page Setup's Legend tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LegendOn {
    /// Along the bottom of every chart page, Project's default for a Gantt.
    #[default]
    EveryPage,
    /// On a page of its own at the end.
    LegendPage,
    None,
}

impl LegendOn {
    pub const ORDER: [LegendOn; 3] = [LegendOn::EveryPage, LegendOn::LegendPage, LegendOn::None];

    pub fn label(self) -> &'static str {
        match self {
            LegendOn::EveryPage => "Every page",
            LegendOn::LegendPage => "Legend page",
            LegendOn::None => "None",
        }
    }
}

/// The three places a header or footer line can sit, each of which may hold
/// several lines and the codes `expand` replaces (`&[Page]`, `&[Date]` and so
/// on).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Band {
    pub left: String,
    pub center: String,
    pub right: String,
}

impl Band {
    fn is_empty(&self) -> bool {
        self.left.trim().is_empty() && self.center.trim().is_empty() && self.right.trim().is_empty()
    }

    fn lines(&self) -> usize {
        [&self.left, &self.center, &self.right]
            .iter()
            .map(|text| if text.trim().is_empty() { 0 } else { text.lines().count() })
            .max()
            .unwrap_or(0)
    }
}

/// Everything Microsoft Project's Page Setup dialog holds for a view, apart
/// from the paper and its orientation, which the Print page sets.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PageSetup {
    pub margins: Margins,
    pub borders: Borders,
    pub scaling: Scaling,
    /// The number the first page carries. `None` is Project's "Auto", which
    /// starts at one.
    pub first_page_number: Option<u32>,
    pub header: Band,
    pub footer: Band,
    pub legend_on: LegendOn,
    /// The text in the legend's left-hand box, with the same codes as a
    /// header.
    pub legend_text: String,
    /// How wide that box is, in millimetres. Project's default is two inches.
    pub legend_width_mm: f32,
    /// Print the sheet beside the chart on every page across, rather than on
    /// the first column of pages only. Project's "Print first columns on all
    /// pages", off by default.
    pub columns_on_all_pages: bool,
    /// Print task notes on pages of their own at the end.
    pub notes: bool,
    /// Print pages of the chart that have no bars on them. On by default, as
    /// in Project, so a printed timescale has no gaps when laid out.
    pub blank_pages: bool,
    /// Stretch the timescale so the last page across is filled rather than
    /// ending part way.
    pub fit_timescale_to_page: bool,
}

impl Default for PageSetup {
    /// Project's defaults for a Gantt Chart: a page number centred in the
    /// footer, no header, and the legend on every page naming the file and
    /// the date it was printed.
    fn default() -> Self {
        PageSetup {
            margins: Margins::default(),
            borders: Borders::default(),
            scaling: Scaling::default(),
            first_page_number: None,
            header: Band::default(),
            footer: Band { center: "Page &[Page]".to_string(), ..Band::default() },
            legend_on: LegendOn::default(),
            legend_text: "Project: &[File]\nDate: &[Date]".to_string(),
            legend_width_mm: 50.8,
            columns_on_all_pages: false,
            notes: false,
            blank_pages: true,
            fit_timescale_to_page: false,
        }
    }
}

/// What the header, footer and legend codes that are not in the plan stand
/// for: which file and view this is, and when it was printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stamp {
    pub file: String,
    pub view: String,
    /// When the document was made. `None` falls back to the plan's current
    /// date, which keeps a document made in a test the same every time.
    pub printed: Option<NaiveDateTime>,
}

/// The codes a header, footer or legend may hold, in the spelling Project's
/// Page Setup inserts them with.
pub const CODES: [&str; 16] = [
    "&[Page]",
    "&[Pages]",
    "&[Date]",
    "&[Time]",
    "&[File]",
    "&[View]",
    "&[Project Title]",
    "&[Company Name]",
    "&[Manager Name]",
    "&[Author]",
    "&[Subject]",
    "&[Keywords]",
    "&[Start Date]",
    "&[Finish Date]",
    "&[Status Date]",
    "&[Current Date]",
];

/// Replace the codes in a header, footer or legend with what they stand for
/// on this page. A code this does not know is left as typed, so a typing
/// mistake shows on the page rather than vanishing.
pub fn expand(template: &str, project: &Project, stamp: &Stamp, page: u32, pages: u32) -> String {
    let printed = stamp.printed.unwrap_or(project.current_date);
    let date = |value: NaiveDateTime| value.format("%d %b %Y").to_string();
    let mut out = template.to_string();
    for code in CODES {
        if !out.contains(code) {
            continue;
        }
        let value = match code {
            "&[Page]" => page.to_string(),
            "&[Pages]" => pages.to_string(),
            "&[Date]" => date(printed),
            "&[Time]" => printed.format("%H:%M").to_string(),
            "&[File]" => stamp.file.clone(),
            "&[View]" => stamp.view.clone(),
            "&[Project Title]" => project.name.clone(),
            "&[Company Name]" => project.company.clone(),
            "&[Manager Name]" => project.manager.clone(),
            "&[Author]" => project.author.clone(),
            "&[Subject]" => project.subject.clone(),
            "&[Keywords]" => project.keywords.clone(),
            "&[Start Date]" => date(project.start_date),
            "&[Finish Date]" => date(project.finish_date),
            "&[Status Date]" => project.status_date.map(date).unwrap_or_else(|| "NA".to_string()),
            _ => date(project.current_date),
        };
        out = out.replace(code, &value);
    }
    out
}

/// Which usage view to print, and at what timescale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsagePrint {
    pub resources: bool,
    pub period: crate::earned_value::Period,
}

/// What to put in the document.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintOptions {
    pub paper: Paper,
    pub orientation: Orientation,
    pub include_chart: bool,
    pub include_table: bool,
    pub include_resources: bool,
    /// A usage view's timephased work, printed as Project prints Task Usage
    /// or Resource Usage: names down the side, one column per period, as
    /// many pages across as the periods need.
    pub usage: Option<UsagePrint>,
    /// The Network Diagram, the Calendar or a report, after the rest.
    pub view: Option<ViewPrint>,
    /// Draw the critical path in its own colour.
    pub show_critical: bool,
    /// Which pages to produce, one based and inclusive. None means all of
    /// them, which is what almost every print wants.
    pub pages: Option<(u32, u32)>,
    /// The stretch of the timescale to print, first and last day inclusive:
    /// the Print page's Dates From and To. `None` prints the whole plan.
    pub dates: Option<(NaiveDate, NaiveDate)>,
    /// How wide one day of the timescale is at 100%, in points. `None` fits
    /// the whole timescale across one page, which is what this printed
    /// before; a width is what the view on screen uses, and splits a long
    /// plan across pages the way Project does.
    pub day_width: Option<f32>,
    pub setup: PageSetup,
    pub stamp: Stamp,
}

impl Default for PrintOptions {
    fn default() -> Self {
        PrintOptions {
            paper: A4,
            orientation: Orientation::Landscape,
            include_chart: true,
            include_table: true,
            include_resources: true,
            usage: None,
            view: None,
            show_critical: false,
            // Every page, which is what almost every print wants.
            pages: None,
            dates: None,
            day_width: None,
            setup: PageSetup::default(),
            stamp: Stamp::default(),
        }
    }
}

impl PrintOptions {
    /// The page box, with orientation applied.
    fn page(&self) -> (f32, f32) {
        match self.orientation {
            Orientation::Landscape => (self.paper.height, self.paper.width),
            Orientation::Portrait => (self.paper.width, self.paper.height),
        }
    }

    /// The first and last instant of the timescale.
    fn span(&self, project: &Project) -> (NaiveDateTime, NaiveDateTime) {
        if let Some((a, b)) = self.dates {
            // Backwards is read the way round it was meant, as a page range
            // is: the dates come from two boxes somebody types in.
            let (from, to) = if a <= b { (a, b) } else { (b, a) };
            let midnight = |d: NaiveDate| d.and_hms_opt(0, 0, 0).unwrap_or_default();
            return (midnight(from), midnight(to + chrono::Duration::days(1)));
        }
        let start = project.tasks.iter().map(|t| t.scheduled.start).min().unwrap_or(project.start_date);
        let finish = project.tasks.iter().map(|t| t.scheduled.finish).max().unwrap_or(project.finish_date);
        (start, finish.max(start + chrono::Duration::minutes(1)))
    }
}

/// Millimetres to points: 72 points and 25.4 millimetres to the inch.
fn points(mm: f32) -> f32 {
    mm * 72.0 / 25.4
}

/// Ink, as the document uses it. Print is on white paper, so this is its own
/// palette rather than the screen's.
mod ink {
    pub const TEXT: (f32, f32, f32) = (0.06, 0.13, 0.12);
    pub const SOFT: (f32, f32, f32) = (0.33, 0.44, 0.44);
    pub const FAINT: (f32, f32, f32) = (0.54, 0.64, 0.64);
    pub const RULE: (f32, f32, f32) = (0.83, 0.88, 0.88);
    pub const BAND: (f32, f32, f32) = (0.93, 0.96, 0.96);
    pub const BRAND: (f32, f32, f32) = (0.18, 0.37, 0.37);
    pub const BAR: (f32, f32, f32) = (0.29, 0.55, 0.55);
    pub const CRITICAL: (f32, f32, f32) = (0.70, 0.34, 0.36);
    pub const SUMMARY: (f32, f32, f32) = (0.13, 0.25, 0.25);
}

/// Width of a string in Helvetica at a given size.
///
/// Helvetica's real widths vary per character, and a rough average would make
/// truncation either cut early or overrun. These are the metrics for the
/// standard font, scaled from units of 1000 to the em.
fn text_width(text: &str, size: f32) -> f32 {
    let units: u32 = text.chars().map(helvetica_width).sum();
    units as f32 / 1000.0 * size
}

/// Character widths for Helvetica, in units of 1000 to the em.
pub(crate) fn helvetica_width(c: char) -> u32 {
    match c {
        ' ' | '!' | '|' | '\'' | ',' | '.' | '/' | ':' | ';' | '`' => 278,
        'i' | 'j' | 'l' | '(' | ')' | '[' | ']' | '{' | '}' | 'I' => 222,
        'f' | 't' | '-' => 278,
        'r' => 333,
        'm' => 833,
        '\u{2026}' => 1000,
        'w' => 722,
        'M' | 'W' => 889,
        'A'..='Z' => 667,
        '0'..='9' => 556,
        'a'..='z' => 556,
        _ => 500,
    }
}

/// Cut a string to fit a width, with an ellipsis if it had to be cut.
fn fit(text: &str, size: f32, width: f32) -> String {
    if text_width(text, size) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        if text_width(&format!("{out}{c}\u{2026}"), size) > width {
            break;
        }
        out.push(c);
    }
    if out.is_empty() {
        return String::new();
    }
    out.push('\u{2026}');
    out
}

/// PDF text strings are bytes, and the fonts are declared WinAnsiEncoding,
/// which is Latin-1 plus typographic marks in 0x80 to 0x9F (the ellipsis that
/// ends a cut name among them). Anything else is replaced rather than
/// silently mangled.
fn encode(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c {
            '\u{20AC}' => 0x80,
            '\u{2026}' => 0x85,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201C}' => 0x93,
            '\u{201D}' => 0x94,
            '\u{2022}' => 0x95,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            '\u{2122}' => 0x99,
            c if (c as u32) < 0x80 || (0xA0..=0xFF).contains(&(c as u32)) => c as u8,
            _ => b'?',
        })
        .collect()
}

/// Draw a line of text.
fn text(
    content: &mut Content,
    font: Name,
    size: f32,
    colour: (f32, f32, f32),
    x: f32,
    y: f32,
    value: &str,
) {
    if value.is_empty() {
        return;
    }
    content.set_fill_rgb(colour.0, colour.1, colour.2);
    content.begin_text();
    content.set_font(font, size);
    content.next_line(x, y);
    content.show(Str(&encode(value)));
    content.end_text();
}

fn filled_rect(content: &mut Content, colour: (f32, f32, f32), x: f32, y: f32, w: f32, h: f32) {
    content.set_fill_rgb(colour.0, colour.1, colour.2);
    content.rect(x, y, w, h);
    content.fill_nonzero();
}

/// Where things sit on the real sheet of paper, in points from its bottom left
/// corner. The header, footer and legend are drawn here at their true size;
/// the view itself is drawn into the body box and scaled.
#[derive(Debug, Clone, Copy)]
struct Frame {
    page_w: f32,
    page_h: f32,
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
    header_h: f32,
    footer_h: f32,
    legend_h: f32,
}

/// Height of one line of header, footer or legend text.
const BAND_LINE: f32 = 10.0;

impl Frame {
    fn new(options: &PrintOptions) -> Self {
        let (page_w, page_h) = options.page();
        let m = options.setup.margins;
        let band = |band: &Band| match band.lines() {
            0 => 0.0,
            lines => lines as f32 * BAND_LINE + 6.0,
        };
        let legend_lines = options.setup.legend_text.lines().count().max(1);
        Frame {
            page_w,
            page_h,
            left: points(m.left_mm),
            right: page_w - points(m.right_mm),
            bottom: points(m.bottom_mm),
            top: page_h - points(m.top_mm),
            header_h: band(&options.setup.header),
            footer_h: band(&options.setup.footer),
            legend_h: (legend_lines as f32 * BAND_LINE + 12.0).max(42.0),
        }
    }

    /// The body box for a page, with or without a legend along its foot.
    fn body(&self, legend: bool) -> (f32, f32, f32, f32) {
        let bottom = self.bottom + self.footer_h + if legend { self.legend_h } else { 0.0 };
        let top = self.top - self.header_h;
        (self.left, bottom, self.right - self.left, (top - bottom).max(1.0))
    }

    /// The body as the view is drawn into it, in units that are points at
    /// 100% and grow or shrink with the scale.
    fn layout(&self, legend: bool, scale: f32) -> Layout {
        let (_, _, w, h) = self.body(legend);
        Layout { width: w / scale, height: h / scale, label_w: 150.0, row_h: 12.0 }
    }
}

/// One page's body, in its own unscaled units with the origin at the bottom
/// left of the body box.
struct Layout {
    width: f32,
    height: f32,
    /// Width of the task-name column beside the chart.
    label_w: f32,
    row_h: f32,
}

impl Layout {
    /// How many rows fit below the header on a page.
    fn rows_per_page(&self, header: f32) -> usize {
        ((self.height - header) / self.row_h).floor().max(1.0) as usize
    }
}

/// Space above the first row of a chart page: the title band, the figures and
/// the timescale's labels.
const CHART_HEAD: f32 = 96.0;
/// Space above the first row of a table page.
const TABLE_HEAD: f32 = 60.0;

/// One page's worth of the timescale, left to right.
#[derive(Debug, Clone, Copy)]
struct Strip {
    from: NaiveDateTime,
    to: NaiveDateTime,
    /// Where the timescale starts on the page.
    x: f32,
    width: f32,
    /// Units per minute of the timescale.
    per_minute: f32,
    /// Whether the sheet's names are printed down the left of this page.
    names: bool,
}

impl Strip {
    fn at(&self, value: NaiveDateTime) -> f32 {
        self.x + (value - self.from).num_minutes() as f32 * self.per_minute
    }
}

/// Cut the timescale into pages across.
///
/// With no day width the whole timescale fits the first page, as this always
/// printed. With one, the timescale runs at that width and takes as many
/// pages across as it needs, the sheet's names printed on the first of them
/// only unless Page Setup asks for them on all; and fitting the timescale to
/// the page stretches it so the last page is full rather than part empty.
fn strips(span: (NaiveDateTime, NaiveDateTime), layout: &Layout, options: &PrintOptions) -> Vec<Strip> {
    let (from, to) = span;
    let minutes = (to - from).num_minutes().max(1) as f32;
    let first_w = (layout.width - layout.label_w).max(1.0);
    let repeat = options.setup.columns_on_all_pages;
    let later_w = if repeat { first_w } else { layout.width };
    let Some(day_width) = options.day_width.filter(|w| *w > 0.0) else {
        return vec![Strip { from, to, x: layout.label_w, width: first_w, per_minute: first_w / minutes, names: true }];
    };
    let mut per_minute = day_width / 1440.0;
    let total = minutes * per_minute;
    // A ceiling, so a nonsense width cannot ask for millions of pages.
    let mut count = 1usize;
    let mut capacity = first_w;
    while capacity + 0.01 < total && count < 500 {
        capacity += later_w;
        count += 1;
    }
    if options.setup.fit_timescale_to_page {
        per_minute = capacity / minutes;
    }
    let mut out = Vec::with_capacity(count);
    let mut cursor = from;
    for index in 0..count {
        let (x, width) = if index == 0 || repeat { (layout.label_w, first_w) } else { (0.0, later_w) };
        let end = cursor + chrono::Duration::minutes((width / per_minute).round() as i64);
        out.push(Strip { from: cursor, to: end, x, width, per_minute, names: index == 0 || repeat });
        cursor = end;
    }
    out
}

/// What a page is, which decides what is drawn round it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A chart page at this place in the grid of pages across and down.
    Chart { across: usize, of_across: usize, down: usize, of_down: usize },
    /// A table, resource or notes page.
    Plain,
    /// The legend page.
    Legend,
}

/// A page before its header, footer and number are known.
struct Sheet {
    kind: Kind,
    body: Vec<u8>,
}

/// The scale the view is drawn at, from Page Setup's Scaling.
fn scale_of(project: &Project, options: &PrintOptions, frame: &Frame) -> f32 {
    match options.setup.scaling {
        Scaling::AdjustTo(percent) => percent.clamp(10, 500) as f32 / 100.0,
        Scaling::FitTo { wide, tall } => {
            let (wide, tall) = (wide.max(1) as usize, tall.max(1) as usize);
            // The largest whole percentage that fits, never above 100: Project
            // fits by shrinking, and a plan that already fits is left alone.
            (10..=100u16)
                .rev()
                .map(|percent| percent as f32 / 100.0)
                .find(|&scale| {
                    let (across, down) = grid_size(project, options, frame, scale);
                    across <= wide && down <= tall
                })
                .unwrap_or(0.1)
        }
    }
}

/// How many pages across and down the view takes at a scale.
fn grid_size(project: &Project, options: &PrintOptions, frame: &Frame, scale: f32) -> (usize, usize) {
    let rows = project.tasks.len().max(1);
    if options.include_chart {
        let legend = options.setup.legend_on == LegendOn::EveryPage;
        let layout = frame.layout(legend, scale);
        let across = strips(options.span(project), &layout, options).len();
        (across, rows.div_ceil(layout.rows_per_page(CHART_HEAD)))
    } else {
        let layout = frame.layout(false, scale);
        (1, rows.div_ceil(layout.rows_per_page(TABLE_HEAD)))
    }
}

/// Render the plan as a PDF document.
pub fn render(project: &Project, options: &PrintOptions) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let font = Ref::new(3);
    let mut next = 4;

    // Helvetica is one of the standard fourteen, so it is named rather than
    // embedded and every reader already has it.
    pdf.type1_font(font)
        .base_font(Name(b"Helvetica"))
        .encoding_predefined(Name(b"WinAnsiEncoding"));
    let bold = Ref::new(next);
    next += 1;
    pdf.type1_font(bold)
        .base_font(Name(b"Helvetica-Bold"))
        .encoding_predefined(Name(b"WinAnsiEncoding"));

    let (page_w, page_h, sheets) = page_streams(project, options);
    let mut pages: Vec<Ref> = Vec::new();
    let mut bodies: Vec<(Ref, Ref, Vec<u8>)> = Vec::new();

    for sheet in sheets {
        let page = Ref::new(next);
        next += 1;
        let body = Ref::new(next);
        next += 1;
        pages.push(page);
        bodies.push((page, body, sheet));
    }

    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree).kids(pages.iter().copied()).count(pages.len() as i32);

    for (page, body, content) in &bodies {
        let mut page_writer = pdf.page(*page);
        page_writer
            .parent(tree)
            .media_box(Rect::new(0.0, 0.0, page_w, page_h))
            .contents(*body);
        page_writer
            .resources()
            .fonts()
            .pair(Name(b"F1"), font)
            .pair(Name(b"F2"), bold);
        page_writer.finish();
        pdf.stream(*body, content);
    }

    pdf.finish()
}

/// The page size in points and each page's drawing, as a PDF content
/// stream: what the PDF writes, and what the XPS writer (`crate::xps`)
/// translates, so the two documents have the same pages.
///
/// A plan with nothing in it still produces a page, so the document is never
/// structurally invalid.
pub(crate) fn page_streams(project: &Project, options: &PrintOptions) -> (f32, f32, Vec<Vec<u8>>) {
    let frame = Frame::new(options);
    let mut sheets = choose_pages(finished(project, options, &frame), options.pages);
    if sheets.is_empty() {
        sheets.push(Content::new().finish().to_vec());
    }
    (frame.page_w, frame.page_h, sheets)
}

/// How many pages this plan makes at these settings.
///
/// The page range is deliberately ignored: a chooser offering "pages 2 to 4"
/// has to know there are seven, not however many the current range yields.
pub fn page_count(project: &Project, options: &PrintOptions) -> usize {
    let frame = Frame::new(options);
    let scale = scale_of(project, options, &frame);
    compose(project, options, &frame, scale).len().max(1)
}

/// How many pages across and down the chart takes at these settings: how
/// Project's print preview describes a print.
pub fn chart_grid(project: &Project, options: &PrintOptions) -> (usize, usize) {
    if !options.include_chart || project.tasks.is_empty() {
        return (0, 0);
    }
    let frame = Frame::new(options);
    let scale = scale_of(project, options, &frame);
    grid_size(project, options, &frame, scale)
}

/// Keep only the pages asked for.
///
/// A range running backwards, off the end, or naming page zero is corrected
/// rather than refused: it comes from two number boxes, and printing nothing
/// because a digit was mistyped is not a useful answer.
fn choose_pages(sheets: Vec<Vec<u8>>, range: Option<(u32, u32)>) -> Vec<Vec<u8>> {
    let Some((from, to)) = range else {
        return sheets;
    };
    let last = sheets.len();
    if last == 0 {
        return sheets;
    }
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let first = (from.max(1) as usize).min(last);
    let end = (to.max(1) as usize).min(last);
    sheets[first - 1..end].to_vec()
}

/// Every page, numbered and with its header, footer, legend and border.
///
/// Numbered before a range is chosen, so page 3 of a range is still the
/// page that says "Page 3", as it is in Project.
fn finished(project: &Project, options: &PrintOptions, frame: &Frame) -> Vec<Vec<u8>> {
    let scale = scale_of(project, options, frame);
    let sheets = compose(project, options, frame, scale);
    let first = options.setup.first_page_number.unwrap_or(1);
    let total = first + sheets.len() as u32 - 1;
    sheets
        .into_iter()
        .enumerate()
        .map(|(index, sheet)| finish_page(project, options, frame, scale, sheet, first + index as u32, total))
        .collect()
}

/// Wrap a page's body in its scale and put the page furniture round it.
fn finish_page(
    project: &Project,
    options: &PrintOptions,
    frame: &Frame,
    scale: f32,
    sheet: Sheet,
    number: u32,
    total: u32,
) -> Vec<u8> {
    let setup = &options.setup;
    let legend_here = match sheet.kind {
        Kind::Chart { .. } => setup.legend_on == LegendOn::EveryPage,
        Kind::Legend => true,
        Kind::Plain => false,
    };
    let (x, y, w, h) = frame.body(legend_here && sheet.kind != Kind::Legend);

    let mut head = Content::new();
    head.save_state();
    // Clipped to the body, so a bar running off the end of its page stops at
    // the edge rather than printing over the margin or the legend.
    head.rect(x, y, w, h).clip_nonzero().end_path();
    head.transform([scale, 0.0, 0.0, scale, x, y]);
    let mut bytes = head.finish().to_vec();
    bytes.push(b'\n');
    bytes.extend_from_slice(&sheet.body);
    bytes.push(b'\n');

    let mut tail = Content::new();
    tail.restore_state();
    let say = |template: &str| expand(template, project, &options.stamp, number, total);
    band(&mut tail, frame, &setup.header, frame.top - BAND_LINE + 2.0, &say);
    let footer_top = frame.bottom + frame.footer_h - BAND_LINE;
    band(&mut tail, frame, &setup.footer, footer_top, &say);
    if legend_here {
        let bottom = if sheet.kind == Kind::Legend {
            frame.top - frame.header_h - frame.legend_h
        } else {
            frame.bottom + frame.footer_h
        };
        legend(&mut tail, options, frame, bottom, &say(&setup.legend_text));
    }
    border(&mut tail, setup.borders, frame, sheet.kind);
    bytes.extend_from_slice(&tail.finish());
    bytes
}

/// A header or footer: each of its three texts, one line under another from
/// `top`, left, centred and right aligned.
fn band(content: &mut Content, frame: &Frame, band: &Band, top: f32, say: &dyn Fn(&str) -> String) {
    if band.is_empty() {
        return;
    }
    let size = 8.0;
    let width = frame.right - frame.left;
    for (template, align) in [(&band.left, 0), (&band.center, 1), (&band.right, 2)] {
        for (line, value) in say(template).lines().enumerate() {
            let value = fit(value, size, width);
            let w = text_width(&value, size);
            let x = match align {
                0 => frame.left,
                1 => frame.left + (width - w) / 2.0,
                _ => frame.right - w,
            };
            text(content, Name(b"F1"), size, ink::SOFT, x, top - line as f32 * BAND_LINE, &value);
        }
    }
}

/// The legend: the Legend tab's text in a box on the left, and a sample of
/// each kind of bar beside it, along the foot of the page above the footer.
fn legend(content: &mut Content, options: &PrintOptions, frame: &Frame, bottom: f32, words: &str) {
    let width = frame.right - frame.left;
    let height = frame.legend_h - 4.0;
    let y = bottom + 2.0;
    content.set_stroke_rgb(ink::RULE.0, ink::RULE.1, ink::RULE.2);
    content.set_line_width(0.6);
    content.rect(frame.left, y, width, height);
    content.stroke();

    let box_w = points(options.setup.legend_width_mm).clamp(0.0, width / 2.0);
    for (line, value) in words.lines().enumerate() {
        let value = fit(value, 7.5, box_w - 8.0);
        text(content, Name(b"F1"), 7.5, ink::TEXT, frame.left + 5.0, y + height - 11.0 - line as f32 * BAND_LINE, &value);
    }
    content.move_to(frame.left + box_w, y);
    content.line_to(frame.left + box_w, y + height);
    content.stroke();

    let mut samples = vec![("Task", Sample::Bar(ink::BAR))];
    if options.show_critical {
        samples.push(("Critical", Sample::Bar(ink::CRITICAL)));
    }
    samples.push(("Summary", Sample::Summary));
    samples.push(("Milestone", Sample::Milestone));
    let column = 92.0;
    let per_column = 2;
    for (index, (label, sample)) in samples.into_iter().enumerate() {
        let x = frame.left + box_w + 8.0 + (index / per_column) as f32 * column;
        if x + column > frame.right {
            break;
        }
        let row_y = y + height - 14.0 - (index % per_column) as f32 * 14.0;
        text(content, Name(b"F1"), 7.0, ink::TEXT, x, row_y, label);
        let bar_x = x + 42.0;
        match sample {
            Sample::Bar(colour) => filled_rect(content, colour, bar_x, row_y - 1.0, 36.0, 6.0),
            Sample::Summary => filled_rect(content, ink::SUMMARY, bar_x, row_y + 1.0, 36.0, 2.5),
            Sample::Milestone => diamond(content, bar_x + 4.0, row_y + 2.0, 3.0),
        }
    }
}

enum Sample {
    Bar((f32, f32, f32)),
    Summary,
    Milestone,
}

/// The box round the printable area, or the parts of it Page Setup asks for.
fn border(content: &mut Content, borders: Borders, frame: &Frame, kind: Kind) {
    let edges = match (borders, kind) {
        (Borders::None, _) => return,
        (Borders::OuterPages, Kind::Chart { across, of_across, down, of_down }) => {
            [down == 0, across + 1 == of_across, down + 1 == of_down, across == 0]
        }
        _ => [true; 4],
    };
    let (l, r, b, t) = (frame.left, frame.right, frame.bottom, frame.top);
    content.set_stroke_rgb(ink::SOFT.0, ink::SOFT.1, ink::SOFT.2);
    content.set_line_width(0.75);
    let lines = [((l, t), (r, t)), ((r, t), (r, b)), ((l, b), (r, b)), ((l, b), (l, t))];
    for (wanted, (from, to)) in edges.into_iter().zip(lines) {
        if wanted {
            content.move_to(from.0, from.1);
            content.line_to(to.0, to.1);
            content.stroke();
        }
    }
}

fn diamond(content: &mut Content, x: f32, y: f32, size: f32) {
    content.set_fill_rgb(ink::SUMMARY.0, ink::SUMMARY.1, ink::SUMMARY.2);
    content.move_to(x, y + size);
    content.line_to(x + size, y);
    content.line_to(x, y - size);
    content.line_to(x - size, y);
    content.close_path();
    content.fill_nonzero();
}

/// Every page's body, in the order they print: the chart down then across,
/// then the table, the resources, the notes and the legend page.
fn compose(project: &Project, options: &PrintOptions, frame: &Frame, scale: f32) -> Vec<Sheet> {
    let mut sheets = Vec::new();
    let rows: Vec<usize> = (0..project.tasks.len()).collect();
    let plain = frame.layout(false, scale);

    if options.include_chart && !rows.is_empty() {
        let layout = frame.layout(options.setup.legend_on == LegendOn::EveryPage, scale);
        let span = options.span(project);
        let across = strips(span, &layout, options);
        let chunks: Vec<&[usize]> = rows.chunks(layout.rows_per_page(CHART_HEAD)).collect();
        for (a, strip) in across.iter().enumerate() {
            for (d, chunk) in chunks.iter().enumerate() {
                // The first page across always has the names on it, so it is
                // never blank; a later one with no bar on it is skipped only
                // when Page Setup says so.
                if a > 0 && !options.setup.blank_pages && !any_bar(project, chunk, strip) {
                    continue;
                }
                sheets.push(Sheet {
                    kind: Kind::Chart { across: a, of_across: across.len(), down: d, of_down: chunks.len() },
                    body: chart_page(project, options, &layout, chunk, d, strip, span),
                });
            }
        }
    }

    if options.include_table && !rows.is_empty() {
        for (number, chunk) in rows.chunks(plain.rows_per_page(TABLE_HEAD)).enumerate() {
            sheets.push(Sheet { kind: Kind::Plain, body: table_page(project, options, &plain, chunk, number) });
        }
    }

    if options.include_resources && !project.resources.is_empty() {
        sheets.push(Sheet { kind: Kind::Plain, body: resource_page(project, &plain) });
    }

    if let Some(usage) = options.usage {
        sheets.extend(usage_pages(project, usage, &plain).into_iter().map(|body| Sheet { kind: Kind::Plain, body }));
    }

    if let Some(view) = options.view {
        sheets.extend(
            views::pages(project, view, &plain, options.show_critical).into_iter().map(|body| Sheet { kind: Kind::Plain, body }),
        );
    }

    if options.setup.notes {
        sheets.extend(
            notes_pages(project, &plain).into_iter().map(|body| Sheet { kind: Kind::Plain, body }),
        );
    }

    if options.include_chart && options.setup.legend_on == LegendOn::LegendPage {
        sheets.push(Sheet { kind: Kind::Legend, body: Content::new().finish().to_vec() });
    }

    sheets
}

/// Whether any of these rows has a bar inside this page's stretch of time.
fn any_bar(project: &Project, rows: &[usize], strip: &Strip) -> bool {
    rows.iter().any(|&index| {
        let s = &project.tasks[index].scheduled;
        s.finish >= strip.from && s.start <= strip.to
    })
}

/// The title band that opens every page.
fn masthead(content: &mut Content, layout: &Layout, title: &str, subtitle: &str) -> f32 {
    let top = layout.height;
    text(content, Name(b"F2"), 16.0, ink::TEXT, 0.0, top - 14.0, title);

    let brand = "ALTERION OPEN PROJECT";
    let brand_w = text_width(brand, 8.0);
    text(content, Name(b"F2"), 8.0, ink::BRAND, layout.width - brand_w, top - 12.0, brand);

    text(content, Name(b"F1"), 9.0, ink::SOFT, 0.0, top - 27.0, subtitle);

    // The rule under the title, in the brand colour, as on screen.
    let rule_y = top - 34.0;
    content.set_stroke_rgb(ink::BRAND.0, ink::BRAND.1, ink::BRAND.2);
    content.set_line_width(1.2);
    content.move_to(0.0, rule_y);
    content.line_to(layout.width, rule_y);
    content.stroke();

    rule_y
}

/// The first of each month in a stretch of time, and with enough room the
/// Monday of each week too, for the timescale's lines.
fn ticks(from: NaiveDateTime, to: NaiveDateTime, weeks: bool) -> Vec<(NaiveDate, bool)> {
    let mut out = Vec::new();
    let mut day = from.date();
    while day <= to.date() && out.len() < 5000 {
        if day.day() == 1 {
            out.push((day, true));
        } else if weeks && day.weekday() == chrono::Weekday::Mon {
            out.push((day, false));
        }
        day += chrono::Duration::days(1);
    }
    out
}

/// One page of the chart: some rows, over one page's stretch of the
/// timescale.
fn chart_page(
    project: &Project,
    options: &PrintOptions,
    layout: &Layout,
    rows: &[usize],
    number: usize,
    strip: &Strip,
    span: (NaiveDateTime, NaiveDateTime),
) -> Vec<u8> {
    let mut content = Content::new();

    let continued = number > 0 || strip.from > span.0;
    let title = if continued { format!("{} (continued)", project.name) } else { project.name.clone() };
    let subtitle = format!("{} to {}", span.0.format("%d %B %Y"), span.1.format("%d %B %Y"));
    let mut y = masthead(&mut content, layout, &title, &subtitle);

    if !continued {
        y = figures(&mut content, project, layout, y);
    }

    y -= 16.0;
    let top = y;
    let left = strip.x;
    let right = strip.x + strip.width;
    let bottom = top - rows.len() as f32 * layout.row_h - 4.0;
    let shown_to = strip.to.min(span.1);

    // Month lines give the bars something to read against; weeks too when a
    // week is wide enough to label.
    let weekly = strip.per_minute * 1440.0 * 7.0 >= 36.0;
    for (day, month) in ticks(strip.from, shown_to, weekly) {
        let x = strip.at(day.and_hms_opt(0, 0, 0).unwrap_or(strip.from));
        if x < left || x > right {
            continue;
        }
        let colour = if month { ink::RULE } else { ink::BAND };
        content.set_stroke_rgb(colour.0, colour.1, colour.2);
        content.set_line_width(0.5);
        content.move_to(x, top);
        content.line_to(x, bottom);
        content.stroke();
        let label = if month { day.format("%b %y") } else { day.format("%d %b") };
        text(&mut content, Name(b"F1"), 6.5, ink::FAINT, x + 2.0, top + 4.0, &label.to_string());
    }

    for (line, &index) in rows.iter().enumerate() {
        let task = &project.tasks[index];
        let row_y = top - (line as f32 + 1.0) * layout.row_h;
        let summary = project.is_summary(index);

        if strip.names {
            let indent = 4.0 + task.outline_level as f32 * 7.0;
            let name_font = if summary { Name(b"F2") } else { Name(b"F1") };
            let name_ink = if summary { ink::TEXT } else { ink::SOFT };
            let name = fit(&task.name, 7.0, layout.label_w - indent - 6.0);
            text(&mut content, name_font, 7.0, name_ink, indent, row_y + 3.0, &name);
        }

        let (start, finish) = (task.scheduled.start, task.scheduled.finish);
        if finish < strip.from || start > shown_to {
            continue;
        }
        let critical = options.show_critical && crate::issues::shows_as_critical(project, index);

        if project.is_marker(index) {
            // A milestone is a diamond, so it reads as an instant rather than a
            // span a reader might try to measure.
            diamond(&mut content, strip.at(start), row_y + layout.row_h * 0.35, 3.0);
            continue;
        }
        // Cut at the page's edges, so a task running across pages is drawn
        // in pieces that meet when the pages are laid side by side.
        let a = strip.at(start.max(strip.from)).max(left);
        let b = strip.at(finish.min(shown_to)).min(right);
        let width = (b - a).max(1.2);
        if summary {
            filled_rect(&mut content, ink::SUMMARY, a, row_y + 4.0, width, 2.5);
        } else {
            let colour = if critical { ink::CRITICAL } else { ink::BAR };
            filled_rect(&mut content, colour, a, row_y + 2.0, width, 6.0);
        }
    }

    content.finish().to_vec()
}

/// The plan's total work and cost. A summary's work and cost are already the
/// sum of its subtasks, so only the leaves are added up; counting both
/// doubled the totals.
fn totals(project: &Project) -> (i64, f64) {
    let leaves = || (0..project.tasks.len()).filter(|&i| !project.is_summary(i));
    let work = leaves().map(|i| project.tasks[i].scheduled.work_minutes).sum();
    let cost = leaves().map(|i| project.tasks[i].scheduled.cost).sum();
    (work, cost)
}

/// The headline figures under the title on the first page.
fn figures(content: &mut Content, project: &Project, layout: &Layout, y: f32) -> f32 {
    let critical = (0..project.tasks.len())
        .filter(|&i| !project.is_summary(i) && project.tasks[i].scheduled.critical)
        .count();
    let (work, cost) = totals(project);
    let duration = format_duration_with(
        project
            .calendar
            .work_minutes_between(project.start_date, project.finish_date),
        false,
        project.duration_units(),
    );

    let cells = [
        ("DURATION", duration),
        ("TASKS", project.tasks.len().to_string()),
        ("CRITICAL", critical.to_string()),
        ("WORK", format_work(work)),
        ("COST", format!("{}{:.2}", project.currency_symbol, cost)),
    ];

    let gap = 6.0;
    let width = (layout.width - gap * (cells.len() as f32 - 1.0)) / cells.len() as f32;
    let height = 30.0;
    let top = y - 10.0;

    for (index, (label, value)) in cells.iter().enumerate() {
        let x = index as f32 * (width + gap);
        filled_rect(content, ink::BAND, x, top - height, width, height);
        text(content, Name(b"F2"), 11.0, ink::TEXT, x + 7.0, top - 14.0, value);
        text(content, Name(b"F1"), 6.0, ink::SOFT, x + 7.0, top - 24.0, label);
    }

    top - height
}

/// One page of the task table.
fn table_page(
    project: &Project,
    options: &PrintOptions,
    layout: &Layout,
    rows: &[usize],
    number: usize,
) -> Vec<u8> {
    let mut content = Content::new();
    let title = if number == 0 {
        "Task Table".to_string()
    } else {
        "Task Table (continued)".to_string()
    };
    let mut y = masthead(&mut content, layout, &project.name, &title);
    y -= 14.0;

    // Proportions of the content width, so the table fits any paper.
    let widths = [0.05, 0.34, 0.09, 0.13, 0.13, 0.12, 0.07, 0.07];
    let headings = [
        "ID",
        "Task Name",
        "Duration",
        "Start",
        "Finish",
        "Predecessors",
        "%",
        "Cost",
    ];

    let mut x_of = Vec::new();
    let mut cursor = 0.0;
    for share in widths {
        x_of.push(cursor);
        cursor += share * layout.width;
    }

    filled_rect(&mut content, ink::BAND, 0.0, y - 12.0, layout.width, 14.0);
    for (index, heading) in headings.iter().enumerate() {
        text(&mut content, Name(b"F2"), 6.5, ink::SOFT, x_of[index] + 3.0, y - 8.0, heading);
    }
    y -= 14.0;

    for &index in rows {
        let task = &project.tasks[index];
        let summary = project.is_summary(index);
        let critical =
            options.show_critical && !summary && crate::issues::shows_as_critical(project, index);
        let row_ink = if critical { ink::CRITICAL } else { ink::TEXT };
        let font = if summary { Name(b"F2") } else { Name(b"F1") };

        let predecessors = project
            .predecessors_of(task.id)
            .iter()
            .filter_map(|link| project.index_of(link.predecessor))
            .map(|row| (row + 1).to_string())
            .collect::<Vec<_>>()
            .join(",");

        let indent = task.outline_level as f32 * 6.0;
        let cells = [
            (0usize, (index + 1).to_string(), 0.0),
            (1, task.name.clone(), indent),
            (2, format_duration_with(task.scheduled.duration_minutes, false, project.duration_units()), 0.0),
            (3, task.scheduled.start.format("%d/%m/%y").to_string(), 0.0),
            (4, task.scheduled.finish.format("%d/%m/%y").to_string(), 0.0),
            (5, predecessors, 0.0),
            (6, format!("{}%", task.percent_complete), 0.0),
            (7, format!("{:.0}", task.scheduled.cost), 0.0),
        ];

        for (column, value, offset) in cells {
            let width = widths[column] * layout.width - 6.0 - offset;
            text(
                &mut content,
                font,
                7.0,
                row_ink,
                x_of[column] + 3.0 + offset,
                y - 8.0,
                &fit(&value, 7.0, width),
            );
        }

        content.set_stroke_rgb(ink::RULE.0, ink::RULE.1, ink::RULE.2);
        content.set_line_width(0.4);
        content.move_to(0.0, y - 11.0);
        content.line_to(layout.width, y - 11.0);
        content.stroke();

        y -= layout.row_h;
    }

    content.finish().to_vec()
}

/// The resource sheet.
fn resource_page(project: &Project, layout: &Layout) -> Vec<u8> {
    let mut content = Content::new();
    let mut y = masthead(&mut content, layout, &project.name, "Resources");
    y -= 14.0;

    let widths = [0.06, 0.34, 0.15, 0.2, 0.12, 0.13];
    let headings = ["ID", "Resource Name", "Type", "Group", "Max Units", "Std Rate"];
    let mut x_of = Vec::new();
    let mut cursor = 0.0;
    for share in widths {
        x_of.push(cursor);
        cursor += share * layout.width;
    }

    filled_rect(&mut content, ink::BAND, 0.0, y - 12.0, layout.width, 14.0);
    for (index, heading) in headings.iter().enumerate() {
        text(&mut content, Name(b"F2"), 6.5, ink::SOFT, x_of[index] + 3.0, y - 8.0, heading);
    }
    y -= 14.0;

    for (number, resource) in project.resources.iter().enumerate() {
        let cells = [
            (number + 1).to_string(),
            resource.name.clone(),
            resource.kind.label().to_string(),
            resource.group.clone(),
            format!("{:.0}%", resource.max_units * 100.0),
            resource.rate_label(&project.currency_symbol),
        ];
        for (column, value) in cells.iter().enumerate() {
            let width = widths[column] * layout.width - 6.0;
            text(
                &mut content,
                Name(b"F1"),
                7.0,
                ink::TEXT,
                x_of[column] + 3.0,
                y - 8.0,
                &fit(value, 7.0, width),
            );
        }
        y -= layout.row_h;
    }

    content.finish().to_vec()
}

/// The usage view's pages: one line per task (or resource) with its work in
/// each period, cut into pages down by lines and across by periods.
fn usage_pages(project: &Project, usage: UsagePrint, layout: &Layout) -> Vec<Vec<u8>> {
    use crate::view::usage::{Detail, Key, Phasing, cell_text, column_label};
    let phasing = Phasing::build(project, usage.period, crate::availability::LevelBasis::Day);
    let lines: Vec<(String, Key, bool)> = if usage.resources {
        project
            .resources
            .iter()
            .map(|r| (r.name.clone(), Key::Resource(r.id), r.kind == crate::model::ResourceKind::Material))
            .collect()
    } else {
        project
            .tasks
            .iter()
            .enumerate()
            .map(|(row, t)| (format!("{}{}", "  ".repeat(t.outline_level as usize), t.name), Key::Task(row), false))
            .collect()
    };
    let periods = phasing.periods.len();
    if lines.is_empty() || periods == 0 {
        return Vec::new();
    }
    let name_w = 150.0_f32.min(layout.width * 0.35);
    let column_w = 54.0;
    let per_page = (((layout.width - name_w) / column_w).floor() as usize).max(1);
    let title = if usage.resources { "Resource Usage" } else { "Task Usage" };
    let mut pages = Vec::new();
    let down = lines.chunks(layout.rows_per_page(TABLE_HEAD));
    let down_count = down.len();
    for (d, chunk) in lines.chunks(layout.rows_per_page(TABLE_HEAD)).enumerate() {
        for first in (0..periods).step_by(per_page) {
            let last = (first + per_page).min(periods);
            let mut content = Content::new();
            let subtitle = format!(
                "{title}, work by {} (page {} of {} down)",
                usage.period.label().to_lowercase(),
                d + 1,
                down_count
            );
            let mut y = masthead(&mut content, layout, &project.name, &subtitle);
            y -= 14.0;
            filled_rect(&mut content, ink::BAND, 0.0, y - 12.0, layout.width, 14.0);
            text(&mut content, Name(b"F2"), 6.5, ink::SOFT, 3.0, y - 8.0, if usage.resources { "Resource Name" } else { "Task Name" });
            for (n, column) in (first..last).enumerate() {
                let x = name_w + n as f32 * column_w;
                let label = column_label(usage.period, phasing.periods[column]);
                text(&mut content, Name(b"F2"), 6.5, ink::SOFT, x + 3.0, y - 8.0, &fit(&label, 6.5, column_w - 6.0));
            }
            y -= 14.0;
            for (name, key, units) in chunk {
                let values = phasing.values(project, *key, Detail::Work);
                text(&mut content, Name(b"F1"), 7.0, ink::TEXT, 3.0, y - 8.0, &fit(name, 7.0, name_w - 6.0));
                for (n, column) in (first..last).enumerate() {
                    let value = values.get(column).copied().unwrap_or(0.0);
                    let cell = cell_text(Detail::Work, value, *units, &project.currency_symbol);
                    let x = name_w + n as f32 * column_w;
                    text(&mut content, Name(b"F1"), 7.0, ink::TEXT, x + 3.0, y - 8.0, &cell);
                }
                y -= layout.row_h;
            }
            pages.push(content.finish().to_vec());
        }
    }
    pages
}

/// Break text into lines no wider than `width`, at spaces where it can and
/// mid-word where one word is wider than the line. Line breaks already in the
/// text are kept.
fn wrap(value: &str, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in value.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text_width(&candidate, size) <= width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            let mut piece = String::new();
            for c in word.chars() {
                if !piece.is_empty() && text_width(&format!("{piece}{c}"), size) > width {
                    out.push(std::mem::take(&mut piece));
                }
                piece.push(c);
            }
            line = piece;
        }
        out.push(line);
    }
    out
}

/// The task notes, on pages of their own: each task that has notes, by its
/// row number and name, and the notes under it.
fn notes_pages(project: &Project, layout: &Layout) -> Vec<Vec<u8>> {
    let noted: Vec<usize> =
        (0..project.tasks.len()).filter(|&i| !project.tasks[i].notes.trim().is_empty()).collect();
    let mut pages = Vec::new();
    let mut content: Option<(Content, f32)> = None;
    let line_h = 10.0;
    let floor = 4.0;
    for index in noted {
        let task = &project.tasks[index];
        let lines = wrap(task.notes.trim(), 7.5, layout.width - 16.0);
        let mut queue = vec![(true, format!("{}  {}", index + 1, task.name))];
        queue.extend(lines.into_iter().map(|line| (false, line)));
        for (heading, line) in queue {
            let needs_page = content.as_ref().is_none_or(|(_, y)| *y - line_h < floor);
            if needs_page {
                if let Some((done, _)) = content.take() {
                    pages.push(done.finish().to_vec());
                }
                let mut fresh = Content::new();
                let subtitle = if pages.is_empty() { "Notes" } else { "Notes (continued)" };
                let y = masthead(&mut fresh, layout, &project.name, subtitle) - 14.0;
                content = Some((fresh, y));
            }
            if let Some((page, y)) = content.as_mut() {
                // A gap above each task's heading, so one task's notes do not
                // run into the next.
                if heading && *y < layout.height - 60.0 {
                    *y -= 4.0;
                }
                let (font, x) = if heading { (Name(b"F2"), 0.0) } else { (Name(b"F1"), 16.0) };
                let line = fit(&line, 7.5, layout.width - x);
                text(page, font, 7.5, ink::TEXT, x, *y - 8.0, &line);
                *y -= line_h;
            }
        }
    }
    if let Some((done, _)) = content {
        pages.push(done.finish().to_vec());
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::templates;

    fn plan() -> Project {
        let start = NaiveDate::from_ymd_opt(2026, 8, 17)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap();
        let mut project = templates::build(templates::by_id("simple").unwrap(), start);
        crate::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn a_page_range_keeps_exactly_the_pages_asked_for() {
        let sheets: Vec<Vec<u8>> = (1..=7u8).map(|n| vec![n]).collect();

        assert_eq!(choose_pages(sheets.clone(), None).len(), 7, "no range means all");
        assert_eq!(
            choose_pages(sheets.clone(), Some((2, 4))),
            vec![vec![2], vec![3], vec![4]],
            "one based and inclusive at both ends"
        );
        assert_eq!(choose_pages(sheets.clone(), Some((1, 1))), vec![vec![1]]);
        assert_eq!(choose_pages(sheets.clone(), Some((7, 7))), vec![vec![7]]);
    }

    #[test]
    fn a_nonsense_range_is_corrected_rather_than_refused() {
        // The numbers come from two boxes a planner types in. Printing nothing
        // because a digit was mistyped is not a useful answer.
        let sheets: Vec<Vec<u8>> = (1..=5u8).map(|n| vec![n]).collect();

        assert_eq!(
            choose_pages(sheets.clone(), Some((4, 2))),
            vec![vec![2], vec![3], vec![4]],
            "backwards is read the way round it was meant"
        );
        assert_eq!(
            choose_pages(sheets.clone(), Some((3, 99))).len(),
            3,
            "past the end stops at the end"
        );
        assert_eq!(
            choose_pages(sheets.clone(), Some((0, 2))),
            vec![vec![1], vec![2]],
            "there is no page zero"
        );
        assert!(choose_pages(Vec::new(), Some((1, 3))).is_empty());
    }

    #[test]
    fn a_rendered_plan_is_a_pdf() {
        let bytes = render(&plan(), &PrintOptions::default());
        assert!(bytes.starts_with(b"%PDF-"), "it has to say what it is");
        assert!(bytes.ends_with(b"%%EOF\n") || bytes.ends_with(b"%%EOF"));
        assert!(bytes.len() > 1000, "and actually contain the plan");
    }

    #[test]
    fn an_empty_plan_still_produces_a_valid_document() {
        // A printer handed a zero page document is a worse outcome than a
        // printer handed a blank sheet.
        let mut project = plan();
        project.tasks.clear();
        project.resources.clear();
        let bytes = render(&project, &PrintOptions::default());
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn the_network_diagram_calendar_and_reports_print() {
        let project = plan();
        let only = |view| PrintOptions {
            include_chart: false,
            include_table: false,
            include_resources: false,
            view: Some(view),
            ..PrintOptions::default()
        };
        let empty = render(&project, &PrintOptions { view: None, ..only(ViewPrint::Calendar) });
        for (view, says) in [
            (ViewPrint::Network { descriptive: false }, "Network Diagram"),
            (ViewPrint::Calendar, "Calendar"),
            (
                ViewPrint::Report {
                    kind: crate::view::report::ReportKind::ProjectOverview,
                    period: crate::earned_value::Period::Week,
                },
                "Project Overview report",
            ),
        ] {
            let bytes = render(&project, &only(view));
            assert!(bytes.len() > empty.len(), "{says} adds pages");
            assert!(String::from_utf8_lossy(&bytes).contains(says), "{says}");
        }
    }

    #[test]
    fn a_usage_view_prints_its_own_pages() {
        let project = plan();
        let without = render(&project, &PrintOptions::default());
        for resources in [false, true] {
            let usage = UsagePrint { resources, period: crate::earned_value::Period::Week };
            let with = render(&project, &PrintOptions { usage: Some(usage), ..PrintOptions::default() });
            assert!(with.len() > without.len(), "the usage pages add to the document");
            let only = render(
                &project,
                &PrintOptions {
                    include_chart: false,
                    include_table: false,
                    include_resources: false,
                    usage: Some(usage),
                    ..PrintOptions::default()
                },
            );
            assert!(only.starts_with(b"%PDF-"));
            assert!(String::from_utf8_lossy(&only).contains(if resources { "Resource Usage" } else { "Task Usage" }));
        }
    }

    #[test]
    fn leaving_a_section_out_makes_a_shorter_document() {
        let project = plan();
        let everything = render(&project, &PrintOptions::default());
        let chart_only = render(
            &project,
            &PrintOptions {
                include_table: false,
                include_resources: false,
                ..PrintOptions::default()
            },
        );
        assert!(chart_only.len() < everything.len());
    }

    #[test]
    fn orientation_turns_the_page_over() {
        let landscape = PrintOptions::default();
        let portrait = PrintOptions {
            orientation: Orientation::Portrait,
            ..landscape.clone()
        };
        assert_eq!(landscape.page(), (A4.height, A4.width));
        assert_eq!(portrait.page(), (A4.width, A4.height));
    }

    #[test]
    fn a_margin_is_given_in_millimetres_and_used_in_points() {
        // 25.4mm is an inch, and an inch is 72 points.
        let mut options = PrintOptions::default();
        options.setup.margins = Margins::all(25.4);
        let frame = Frame::new(&options);
        assert!((frame.left - 72.0).abs() < 0.01);
        assert!((frame.page_w - frame.right - 72.0).abs() < 0.01);
    }

    #[test]
    fn text_is_measured_rather_than_guessed_at() {
        // A rough average would make truncation cut early or overrun.
        let narrow = text_width("lllll", 10.0);
        let wide = text_width("MMMMM", 10.0);
        assert!(wide > narrow * 2.0, "Helvetica is not monospaced");
    }

    #[test]
    fn a_name_too_long_for_its_column_is_cut_with_an_ellipsis() {
        let cut = fit("Deliver workstream one and everything after it", 7.0, 40.0);
        assert!(cut.ends_with('\u{2026}'));
        assert!(text_width(&cut, 7.0) <= 40.0);
    }

    #[test]
    fn totals_count_each_task_once_not_again_through_its_summary() {
        let mut project = plan();
        for task in project.tasks.iter_mut() {
            task.fixed_cost = 100.0;
        }
        crate::schedule(&mut project).unwrap();
        let summaries = (0..project.tasks.len()).filter(|&i| project.is_summary(i)).count();
        assert!(summaries > 0, "the sample needs a summary to test against");
        let leaves: Vec<usize> = (0..project.tasks.len()).filter(|&i| !project.is_summary(i)).collect();
        let (work, cost) = totals(&project);
        let leaf_work: i64 = leaves.iter().map(|&i| project.tasks[i].scheduled.work_minutes).sum();
        let leaf_cost: f64 = leaves.iter().map(|&i| project.tasks[i].scheduled.cost).sum();
        assert_eq!(work, leaf_work);
        assert!((cost - leaf_cost).abs() < 0.01, "{cost} vs {leaf_cost}");
    }

    #[test]
    fn the_ellipsis_is_written_as_its_win_ansi_byte_not_a_question_mark() {
        assert_eq!(encode("Cut\u{2026}"), b"Cut\x85");
        assert_eq!(encode("caf\u{e9} \u{2013} \u{20AC}5"), b"caf\xe9 \x96 \x805");
        assert_eq!(encode("\u{65e5}"), b"?");
    }

    #[test]
    fn a_name_that_fits_is_left_alone() {
        assert_eq!(fit("Kickoff", 7.0, 200.0), "Kickoff");
    }

    #[test]
    fn text_outside_the_single_byte_range_does_not_corrupt_the_stream() {
        // The standard fonts are single byte encoded. Replacing is honest;
        // writing the raw bytes would produce a broken document.
        assert_eq!(encode("Phase \u{2192} two"), b"Phase ? two".to_vec());
    }

    #[test]
    fn a_long_plan_runs_onto_more_pages_than_a_short_one() {
        let short = plan();
        let mut long = plan();
        let template = long.tasks[1].clone();
        for _ in 0..200 {
            let mut task = template.clone();
            task.id = long.allocate_task_id();
            long.tasks.push(task);
        }
        crate::schedule(&mut long).unwrap();

        let options = PrintOptions::default();
        assert!(page_count(&long, &options) > page_count(&short, &options));
    }

    /// The text drawn on a page, in the order it is drawn.
    fn words(page: &[u8]) -> String {
        let text = String::from_utf8_lossy(page);
        let mut out = String::new();
        for piece in text.split('(').skip(1) {
            if let Some(end) = piece.find(") Tj") {
                out.push_str(&piece[..end]);
                out.push('|');
            }
        }
        out
    }

    fn pages_of(project: &Project, options: &PrintOptions) -> Vec<Vec<u8>> {
        finished(project, options, &Frame::new(options))
    }

    /// A plan of `weeks` one-week tasks end to end, so it is a known length.
    fn long_plan(weeks: usize) -> Project {
        let mut project = plan();
        let template = project.tasks.iter().find(|t| t.duration_minutes > 0).cloned().unwrap();
        project.tasks.clear();
        project.links.clear();
        let mut previous = None;
        for n in 0..weeks {
            let mut task = template.clone();
            task.id = project.allocate_task_id();
            task.name = format!("Week {n}");
            task.outline_level = 1;
            task.duration_minutes = 5 * 8 * 60;
            task.assignments.clear();
            task.notes = String::new();
            if let Some(before) = previous {
                project.links.push(crate::model::Link {
                    predecessor: before,
                    successor: task.id,
                    kind: crate::model::LinkType::FS,
                    lag_minutes: 0,
                    lag_format: Default::default(),
                });
            }
            previous = Some(task.id);
            project.tasks.push(task);
        }
        crate::schedule(&mut project).unwrap();
        project
    }

    fn chart_only() -> PrintOptions {
        PrintOptions { include_table: false, include_resources: false, ..PrintOptions::default() }
    }

    #[test]
    fn the_footer_numbers_every_page_and_the_count_is_of_the_whole_print() {
        let project = plan();
        let mut options = PrintOptions::default();
        options.setup.footer.center = "Page &[Page] of &[Pages]".to_string();
        let pages = pages_of(&project, &options);
        let total = pages.len();
        assert!(total >= 2);
        for (index, page) in pages.iter().enumerate() {
            assert!(words(page).contains(&format!("Page {} of {total}", index + 1)));
        }

        // Printing pages 2 to 2 still says "Page 2", as Project does.
        options.pages = Some((2, 2));
        let chosen = choose_pages(pages_of(&project, &options), options.pages);
        assert!(words(&chosen[0]).contains(&format!("Page 2 of {total}")));
    }

    #[test]
    fn the_first_page_number_can_be_set() {
        let mut options = PrintOptions::default();
        options.setup.first_page_number = Some(5);
        let pages = pages_of(&plan(), &options);
        assert!(words(&pages[0]).contains("Page 5"));
    }

    #[test]
    fn header_codes_are_replaced_and_unknown_ones_kept() {
        let mut project = plan();
        project.company = "Northwind".to_string();
        project.manager = "Ada".to_string();
        let stamp = Stamp {
            file: "plan.aprj".to_string(),
            view: "Gantt Chart".to_string(),
            printed: NaiveDate::from_ymd_opt(2026, 9, 1).unwrap().and_hms_opt(14, 30, 0),
        };
        let said = expand(
            "&[Project Title] / &[Company Name] / &[Manager Name] / &[File] / &[View] / &[Date] &[Time] / &[Page] of &[Pages] / &[Nonsense]",
            &project,
            &stamp,
            3,
            9,
        );
        assert_eq!(
            said,
            format!("{} / Northwind / Ada / plan.aprj / Gantt Chart / 01 Sep 2026 14:30 / 3 of 9 / &[Nonsense]", project.name)
        );
    }

    #[test]
    fn the_default_legend_names_the_file_and_date_on_every_chart_page() {
        let mut options = chart_only();
        options.stamp.file = "plan.aprj".to_string();
        for page in pages_of(&plan(), &options) {
            let said = words(&page);
            assert!(said.contains("Project: plan.aprj"), "{said}");
            assert!(said.contains("Milestone"));
        }
    }

    #[test]
    fn a_legend_page_comes_last_and_the_chart_pages_have_none() {
        let mut options = chart_only();
        options.setup.legend_on = LegendOn::LegendPage;
        let pages = pages_of(&plan(), &options);
        let (last, chart) = pages.split_last().unwrap();
        assert!(words(last).contains("Milestone"));
        assert!(chart.iter().all(|page| !words(page).contains("Milestone")));

        options.setup.legend_on = LegendOn::None;
        assert_eq!(pages_of(&plan(), &options).len(), chart.len());
    }

    #[test]
    fn a_long_timescale_runs_across_pages_down_then_across() {
        let project = long_plan(40);
        let mut options = chart_only();
        // A week to 36 points: forty weeks need several pages across.
        options.day_width = Some(36.0 / 7.0);
        let frame = Frame::new(&options);
        let layout = frame.layout(true, 1.0);
        let across = strips(options.span(&project), &layout, &options);
        assert!(across.len() >= 3, "{} pages across", across.len());
        let pages = compose(&project, &options, &frame, 1.0);
        let down = project.tasks.len().div_ceil(layout.rows_per_page(CHART_HEAD));
        assert_eq!(pages.len(), across.len() * down);
        // Down first: the second page is below the first, not beside it.
        if down > 1 {
            assert_eq!(pages[1].kind, Kind::Chart { across: 0, of_across: across.len(), down: 1, of_down: down });
        }
        // The pages meet: each starts where the one before it ended.
        for pair in across.windows(2) {
            assert_eq!(pair[0].to, pair[1].from);
        }
        assert!(across.last().unwrap().to >= options.span(&project).1);
    }

    #[test]
    fn the_names_print_on_the_first_page_across_unless_asked_for_on_all() {
        let project = long_plan(40);
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        let layout = Frame::new(&options).layout(true, 1.0);
        let across = strips(options.span(&project), &layout, &options);
        assert!(across[0].names && !across[1].names);
        assert_eq!(across[1].x, 0.0, "a later page gives the timescale the whole width");

        options.setup.columns_on_all_pages = true;
        let across = strips(options.span(&project), &layout, &options);
        assert!(across.iter().all(|strip| strip.names && strip.x == layout.label_w));
    }

    #[test]
    fn fitting_the_timescale_fills_the_last_page() {
        let project = long_plan(40);
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        options.setup.fit_timescale_to_page = true;
        let layout = Frame::new(&options).layout(true, 1.0);
        let span = options.span(&project);
        let across = strips(span, &layout, &options);
        let last = across.last().unwrap();
        let end = last.at(span.1);
        assert!((end - (last.x + last.width)).abs() < 1.0, "ends at {end}, page ends at {}", last.x + last.width);
    }

    #[test]
    fn fit_to_one_page_shrinks_until_it_fits() {
        let project = long_plan(40);
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        let natural = page_count(&project, &options);
        assert!(natural > 1);
        options.setup.scaling = Scaling::FitTo { wide: 1, tall: 1 };
        assert_eq!(page_count(&project, &options), 1);
        let frame = Frame::new(&options);
        assert!(scale_of(&project, &options, &frame) < 1.0);

        // A plan that already fits is not enlarged.
        options.setup.scaling = Scaling::FitTo { wide: 50, tall: 50 };
        assert_eq!(scale_of(&project, &options, &frame), 1.0);
    }

    #[test]
    fn adjusting_the_scale_changes_how_many_pages_it_takes() {
        let project = long_plan(40);
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        options.setup.scaling = Scaling::AdjustTo(50);
        let half = page_count(&project, &options);
        options.setup.scaling = Scaling::AdjustTo(200);
        let double = page_count(&project, &options);
        assert!(double > half);
        // Kept to Project's 10% to 500%.
        options.setup.scaling = Scaling::AdjustTo(1);
        assert_eq!(scale_of(&project, &options, &Frame::new(&options)), 0.1);
    }

    #[test]
    fn printing_a_date_range_prints_only_that_stretch_of_the_timescale() {
        let project = long_plan(40);
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        let whole = page_count(&project, &options);
        let from = project.tasks[4].scheduled.start.date();
        options.dates = Some((from, from + chrono::Duration::days(13)));
        let span = options.span(&project);
        assert_eq!(span.0, from.and_hms_opt(0, 0, 0).unwrap());
        assert_eq!(span.1, (from + chrono::Duration::days(14)).and_hms_opt(0, 0, 0).unwrap(), "the last day is included");
        assert!(page_count(&project, &options) < whole);

        // Backwards is read the way round it was meant.
        options.dates = Some((from + chrono::Duration::days(13), from));
        assert_eq!(options.span(&project), span);
    }

    #[test]
    fn blank_pages_can_be_left_out() {
        let mut project = long_plan(40);
        // Only the first and last rows have bars far apart; the rows between
        // are moved off so the middle pages across are empty.
        let last = project.tasks.len() - 1;
        let keep = [0, last];
        project.tasks = project
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, _)| keep.contains(i))
            .map(|(_, t)| t.clone())
            .collect();
        let mut options = chart_only();
        options.day_width = Some(36.0 / 7.0);
        let with_blanks = page_count(&project, &options);
        options.setup.blank_pages = false;
        let without = page_count(&project, &options);
        assert!(without < with_blanks, "{without} is not fewer than {with_blanks}");
    }

    #[test]
    fn notes_print_on_pages_of_their_own_at_the_end() {
        let mut project = plan();
        project.tasks[1].notes = "Ring the supplier before Friday.".to_string();
        let mut options = PrintOptions::default();
        let without = pages_of(&project, &options).len();
        options.setup.notes = true;
        let pages = pages_of(&project, &options);
        assert_eq!(pages.len(), without + 1);
        assert!(words(pages.last().unwrap()).contains("Ring the supplier before Friday."));
    }

    #[test]
    fn long_text_wraps_at_spaces_and_a_long_word_is_broken() {
        let lines = wrap("one two three four five six", 7.0, 40.0);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| text_width(line, 7.0) <= 40.0));
        let broken = wrap("Supercalifragilisticexpialidocious", 7.0, 30.0);
        assert!(broken.len() > 1);
        assert_eq!(broken.concat(), "Supercalifragilisticexpialidocious");
    }

    #[test]
    fn borders_follow_page_setup() {
        let frame = Frame::new(&PrintOptions::default());
        let strokes = |borders, kind| {
            let mut content = Content::new();
            border(&mut content, borders, &frame, kind);
            let bytes = content.finish();
            String::from_utf8_lossy(&bytes).lines().filter(|line| line.trim() == "S").count()
        };
        let middle = Kind::Chart { across: 1, of_across: 3, down: 1, of_down: 3 };
        let corner = Kind::Chart { across: 0, of_across: 3, down: 0, of_down: 3 };
        assert_eq!(strokes(Borders::EveryPage, middle), 4);
        assert_eq!(strokes(Borders::OuterPages, middle), 0);
        assert_eq!(strokes(Borders::OuterPages, corner), 2);
        assert_eq!(strokes(Borders::None, corner), 0);
    }
}
