//! The Timeline's Format tab, as a dialog opened from the band's FORMAT
//! corner: Show/Hide, Date Format, Text Styles, the bars' colour, and
//! Display as Bar or as Callout for the selected tasks.

use gpui::{Context, Entity, FocusHandle, SharedString, Window, div, prelude::*, px};

use aop_core::view::timeline::TimelineFormat;

use crate::controls::Button;
use crate::extra_dialogs::{frame, note, take_focus};
use crate::state::{AppState, Edit};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

/// The bar colours offered: Project's Task Bar fill swatches, by name.
const COLOURS: [(&str, &str); 6] = [
    ("Theme", ""),
    ("Blue", "#4472c4"),
    ("Green", "#70ad47"),
    ("Orange", "#ed7d31"),
    ("Purple", "#7030a0"),
    ("Grey", "#7f7f7f"),
];

/// The name sizes offered, in points; 0 is the band's own.
const SIZES: [f32; 5] = [0.0, 8.0, 9.0, 10.0, 11.0];

impl AppState {
    /// Change the Timeline's format, as one undoable edit.
    pub fn set_timeline_format(&mut self, change: impl FnOnce(&mut TimelineFormat)) {
        let mut format = self.project.timeline_format.clone();
        change(&mut format);
        if format == self.project.timeline_format {
            return;
        }
        self.checkpoint_unscripted();
        self.project.timeline_format = format;
        self.dirty = true;
    }

    /// Add Timeline Bar (`true`) or take the last one away, whose tasks go
    /// onto the bar above it.
    pub fn change_timeline_bars(&mut self, add: bool) {
        let count = self.project.timeline_format.bar_count();
        let next = if add { (count + 1).min(TimelineFormat::MOST_BARS) } else { count.saturating_sub(1).max(1) };
        if next == count {
            return;
        }
        self.checkpoint_unscripted();
        self.project.timeline_format.bars = next;
        for task in &mut self.project.tasks {
            task.timeline_bar = task.timeline_bar.min(next - 1);
        }
        self.dirty = true;
        self.status = format!("The timeline has {next} bar{}", if next == 1 { "" } else { "s" });
    }

    /// Put the selected tasks on timeline bar `bar` (from 0), and on the
    /// timeline if they were not.
    pub fn move_to_timeline_bar(&mut self, bar: u8) {
        let bar = bar.min(self.project.timeline_format.bar_count() - 1);
        let rows: Vec<usize> = self.selection.iter().copied().filter(|&r| r < self.project.tasks.len()).collect();
        if rows.iter().all(|&r| self.project.tasks[r].on_timeline && self.project.tasks[r].timeline_bar == bar) {
            return;
        }
        self.checkpoint_unscripted();
        for row in rows {
            self.project.tasks[row].on_timeline = true;
            self.project.tasks[row].timeline_bar = bar;
        }
        self.dirty = true;
    }

    /// Display as Callout (`true`) or as Bar for the selected tasks, putting
    /// them on the Timeline if they were not.
    pub fn set_timeline_callout(&mut self, callout: bool) {
        let rows: Vec<usize> = self.selection.iter().copied().filter(|&r| r < self.project.tasks.len()).collect();
        if rows.iter().all(|&r| self.project.tasks[r].on_timeline && self.project.tasks[r].timeline_callout == callout) {
            return;
        }
        self.checkpoint_unscripted();
        for row in rows {
            let task = &mut self.project.tasks[row];
            task.on_timeline = true;
            task.timeline_callout = callout;
        }
        self.dirty = true;
        self.status = if callout { "Shown as callouts on the Timeline".into() } else { "Shown as bars on the Timeline".into() };
    }
}

