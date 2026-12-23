//! What a gate says about each number: a line each in the terminal, a table
//! for GitHub's job summary, and an exit code.

use std::{io::Write, path::Path};

use spul_protocol::performance::{Budget, Unit};

use crate::verdict::Answer;

/// Every number is within its budget, or only reported.
pub const PASSED: u8 = 0;
/// A number broke a budget that blocks.
pub const BROKEN: u8 = 1;
/// A number whose budget blocks could not be measured.
pub const TOOL_ERROR: u8 = 3;

/// `value` for a person, in `unit`.
pub fn show(value: f64, unit: Unit) -> String {
    match unit {
        Unit::Ms if value >= 60_000.0 => format!("{:.1} min", value / 60_000.0),
        Unit::Ms => format!("{value:.0} ms"),
        Unit::Bytes => format!("{value:.0} bytes"),
        Unit::Count => format!("{value}"),
    }
}

/// A budget's id, and where it was measured if an app ran.
pub fn label(id: &str, place: Option<&str>) -> String {
    match place {
        Some(place) => format!("{id} on {place}"),
        None => id.to_owned(),
    }
}

/// One number, judged.
#[derive(Debug, Clone)]
pub struct Row {
    pub label: String,
    pub answer: Answer,
    /// Whether a miss fails CI.
    pub blocks: bool,
    pub number: String,
    /// What it was judged by.
    pub against: String,
    pub note: String,
    unit: Unit,
}

impl Row {
    pub fn new(id: &str, place: Option<&str>, budget: &Budget, answer: Answer) -> Self {
        Self {
            label: label(id, place),
            answer,
            blocks: budget.blocks(),
            number: "none".to_owned(),
            against: String::new(),
            note: String::new(),
            unit: budget.unit,
        }
    }

    /// A number that could not be measured, and why.
    pub fn tool_error(id: &str, place: Option<&str>, budget: &Budget, why: &str) -> Self {
        let mut row = Self::new(id, place, budget, Answer::ToolError);
        row.note = why.to_owned();
        row
    }

    pub fn show(&self, value: f64) -> String {
        show(value, self.unit)
    }

    fn said(&self) -> &'static str {
        match (self.answer, self.blocks) {
            (Answer::Pass, _) => "pass",
            (Answer::Fail, true) => "FAIL",
            (Answer::Fail, false) => "over, only reported",
            (Answer::Unclear, _) => "unclear",
            (Answer::NotJudged, _) => "not judged",
            (Answer::ToolError, true) => "TOOL ERROR",
            (Answer::ToolError, false) => "tool error, only reported",
        }
    }
}

/// Prints `rows`, adds them to `file` as a table under `title`, and gives the
/// exit code they come to.
pub fn give(title: &str, rows: &[Row], file: Option<&Path>) -> Result<u8, String> {
    println!("{title}");
    for row in rows {
        println!(
            "{:<40} {:<26} {:<10} {} {}",
            row.label,
            row.said(),
            row.number,
            row.against,
            row.note
        );
    }
    if let Some(file) = file {
        append(file, &table(title, rows))?;
    }
    Ok(code(rows))
}

fn code(rows: &[Row]) -> u8 {
    let any = |answer| rows.iter().any(|r| r.blocks && r.answer == answer);
    if any(Answer::Fail) {
        BROKEN
    } else if any(Answer::ToolError) {
        TOOL_ERROR
    } else {
        PASSED
    }
}

fn table(title: &str, rows: &[Row]) -> String {
    let mut text =
        format!("### {title}\n\n| Budget | Answer | Number | Against | Note |\n| --- | --- | --- | --- | --- |\n");
    for row in rows {
        let cells = [&row.label, row.said(), &row.number, &row.against, &row.note]
            .map(|cell| cell.replace('|', "\\|").replace('\n', " "));
        text.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    text.push('\n');
    text
}

/// Adds `text` to the end of `file`, which it makes if need be.
pub fn append(file: &Path, text: &str) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use spul_protocol::performance::Gate;

    use super::*;

    fn row(answer: Answer, blocks: bool) -> Row {
        let budget = Budget {
            measures: String::new(),
            sample: None,
            on: None,
            unit: Unit::Ms,
            gate: Gate::Compared,
            limit: None,
            margin: None,
            blocks: Some(blocks),
        };
        Row::new("a", None, &budget, answer)
    }

    #[test]
    fn only_a_budget_that_blocks_fails_and_unclear_never_does() {
        let of = |rows: &[(Answer, bool)]| {
            let rows: Vec<Row> = rows.iter().map(|(a, b)| row(*a, *b)).collect();
            code(&rows)
        };
        assert_eq!(of(&[(Answer::Pass, true), (Answer::Unclear, true)]), PASSED);
        assert_eq!(
            of(&[(Answer::Fail, false), (Answer::ToolError, false)]),
            PASSED
        );
        assert_eq!(of(&[(Answer::ToolError, true)]), TOOL_ERROR);
        assert_eq!(
            of(&[(Answer::ToolError, true), (Answer::Fail, true)]),
            BROKEN
        );
    }

    #[test]
    fn a_note_cannot_break_the_table() {
        let mut row = row(Answer::ToolError, true);
        row.note = "a | b\nc".into();
        let text = table("Speed", &[row]);
        assert!(text.ends_with("| a \\| b c |\n\n"), "{text}");
    }
}
