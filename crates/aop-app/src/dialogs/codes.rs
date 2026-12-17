//! Outline Code definition and WBS Code Definition, the two dialogs that
//! describe a hierarchical code with a mask.
//!
//! Project draws the mask the same way in both: one row per level, saying
//! what the level holds (Sequence), how long it is (Length) and what follows
//! it (Separator). The shared editor below is that table, and each dialog
//! adds what is its own: a lookup table for an outline code, a prefix for
//! the WBS.

use aop_core::outline_code;
use aop_core::parity::{CodeCharacters, CodeMaskLevel, OutlineCodeDefinition, OutlineCodeValue, WbsMask};

use super::*;

/// How many outline codes Project offers: Outline Code1 to Outline Code10.
const OUTLINE_CODES: u8 = 10;

const SEQUENCES: [CodeCharacters; 4] = [
    CodeCharacters::Numbers,
    CodeCharacters::UppercaseLetters,
    CodeCharacters::LowercaseLetters,
    CodeCharacters::Characters,
];

const SEPARATORS: [&str; 4] = [".", "-", "+", "/"];

/// Every outline code being edited, kept whole so moving between them in the
/// picker loses nothing typed. Written to the plan on OK.
pub(super) struct CodeForm {
    pub number: u8,
    pub drafts: Vec<OutlineCodeDefinition>,
    pub alias: Entity<TextInput>,
    pub values: Entity<TextInput>,
}

pub(super) struct WbsForm {
    pub prefix: Entity<TextInput>,
    pub levels: Vec<CodeMaskLevel>,
}

/// Which form's mask a mask editor row changes.
#[derive(Clone, Copy)]
enum MaskOf {
    Outline,
    Wbs,
}

fn mask_of(form: &mut Form, which: MaskOf) -> Option<&mut Vec<CodeMaskLevel>> {
    match (form, which) {
        (Form::Codes(f), MaskOf::Outline) => {
            let number = f.number;
            f.drafts.iter_mut().find(|d| d.number == number).map(|d| &mut d.mask)
        }
        (Form::Wbs(f), MaskOf::Wbs) => Some(&mut f.levels),
        _ => None,
    }
}

/// The lookup table as the text box shows it: one value per line, a comma
/// and then its description.
fn values_text(values: &[OutlineCodeValue]) -> String {
    values
        .iter()
        .map(|v| if v.description.is_empty() { v.code.clone() } else { format!("{}, {}", v.code, v.description) })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_values(text: &str) -> Vec<OutlineCodeValue> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once(',') {
            Some((code, description)) => {
                OutlineCodeValue { code: code.trim().to_string(), description: description.trim().to_string() }
            }
            None => OutlineCodeValue { code: line.to_string(), description: String::new() },
        })
        .collect()
}

/// A code the mask would accept, the way Project's "Code preview" shows one.
fn preview(prefix: &str, levels: &[CodeMaskLevel]) -> String {
    let mut out = prefix.to_string();
    for (at, level) in levels.iter().enumerate() {
        let sample = match level.characters {
            CodeCharacters::Numbers => '1',
            CodeCharacters::UppercaseLetters => 'A',
            CodeCharacters::LowercaseLetters => 'a',
            CodeCharacters::Characters => '*',
        };
        out.extend(std::iter::repeat_n(sample, usize::from(level.length.max(1))));
        if at + 1 < levels.len() {
            out.push_str(&level.separator);
        }
    }
    out
}

fn is_defined(definition: &OutlineCodeDefinition) -> bool {
    !definition.alias.trim().is_empty()
        || !definition.mask.is_empty()
        || !definition.values.is_empty()
        || definition.only_listed_values
        || definition.only_leaf_values
}