/// Copy Timeline: the timeline as a picture, with the same tasks as text
/// beside it for programs that take text only.
pub fn copy_timeline(state: &Entity<AppState>, cx: &mut gpui::App) {
    let (svg, text) = {
        let s = state.read(cx);
        let pattern = crate::state::date_pattern_in_use();
        (
            aop_core::view::timeline::timeline_svg(&s.project, 900.0, pattern),
            aop_core::view::timeline::timeline_text(&s.project, pattern),
        )
    };
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes());
    cx.write_to_clipboard(gpui::ClipboardItem {
        entries: vec![
            gpui::ClipboardEntry::Image(image),
            gpui::ClipboardEntry::String(gpui::ClipboardString::new(text)),
        ],
    });
    state.edit(cx, |s| s.status = "Copied the timeline as a picture and as text".into());
}

pub struct TimelineFormatDialog {
    shared: Shared,
    focus: FocusHandle,
}

impl TimelineFormatDialog {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        take_focus(&focus, window, cx);
        Self { shared: shared.clone(), focus }
    }
}

fn chip(id: String, label: String, on: bool, cx: &mut Context<TimelineFormatDialog>) -> gpui::Stateful<gpui::Div> {
    let c = *cx.colours();
    div()
        .id(SharedString::from(id))
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if on { c.accent } else { c.line })
        .when(on, |d| d.bg(c.accent_dim))
        .cursor_pointer()
        .text_size(px(text::BODY))
        .child(label)
}

