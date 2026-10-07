//! One markdown table per scenario, printed and written to
//! `target/scale-lab/<name>.md`.

use std::{fmt::Write as _, path::PathBuf};

use crate::{LabContext, LabError, LabResult, disk, measure::EventCost};

/// Tables listed per run, the largest row changes first.
const TABLES_SHOWN: usize = 8;

/// What a probe cannot see, stated under every table.
const GAPS: &str = "Not measured: rows read and rows rewritten in place (redb counts \
                    are net), seals and opens (no public counter), bytes sent (step 2).";

enum Run {
    Cost(EventCost),
    Blocked(String),
}

/// One scenario's runs.
pub struct Report {
    name: String,
    summary: String,
    runs: Vec<Run>,
    notes: Vec<String>,
}

impl Report {
    #[must_use]
    pub fn new(name: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            summary: summary.into(),
            runs: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub fn push(&mut self, cost: EventCost) {
        self.runs.push(Run::Cost(cost));
    }

    /// Records a run, or the error that stopped it: a size today's code
    /// cannot build or apply is a result too.
    pub fn record(&mut self, result: LabResult<EventCost>) {
        match result {
            Ok(cost) => self.push(cost),
            Err(error) => self.runs.push(Run::Blocked(error.to_string())),
        }
    }

    pub fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    #[must_use]
    pub fn markdown(&self) -> String {
        let mut text = format!("# {}\n\n{}\n\n", self.name, self.summary);
        text.push_str(
            "| run | events | rows/event | stored B/event | file B/event | cold ms | warm ms \
             | best ms | parts (median ms) |\n|---|---|---|---|---|---|---|---|---|\n",
        );
        for run in &self.runs {
            match run {
                Run::Cost(cost) => {
                    let parts: Vec<String> = cost
                        .parts
                        .iter()
                        .map(|(name, value)| format!("{name} {value:.2}"))
                        .collect();
                    let _ = writeln!(
                        text,
                        "| {} | {} | {:.1} | {:.0} | {:.0} | {:.2} | {:.2} | {:.2} | {} |",
                        cost.label,
                        cost.events,
                        cost.rows_per_event,
                        cost.stored_bytes_per_event,
                        cost.file_bytes_per_event,
                        cost.cold_ms,
                        cost.warm_ms,
                        cost.best_ms,
                        parts.join(", ")
                    );
                }
                Run::Blocked(error) => {
                    let error = error.replace('|', "/").replace('\n', " ");
                    let _ = writeln!(text, "| blocked | {error} | | | | | | | |");
                }
            }
        }
        for run in &self.runs {
            let Run::Cost(cost) = run else {
                continue;
            };
            let mut tables = cost.tables.clone();
            tables.sort_by_key(|change| std::cmp::Reverse(change.rows.unsigned_abs()));
            let shown: Vec<String> = tables
                .iter()
                .take(TABLES_SHOWN)
                .map(|change| {
                    format!(
                        "`{}` {:+} rows {:+} B",
                        change.table, change.rows, change.stored_bytes
                    )
                })
                .collect();
            if !shown.is_empty() {
                let _ = writeln!(
                    text,
                    "\nTables, {} ({} events): {}",
                    cost.label,
                    cost.events,
                    shown.join("; ")
                );
            }
        }
        for note in &self.notes {
            let _ = writeln!(text, "\n{note}");
        }
        let _ = writeln!(
            text,
            "\nPeak lab disk in this process: {:.1} MiB. {GAPS}",
            disk::peak_bytes() as f64 / (1024.0 * 1024.0)
        );
        text
    }

    /// Prints the report and writes it to `target/scale-lab/<name>.md`.
    pub fn write(&self) -> LabResult<PathBuf> {
        write_markdown(&self.name, &self.markdown())
    }
}

/// Prints `text` and writes it to `target/scale-lab/<name>.md`.
pub fn write_markdown(name: &str, text: &str) -> LabResult<PathBuf> {
    println!("{text}");
    if name.contains(['/', '\\']) {
        return Err(LabError::new("a report name is a file name"));
    }
    let dir = disk::lab_dir();
    std::fs::create_dir_all(&dir).lab("create target/scale-lab")?;
    let path = dir.join(format!("{name}.md"));
    std::fs::write(&path, text).lab("write a report")?;
    Ok(path)
}