impl DialogHost {
    pub(super) fn code_form(&mut self, cx: &mut Context<Self>) -> Form {
        let existing = self.shared.state.read(cx).project.outline_codes.clone();
        let drafts: Vec<OutlineCodeDefinition> = (1..=OUTLINE_CODES)
            .map(|number| {
                existing
                    .iter()
                    .find(|d| d.number == number)
                    .cloned()
                    .unwrap_or_else(|| OutlineCodeDefinition { number, ..Default::default() })
            })
            .collect();
        let alias = self.input("Outline Code1", drafts[0].alias.clone(), cx);
        let values = self.make_input("", values_text(&drafts[0].values), true, cx);
        Form::Codes(Box::new(CodeForm { number: 1, drafts, alias, values }))
    }

    pub(super) fn wbs_form(&mut self, cx: &mut Context<Self>) -> Form {
        let mask = self.shared.state.read(cx).project.wbs_mask.clone();
        Form::Wbs(WbsForm { prefix: self.input("", mask.prefix, cx), levels: mask.levels })
    }

    /// Put what the two text boxes hold into the draft they belong to.
    fn store_code_text(f: &mut CodeForm, cx: &App) {
        let (alias, values) = (f.alias.read(cx).text().to_string(), parse_values(f.values.read(cx).text()));
        if let Some(draft) = f.drafts.iter_mut().find(|d| d.number == f.number) {
            draft.alias = alias;
            draft.values = values;
        }
    }

    /// The mask table both dialogs share.
    fn mask_editor(&self, which: MaskOf, levels: &[CodeMaskLevel], cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        // Element ids are static, so each dialog's set is spelled out.
        let [seq_id, len_id, sep_id, remove_id, add_id] = match which {
            MaskOf::Outline => ["outline-seq", "outline-len", "outline-sep", "outline-remove", "outline-add-level"],
            MaskOf::Wbs => ["wbs-seq", "wbs-len", "wbs-sep", "wbs-remove", "wbs-add-level"],
        };
        let rows: Vec<AnyElement> = levels
            .iter()
            .enumerate()
            .map(|(at, level)| {
                let sequence = Select::new(
                    (seq_id, at),
                    outline_code::characters_label(level.characters),
                    SEQUENCES.iter().map(|s| Choice::plain(outline_code::characters_label(*s))).collect(),
                )
                .on_change(Self::on_pick(cx, move |form, picked, _| {
                    if let Some(mask) = mask_of(form, which)
                        && let Some(found) = SEQUENCES.iter().find(|s| outline_code::characters_label(**s) == picked)
                        && let Some(level) = mask.get_mut(at)
                    {
                        level.characters = *found;
                    }
                }));
                let mut lengths = vec![Choice::new("0", "Any")];
                lengths.extend((1..=10).map(|n| Choice::plain(n.to_string())));
                let length = Select::new((len_id, at), level.length.to_string(), lengths)
                    .on_change(Self::on_pick(cx, move |form, picked, _| {
                        if let Some(mask) = mask_of(form, which)
                            && let Ok(n) = picked.parse::<u8>()
                            && let Some(level) = mask.get_mut(at)
                        {
                            level.length = n;
                        }
                    }));
                let separator = Select::new(
                    (sep_id, at),
                    level.separator.clone(),
                    SEPARATORS.iter().map(|s| Choice::plain(*s)).collect(),
                )
                .on_change(Self::on_pick(cx, move |form, picked, _| {
                    if let Some(mask) = mask_of(form, which)
                        && let Some(level) = mask.get_mut(at)
                    {
                        level.separator = picked.to_string();
                    }
                }));
                let remove = Button::icon_only((remove_id, at), "x")
                    .tooltip("Delete this level")
                    .on_click(Self::on_form(cx, move |form, _| {
                        if let Some(mask) = mask_of(form, which)
                            && at < mask.len()
                        {
                            mask.remove(at);
                        }
                    }));
                div()
                    .flex()
                    .items_center()
                    .child(cell(Some(50.0), c).child((at + 1).to_string()))
                    .child(cell(None, c).child(sequence))
                    .child(cell(Some(90.0), c).child(length))
                    .child(cell(Some(90.0), c).child(separator))
                    .child(cell(Some(36.0), c).child(remove))
                    .into_any_element()
            })
            .collect();
        div()
            .child(table(
                &[("Level", Some(50.0)), ("Sequence", None), ("Length", Some(90.0)), ("Separator", Some(90.0)), ("", Some(36.0))],
                rows,
                c,
            ))
            .child(div().mt(px(8.0)).child(
                Button::new(add_id, "Add level").on_click(Self::on_form(
                    cx,
                    move |form, _| {
                        if let Some(mask) = mask_of(form, which) {
                            mask.push(CodeMaskLevel { separator: ".".into(), ..Default::default() });
                        }
                    },
                )),
            ))
    }

