use crate::{
    comparecheck::{Check, Pair, Section},
    glb_tree::{self, ScanError},
    Args,
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use wb_core::Model;

pub const USAGE: &str = "  gaw compare-tree A_DIR B_DIR [--flat] [--tol N] [--fail-on SECTIONS] [--json]
      Pairs GLBs by relative path. Reports all compare sections and continues after an unreadable file.
      Exit 1 for incomplete results. With --fail-on, exit 2 for selected changes or one-sided files.";

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Same,
    Changed,
    OnlyA,
    OnlyB,
    Unverified,
}

impl Status {
    fn name(&self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Changed => "changed",
            Self::OnlyA => "only_a",
            Self::OnlyB => "only_b",
            Self::Unverified => "unverified",
        }
    }
}

#[derive(Serialize)]
struct Row {
    path: String,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    identical_files: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_pixels: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Row {
    fn new(path: &Path) -> Self {
        Self {
            path: path.display().to_string(),
            status: Status::Unverified,
            identical_files: None,
            changed_pixels: None,
            check: None,
            error: None,
        }
    }

    fn paired(mut self, a: &Path, b: &Path, tolerance: u8) -> Self {
        match Pair::open(a, b, None, tolerance) {
            Ok(pair) => {
                let check = Check::run(
                    &Section::ALL,
                    &pair.diff,
                    [&pair.a, &pair.b],
                    [&pair.at, &pair.bt],
                )
                .expect("all compare sections are selected");
                self.status = match check.exit_code {
                    0 => Status::Same,
                    2 => Status::Changed,
                    _ => Status::Unverified,
                };
                self.identical_files = Some(pair.diff.identical_files);
                self.changed_pixels = Some(pair.diff.changed_pixels());
                self.check = Some(check);
            }
            Err(error) => self.error = Some(error),
        }
        self
    }

    fn one_sided(
        mut self,
        path: &Path,
        existing: usize,
        relative: &Path,
        other_errors: &[ScanError],
    ) -> Self {
        if other_errors
            .iter()
            .any(|issue| relative.starts_with(&issue.relative))
        {
            self.error = Some(format!(
                "could not confirm the path on side {}",
                ["B", "A"][existing]
            ));
            return self;
        }
        match Model::open(path) {
            Ok(_) => {
                self.status = if existing == 0 {
                    Status::OnlyA
                } else {
                    Status::OnlyB
                }
            }
            Err(error) => self.error = Some(format!("{}: {error}", ["A", "B"][existing])),
        }
        self
    }

    fn selected_change(&self, sections: &[Section]) -> bool {
        matches!(self.status, Status::OnlyA | Status::OnlyB)
            || self
                .check
                .as_ref()
                .is_some_and(|check| check.changed_in(sections))
    }

    fn print(&self) {
        let changes = self
            .check
            .as_ref()
            .map(|check| check.changed_sections().collect::<Vec<_>>().join(", "))
            .filter(|changes| !changes.is_empty());
        let detail = self.error.as_deref().or(changes.as_deref());
        println!("{:<11} {}", self.status.name(), self.path);
        if let Some(detail) = detail {
            println!("  {detail}");
        }
        if matches!(self.status, Status::Unverified) {
            if let Some(check) = &self.check {
                check.print();
            }
        }
    }
}

fn entries(root: &Path, paths: Vec<PathBuf>) -> BTreeMap<PathBuf, PathBuf> {
    paths
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(root)
                .expect("scanner yielded a path below root");
            (relative.to_owned(), path)
        })
        .collect()
}

pub fn run(args: &Args) -> Result<u8, String> {
    let mut roots = Vec::new();
    let mut flat = false;
    let mut as_json = false;
    let mut selected = None;
    let mut words = args.0.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(0);
            }
            "--flat" => flat = true,
            "--json" => as_json = true,
            "--tol" | "--fail-on" => {
                let value = words
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| format!("{word} requires a value"))?;
                if word == "--fail-on" {
                    if selected.is_some() {
                        return Err("use one --fail-on with comma-separated sections".into());
                    }
                    selected = Some(Section::parse(value)?);
                }
            }
            _ if word.starts_with("--") => {
                return Err(format!("unknown compare-tree option {word}"))
            }
            _ => roots.push(Path::new(word)),
        }
    }
    let &[a, b] = roots.as_slice() else {
        return Err(USAGE.into());
    };
    let tolerance = args.tol()?;
    let (paths_a, errors_a) = glb_tree::scan(a, flat);
    let (paths_b, errors_b) = glb_tree::scan(b, flat);
    let paths = [entries(a, paths_a), entries(b, paths_b)];
    let relative_names: BTreeSet<_> = paths[0].keys().chain(paths[1].keys()).collect();
    let files: Vec<_> = relative_names
        .into_iter()
        .map(|relative| {
            let row = Row::new(relative);
            match (paths[0].get(relative), paths[1].get(relative)) {
                (Some(a), Some(b)) => row.paired(a, b, tolerance),
                (Some(a), None) => row.one_sided(a, 0, relative, &errors_b),
                (None, Some(b)) => row.one_sided(b, 1, relative, &errors_a),
                (None, None) => unreachable!(),
            }
        })
        .collect();
    let mut counts = json!({"same":0,"changed":0,"only_a":0,"only_b":0,"unverified":0});
    for file in &files {
        let count = &mut counts[file.status.name()];
        *count = json!(count.as_u64().unwrap_or(0) + 1);
    }
    let exit_code = if !errors_a.is_empty()
        || !errors_b.is_empty()
        || files
            .iter()
            .any(|row| matches!(row.status, Status::Unverified))
    {
        1
    } else if selected
        .as_deref()
        .is_some_and(|sections| files.iter().any(|row| row.selected_change(sections)))
    {
        2
    } else {
        0
    };
    let scan_errors: Vec<_> = [("A", &errors_a), ("B", &errors_b)]
        .into_iter()
        .flat_map(|(side, errors)| {
            errors
                .iter()
                .map(move |error| json!({"side":side,"path":error.path,"error":error.error}))
        })
        .collect();
    if as_json {
        println!(
            "{:#}",
            json!({
                "a": a.display().to_string(), "b": b.display().to_string(), "flat": flat,
                "tolerance": tolerance, "fail_on": selected, "exit_code": exit_code,
                "summary": counts, "files": files, "scan_errors": scan_errors,
            })
        );
    } else {
        println!("A  {}\nB  {}", a.display(), b.display());
        for file in &files {
            file.print();
        }
        for (side, errors) in [("A", errors_a), ("B", errors_b)] {
            for error in errors {
                println!("ERROR {side} {}  {}", error.path, error.error);
            }
        }
        println!(
            "{} files: {} same, {} changed, {} only in A, {} only in B, {} unverified",
            files.len(),
            counts["same"],
            counts["changed"],
            counts["only_a"],
            counts["only_b"],
            counts["unverified"]
        );
    }
    Ok(exit_code)
}
