//! Macro text, in both directions.
//!
//! What is stored is the script, not a serialised `Vec<Cmd>`. A planner who
//! opens a macro has to be able to read it, change a number, and have the
//! changed thing be what runs. The moment the file holds one representation and
//! the editor shows another, the two drift and the editor becomes a lie.
//!
//! The format is deliberately dull: `//` comments, one call per line, arguments
//! in brackets, a semicolon at the end. There are no expressions, no variables
//! and no control flow, because every one of those is a thing a reader would
//! have to work out rather than read.

use aop_core::command::script as text;

use super::{Cmd, MacroError};

#[cfg(test)]
use super::FORMAT_VERSION;

pub use aop_core::command::script::read_header;
#[cfg(test)]
use aop_core::command::script::Header;

/// Write a whole macro out as the text that would be stored on disk.
pub fn to_script(name: &str, description: &str, body: &[Cmd]) -> String {
    text::to_script(name, description, body)
}

/// Read a script into the commands it asks for.
pub fn parse(script: &str) -> Result<Vec<Cmd>, MacroError> {
    text::parse(script).map_err(syntax)
}

/// The same, keeping the line each command came from.
#[cfg(test)]
pub fn parse_lines(script: &str) -> Result<Vec<(usize, Cmd)>, MacroError> {
    text::parse_lines(script).map_err(syntax)
}

fn syntax(error: text::ScriptError) -> MacroError {
    MacroError::syntax(error.line, error.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::cmd::Row;

    const RECORDED: &str = "\
// Alterion Open Project macro
// name:        Indent_And_Half_Done
// description: Indents tasks 3 to 7 and marks them half complete.
// format:      1

select_rows(3, 7);
indent();
set_percent_complete(50);
";

    fn indent_and_half_done() -> Vec<Cmd> {
        vec![
            Cmd::SelectRows {
                from: Row(3),
                to: Row(7),
            },
            Cmd::Indent {},
            Cmd::SetPercentComplete { percent: 50 },
        ]
    }

    #[test]
    fn a_recording_is_written_exactly_the_way_the_format_is_documented() {
        let written = to_script(
            "Indent_And_Half_Done",
            "Indents tasks 3 to 7 and marks them half complete.",
            &indent_and_half_done(),
        );
        assert_eq!(written, RECORDED);
    }

    #[test]
    fn the_written_script_is_the_script_that_runs() {
        let written = to_script("Whatever", "", &indent_and_half_done());
        assert_eq!(parse(&written).expect("it wrote it"), indent_and_half_done());
    }

    #[test]
    fn the_header_can_be_read_without_running_anything() {
        let header = read_header(RECORDED);
        assert_eq!(header.name.as_deref(), Some("Indent_And_Half_Done"));
        assert_eq!(
            header.description.as_deref(),
            Some("Indents tasks 3 to 7 and marks them half complete.")
        );
        assert_eq!(header.format, Some(FORMAT_VERSION));
    }

    #[test]
    fn a_header_written_further_down_is_only_a_comment() {
        let text = "indent();\n// name: Sneaky\n";
        assert_eq!(read_header(text), Header::default());
    }

    #[test]
    fn blank_lines_and_comments_are_not_commands() {
        let text = "// a note\n\n   \nindent();  // and another\n";
        assert_eq!(parse(text).expect("valid"), vec![Cmd::Indent {}]);
    }

    #[test]
    fn a_comment_marker_inside_quoted_text_is_part_of_the_text() {
        let text = r#"note("half // done");"#;
        assert_eq!(
            parse(text).expect("valid"),
            vec![Cmd::Note {
                message: "half // done".to_string()
            }]
        );
    }

    #[test]
    fn a_comma_inside_quoted_text_does_not_split_the_arguments() {
        let text = r#"append_task("Design, build, ship");"#;
        assert_eq!(
            parse(text).expect("valid"),
            vec![Cmd::AppendTask {
                name: "Design, build, ship".to_string()
            }]
        );
    }

    #[test]
    fn the_line_number_points_at_the_line_that_is_wrong() {
        let text = "indent();\noutdent();\nsummon_the_moon();\nindent();\n";
        let error = parse(text).expect_err("no such command");
        match error {
            MacroError::Syntax { line, ref message } => {
                assert_eq!(line, 3, "{error}");
                assert!(message.contains("summon_the_moon"), "{error}");
            }
            other => panic!("expected a syntax error, got {other}"),
        }
    }

    #[test]
    fn a_missing_semicolon_is_reported_on_its_own_line() {
        let error = parse("indent();\noutdent()\n").expect_err("no semicolon");
        assert!(matches!(error, MacroError::Syntax { line: 2, .. }), "{error}");
        assert!(error.to_string().contains("semicolon"), "{error}");
    }

    #[test]
    fn an_unclosed_bracket_is_reported() {
        let error = parse("select_rows(3, 7;\n").expect_err("no closing bracket");
        assert!(matches!(error, MacroError::Syntax { line: 1, .. }), "{error}");
        assert!(error.to_string().contains("brackets"), "{error}");
    }

    #[test]
    fn an_unclosed_quote_is_reported() {
        let error = parse("note(\"never ends);\n").expect_err("no closing quote");
        assert!(matches!(error, MacroError::Syntax { line: 1, .. }), "{error}");
        assert!(error.to_string().contains("quote"), "{error}");
    }

    #[test]
    fn a_line_with_no_call_on_it_says_so() {
        let error = parse("indent;\n").expect_err("not a call");
        assert!(matches!(error, MacroError::Syntax { line: 1, .. }), "{error}");
    }

    #[test]
    fn two_statements_on_one_line_are_refused_rather_than_half_read() {
        // Allowing this would mean an error could no longer name a line.
        let error = parse("indent(); outdent();\n").expect_err("two on a line");
        assert!(error.to_string().contains("after the semicolon"), "{error}");
    }

    #[test]
    fn an_argument_of_the_wrong_shape_names_the_argument() {
        let error = parse("select_row(third);\n").expect_err("not a number");
        assert!(error.to_string().contains("row"), "{error}");
    }

    #[test]
    fn an_empty_argument_between_commas_is_refused() {
        let error = parse("select_rows(3,,7);\n").expect_err("empty argument");
        assert!(error.to_string().contains("empty argument"), "{error}");
    }

    #[test]
    fn the_line_number_a_command_came_from_is_kept() {
        let text = "// header\n\nindent();\noutdent();\n";
        let lines: Vec<usize> = parse_lines(text)
            .expect("valid")
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(lines, vec![3, 4]);
    }

    #[test]
    fn a_description_over_several_lines_is_folded_into_the_header() {
        let written = to_script("Name", "first line\n   second line", &[]);
        assert!(
            written.contains("// description: first line second line\n"),
            "{written}"
        );
    }
}