    // ------------------------------------------------------- outline codes

    pub(super) fn outline_codes(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Codes(f) = form else { return self.message_box("Outline Code Definition", "", cx) };
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let Some(draft) = f.drafts.iter().find(|d| d.number == f.number).cloned() else {
            return self.message_box("Outline Code Definition", "", cx);
        };
        // The problems are worked out from what is typed now, so the table
        // can be put right before OK rather than refused after it.
        let mut checked = draft.clone();
        checked.values = parse_values(f.values.read(cx).text());
        let problems: Vec<String> = outline_code::validate_table(&checked)
            .into_iter()
            .map(|(row, problem)| format!("Row {}: {problem}", row + 1))
            .collect();

        let picker = Select::new(
            "code-number",
            f.number.to_string(),
            f.drafts
                .iter()
                .map(|d| {
                    let name = format!("Outline Code{}", d.number);
                    let label = if d.alias.trim().is_empty() { name } else { format!("{name} ({})", d.alias) };
                    Choice::new(d.number.to_string(), label)
                })
                .collect(),
        )
        .on_change(Self::on_pick(cx, |form, picked, cx| {
            if let Form::Codes(f) = form
                && let Ok(number) = picked.parse::<u8>()
                && number != f.number
            {
                Self::store_code_text(f, cx);
                f.number = number;
                if let Some(next) = f.drafts.iter().find(|d| d.number == number) {
                    let (alias, values) = (next.alias.clone(), values_text(&next.values));
                    f.alias.update(cx, |input, cx| input.set_text(alias, cx));
                    f.values.update(cx, |input, cx| input.set_text(values, cx));
                }
            }
        }));

        let body = div()
            .child(form_row("Outline code", c).child(div().flex_1().child(picker)))
            .child(form_row("Rename to", c).child(grow(f.alias.clone())))
            .child(heading("Code mask", c))
            .child(self.mask_editor(MaskOf::Outline, &draft.mask, cx))
            .child(hint(format!("Code preview: {}", preview("", &draft.mask)), c))
            .child(heading("Lookup table", c))
            .child(hint("One value per line, written in full with its separators, then a comma and a description.", c).mt(px(0.0)).mb(px(8.0)))
            .child(div().min_h(px(110.0)).font_family(mono).text_size(px(11.5)).child(f.values.clone()))
            .children(problems.into_iter().take(6).map(|p| hint(p, c).text_color(c.danger)))
            .child(opt_check(
                "code-only-listed",
                "Only allow codes listed in the lookup table",
                draft.only_listed_values,
                Self::on_toggle(cx, |form| {
                    if let Form::Codes(f) = form
                        && let Some(d) = f.drafts.iter_mut().find(|d| d.number == f.number)
                    {
                        d.only_listed_values = !d.only_listed_values;
                    }
                }),
                cx,
            ))
            .child(opt_check(
                "code-only-leaf",
                "Only allow selection of codes with no subordinate values",
                draft.only_leaf_values,
                Self::on_toggle(cx, |form| {
                    if let Form::Codes(f) = form
                        && let Some(d) = f.drafts.iter_mut().find(|d| d.number == f.number)
                    {
                        d.only_leaf_values = !d.only_leaf_values;
                    }
                }),
                cx,
            ));
        Shape::new("Outline Code Definition", 620.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("code-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_outline_codes(cx))),
        )
    }

    pub(super) fn apply_outline_codes(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Codes(f))) = &mut self.open else { return };
        Self::store_code_text(f, cx);
        let defined: Vec<OutlineCodeDefinition> = f.drafts.iter().filter(|d| is_defined(d)).cloned().collect();
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            s.set_outline_codes(defined);
        });
    }

    // ------------------------------------------------------------- WBS mask

    pub(super) fn wbs_code_definition(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let Form::Wbs(f) = form else { return self.message_box("WBS Code Definition", "", cx) };
        let c = *cx.colours();
        let prefix = f.prefix.read(cx).text().to_string();
        let levels = f.levels.clone();
        let body = div()
            .child(form_row("Code preview", c).child(shown(preview(&prefix, &levels), c)))
            .child(form_row("Project Code Prefix", c).child(grow(f.prefix.clone())))
            .child(heading("Code mask (excluding prefix)", c))
            .child(self.mask_editor(MaskOf::Wbs, &levels, cx))
            .child(hint(
                "Levels deeper than the mask follow its last level. With no levels at all, WBS codes are the \
                 outline numbers, as they have always been.",
                c,
            ));
        Shape::new("WBS Code Definition", 560.0, body).foot(self.cancel_button(cx)).foot(
            Button::new("wbs-ok", "OK")
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_wbs_mask(cx))),
        )
    }

    pub(super) fn apply_wbs_mask(&mut self, cx: &mut Context<Self>) {
        let Some((_, Form::Wbs(f))) = &self.open else { return };
        let mask = WbsMask { prefix: f.prefix.read(cx).text().trim().to_string(), levels: f.levels.clone() };
        self.shared.state.edit(cx, |s| {
            s.dialog = None;
            s.set_wbs_mask(mask);
        });
    }
}