impl Render for TimelineFormatDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state: Entity<AppState> = self.shared.state.clone();
        let format = state.read(cx).project.timeline_format.clone();
        let selected = !state.read(cx).selection.is_empty();
        let heading = |label: &'static str| {
            div().mt(px(10.0)).mb(px(4.0)).text_size(px(text::SMALL)).text_color(c.ink_faint).child(label)
        };

        let mut shows = div().flex().flex_wrap().gap(px(6.0));
        let toggles: [(&str, bool, fn(&mut TimelineFormat)); 4] = [
            ("Start and Finish", format.show_start_finish, |f| f.show_start_finish = !f.show_start_finish),
            ("Task Dates", format.show_task_dates, |f| f.show_task_dates = !f.show_task_dates),
            ("Timescale", format.show_timescale, |f| f.show_timescale = !f.show_timescale),
            ("Today", format.show_today, |f| f.show_today = !f.show_today),
        ];
        for (n, (label, on, flip)) in toggles.into_iter().enumerate() {
            let state = state.clone();
            shows = shows.child(
                chip(format!("tl-show-{n}"), label.to_string(), on, cx)
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.set_timeline_format(flip))),
            );
        }

        let mut dates = div().flex().flex_wrap().gap(px(6.0));
        for (n, (label, pattern)) in TimelineFormat::DATE_FORMATS.iter().enumerate() {
            let state = state.clone();
            let pattern = pattern.to_string();
            let on = format.date_format == pattern;
            dates = dates.child(chip(format!("tl-date-{n}"), label.to_string(), on, cx).on_click(move |_, _, cx| {
                let pattern = pattern.clone();
                state.edit(cx, |s| s.set_timeline_format(|f| f.date_format = pattern))
            }));
        }

        let mut colours = div().flex().flex_wrap().gap(px(6.0));
        for (n, (label, value)) in COLOURS.iter().enumerate() {
            let state = state.clone();
            let value = value.to_string();
            let on = format.bar_colour == value;
            colours = colours.child(chip(format!("tl-colour-{n}"), label.to_string(), on, cx).on_click(move |_, _, cx| {
                let value = value.clone();
                state.edit(cx, |s| s.set_timeline_format(|f| f.bar_colour = value))
            }));
        }

        let mut styles = div().flex().flex_wrap().gap(px(6.0));
        for (n, size) in SIZES.iter().copied().enumerate() {
            let state = state.clone();
            let label = if size == 0.0 { "Default size".to_string() } else { format!("{size} pt") };
            styles = styles.child(
                chip(format!("tl-size-{n}"), label, format.text_size_pt == size, cx)
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.set_timeline_format(|f| f.text_size_pt = size))),
            );
        }
        {
            let state = state.clone();
            styles = styles.child(
                chip("tl-bold".into(), "Bold".into(), format.text_bold, cx)
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.set_timeline_format(|f| f.text_bold = !f.text_bold))),
            );
        }

        let (as_bar, as_callout) = (state.clone(), state.clone());
        let current = div()
            .flex()
            .gap(px(6.0))
            .child(
                Button::new("tl-as-bar", "Display as Bar")
                    .disabled(!selected)
                    .on_click(move |_, _, cx| as_bar.edit(cx, |s| s.set_timeline_callout(false))),
            )
            .child(
                Button::new("tl-as-callout", "Display as Callout")
                    .disabled(!selected)
                    .on_click(move |_, _, cx| as_callout.edit(cx, |s| s.set_timeline_callout(true))),
            );

        let count = format.bar_count();
        let (adding, removing) = (state.clone(), state.clone());
        let mut bars = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                Button::new("tl-add-bar", "Add Timeline Bar")
                    .disabled(count >= TimelineFormat::MOST_BARS)
                    .on_click(move |_, _, cx| adding.edit(cx, |s| s.change_timeline_bars(true))),
            )
            .child(
                Button::new("tl-remove-bar", "Remove Last Bar")
                    .disabled(count <= 1)
                    .on_click(move |_, _, cx| removing.edit(cx, |s| s.change_timeline_bars(false))),
            );
        if count > 1 {
            for bar in 0..count {
                let state = state.clone();
                bars = bars.child(
                    chip(format!("tl-bar-{bar}"), format!("Selection to bar {}", bar + 1), false, cx)
                        .when(!selected, |chip| chip.opacity(0.5))
                        .on_click(move |_, _, cx| state.edit(cx, |s| s.move_to_timeline_bar(bar))),
                );
            }
        }

        let body = div()
            .flex()
            .flex_col()
            .child(heading("TIMELINE BARS"))
            .child(bars)
            .child(heading("SHOW/HIDE"))
            .child(shows)
            .child(heading("DATE FORMAT"))
            .child(dates)
            .child(heading("TEXT STYLES"))
            .child(styles)
            .child(heading("TASK BAR COLOUR"))
            .child(colours)
            .child(heading("CURRENT SELECTION"))
            .child(current)
            .child(note("Changes show on the Timeline as they are made, and Undo takes each back.", false, cx));
        let foot = vec![
            Button::new("tl-copy", "Copy Timeline")
                .on_click(cx.listener(|this, _, _, cx| copy_timeline(&this.shared.state, cx)))
                .into_any_element(),
            Button::new("tl-reset", "Reset")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.shared.state.edit(cx, |s| s.set_timeline_format(|f| *f = TimelineFormat::default()))
                }))
                .into_any_element(),
            Button::new("tl-close", "Close")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.shared.state.edit(cx, |s| s.dialog = None)))
                .into_any_element(),
        ];
        frame("Timeline Format", 560.0, &self.focus, body, foot, &state, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_format_and_callouts_are_undoable_edits() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.select(0);
        state.set_timeline_format(|f| f.show_today = false);
        assert!(!state.project.timeline_format.show_today);
        state.set_timeline_callout(true);
        assert!(state.project.tasks[0].on_timeline && state.project.tasks[0].timeline_callout);
        state.undo();
        assert!(!state.project.tasks[0].timeline_callout);
        state.undo();
        assert!(state.project.timeline_format.show_today);
    }

    #[test]
    fn timeline_bars_are_added_filled_and_taken_away() {
        let mut state = AppState::new();
        state.append_task("Design");
        state.select(0);
        state.change_timeline_bars(true);
        state.change_timeline_bars(true);
        assert_eq!(state.project.timeline_format.bar_count(), 3);
        state.move_to_timeline_bar(2);
        assert_eq!(state.project.tasks[0].timeline_bar, 2);
        assert!(state.project.tasks[0].on_timeline);
        state.change_timeline_bars(false);
        assert_eq!(state.project.tasks[0].timeline_bar, 1, "a removed bar's tasks move up");
        state.undo();
        assert_eq!(state.project.tasks[0].timeline_bar, 2);
    }
}
