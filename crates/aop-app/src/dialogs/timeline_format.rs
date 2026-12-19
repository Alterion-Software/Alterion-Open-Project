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

        let body = div()
            .flex()
            .flex_col()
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
}