impl AppState {
    /// Replace the plan's outline code definitions, as one undoable step.
    pub fn set_outline_codes(&mut self, definitions: Vec<OutlineCodeDefinition>) {
        if self.project.outline_codes == definitions {
            return;
        }
        self.checkpoint_unscripted();
        self.project.outline_codes = definitions;
        self.note("Outline codes saved.");
    }

    /// Replace the plan's WBS mask, as one undoable step. The codes shown
    /// follow from it the next time they are drawn.
    pub fn set_wbs_mask(&mut self, mask: WbsMask) {
        if self.project.wbs_mask == mask {
            return;
        }
        self.checkpoint_unscripted();
        self.project.wbs_mask = mask;
        self.note("WBS code mask saved.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lookup_table_reads_back_what_it_shows() {
        let values = vec![
            OutlineCodeValue { code: "EU".into(), description: "Europe".into() },
            OutlineCodeValue { code: "EU.FR".into(), description: String::new() },
        ];
        assert_eq!(parse_values(&values_text(&values)), values);
    }

    #[test]
    fn the_preview_follows_the_mask() {
        let levels = vec![
            CodeMaskLevel { characters: CodeCharacters::UppercaseLetters, length: 2, separator: "-".into() },
            CodeMaskLevel { characters: CodeCharacters::Numbers, length: 0, separator: ".".into() },
        ];
        assert_eq!(preview("P7.", &levels), "P7.AA-1");
    }

    #[test]
    fn a_new_mask_is_undoable_and_an_unchanged_one_is_not_a_step() {
        let mut state = AppState::new();
        state.set_wbs_mask(WbsMask::default());
        assert!(!state.can_undo());
        state.set_wbs_mask(WbsMask { prefix: "P7-".into(), levels: Vec::new() });
        assert_eq!(state.project.wbs_mask.prefix, "P7-");
        state.undo();
        assert!(state.project.wbs_mask.is_default());
    }

    #[test]
    fn outline_code_definitions_are_saved_and_undone() {
        let mut state = AppState::new();
        let code = OutlineCodeDefinition { number: 2, alias: "Region".into(), ..Default::default() };
        assert!(is_defined(&code));
        state.set_outline_codes(vec![code]);
        assert_eq!(state.project.outline_codes.len(), 1);
        state.undo();
        assert!(state.project.outline_codes.is_empty());
    }
}
