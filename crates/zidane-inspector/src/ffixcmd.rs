use crate::Args;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEFAULT_LIBRARY: &str = "reference-library";
const KINDS: [&str; 7] = [
    "model",
    "character",
    "weapon",
    "npc",
    "enemy",
    "battle",
    "world",
];

pub const USAGE: &str =
    "  gaw ffix model KEY [--kind KIND] [--library DIR] [--json | --open [--screenshot NEW.png]]
      Finds a stock FFIX reference by game ID or GEO key. --kind defaults to model;
      use character, weapon, npc, enemy, battle or world for category-specific keys.
      Prints the GLB, reference sheet and metadata paths. --json returns the full library record.
      --open loads the GLB in Inspect. --screenshot saves the window and closes it.
      Uses Python 3 on PATH and DIR/index/query.py. Set GAW_FFIX_LIBRARY or pass --library DIR
      to use a different reference-library folder.
  gaw ffix search [TERMS ...] [--actor NAME] [--tag TAG] [--backdrop PREFIX] [--limit 1..100] [--library DIR] [--json]
      Search the library by name, tag, actor or backdrop. Each hit includes its kind and key.
  gaw ffix field ID [--library DIR] [--json]
      Lists cameras, stock model IDs, battle stages and reference paths for one field event.";

pub fn run(args: &Args) -> Result<(), String> {
    if matches!(args.0.as_slice(), [help] if help == "--help" || help == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let Some((action, options)) = args.0.split_first() else {
        return Err(USAGE.into());
    };
    let action = action.as_str();
    if !matches!(action, "model" | "search" | "field") {
        return Err(USAGE.into());
    }
    let mut query = vec![action];
    let mut terms = Vec::new();
    let mut kind = "model";
    let mut library = None;
    let mut screenshot = None;
    let mut json = false;
    let mut open = false;
    let mut options = options.iter().map(String::as_str);
    while let Some(option) = options.next() {
        let mut value = || {
            options
                .next()
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .ok_or_else(|| format!("{option} needs a value"))
        };
        match option {
            "--kind" if action == "model" => kind = value()?,
            "--actor" | "--backdrop" | "--tag" | "--limit" if action == "search" => {
                query.extend([option, value()?]);
            }
            "--library" => library = Some(PathBuf::from(value()?)),
            "--screenshot" => screenshot = Some(value()?),
            "--json" => json = true,
            "--open" if action == "model" => open = true,
            term if !term.starts_with('-') && !term.trim().is_empty() => terms.push(term),
            _ => return Err(format!("unknown FFIX option {option}\n{USAGE}")),
        }
    }
    if !KINDS.contains(&kind) {
        return Err(format!(
            "unknown FFIX model kind {kind}; use {}",
            KINDS.join(", ")
        ));
    }
    if json && open {
        return Err("choose either --json or --open".into());
    }
    if let Some(path) = screenshot {
        if !open {
            return Err("--screenshot requires --open".into());
        }
        if Path::new(path).exists() {
            return Err(format!(
                "choose a new screenshot path; {path} already exists"
            ));
        }
    }

    let library = library
        .or_else(|| std::env::var_os("GAW_FFIX_LIBRARY").map(PathBuf::from))
        .unwrap_or_else(|| crate::project::get().root.join(DEFAULT_LIBRARY));
    if action == "model" {
        query.push(kind);
    }
    if action != "search" && terms.len() != 1 {
        return Err(format!("ffix {action} needs one key\n{USAGE}"));
    }
    query.push("--");
    query.extend(&terms);
    let record = lookup(&library, &query)?;
    if (action == "search" && !record.is_array()) || (action != "search" && !record.is_object()) {
        return Err(format!(
            "unexpected FFIX {action} response from the reference library"
        ));
    }
    if json {
        println!("{record:#}");
        return Ok(());
    }

    if let Some(hits) = record.as_array() {
        if hits.is_empty() {
            println!("No matching references.");
        }
        for hit in hits {
            println!(
                "{} {}  {}  [{}]",
                hit["kind"].as_str().unwrap_or("?"),
                hit["key"].as_str().unwrap_or("?"),
                hit["label"].as_str().unwrap_or("?"),
                hit["provenance"].as_str().unwrap_or("unknown provenance")
            );
            if let Some(path) = hit["path"].as_str() {
                println!("  {path}");
            }
        }
        return Ok(());
    }
    if action == "field" {
        print_field(&record);
        return Ok(());
    }
    let key = terms[0];
    let name = record["title"]
        .as_str()
        .or_else(|| record["name"].as_str())
        .unwrap_or(key);
    let id = record.get("model_id").and_then(Value::as_u64);
    println!(
        "{name} ({kind} {})",
        id.map_or_else(|| key.to_owned(), |id| id.to_string())
    );
    for (label, field) in [
        ("GEO key", "geo"),
        ("Provenance", "provenance"),
        ("GLB", "glb"),
        ("Reference sheet", "sheet"),
        ("Metadata", "document"),
    ] {
        if let Some(value) = record[field].as_str() {
            println!("{label}: {value}");
        } else if field == "glb" {
            println!("GLB: unavailable in the reference library");
        }
    }
    if !open {
        return Ok(());
    }

    let glb = record["glb"]
        .as_str()
        .ok_or_else(|| format!("no GLB export is listed for {name}"))?;
    let path = Path::new(glb);
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
        || !path.is_file()
    {
        return Err(format!(
            "GLB export unavailable at {glb}; check the reference library"
        ));
    }
    let mut view_args = vec!["--page".to_owned(), "inspect".to_owned(), glb.to_owned()];
    if let Some(path) = screenshot {
        view_args.extend(["--screenshot".to_owned(), path.to_owned()]);
    }
    crate::app::run(&Args(view_args))
}

fn print_field(record: &Value) {
    println!(
        "Field {}  {}",
        record["field_id"],
        record["label"].as_str().unwrap_or("?")
    );
    for (label, key) in [
        ("Backdrop", "background"),
        ("Overlay sheet", "overlay_sheet"),
        ("Metadata", "document"),
    ] {
        if let Some(value) = record[key].as_str() {
            println!("{label}: {value}");
        }
    }
    if let Some(views) = record["views"].as_array() {
        for view in views {
            for (label, key) in [("preview", "preview"), ("walkmesh", "walkmesh")] {
                if let Some(path) = view[key].as_str() {
                    println!("Camera {} {label}: {path}", view["camera"]);
                }
            }
        }
    }
    if let Some(ids) = record["model_ids"].as_array() {
        let refs = record["model_refs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for id in ids {
            let geo = refs
                .iter()
                .find(|r| r["model_id"] == *id)
                .and_then(|r| r["geo"].as_str());
            println!("Model {id}  {}", geo.unwrap_or(""));
        }
    }
    if let Some(stages) = record["battle_stages"].as_array() {
        for stage in stages.iter().filter_map(Value::as_str) {
            println!("Battle stage {stage}");
        }
    }
}

fn lookup(library: &Path, arguments: &[&str]) -> Result<Value, String> {
    let query = library.join("index/query.py");
    if !query.is_file() {
        return Err(format!(
            "FFIX reference query missing at {}; pass --library DIR or set GAW_FFIX_LIBRARY",
            query.display()
        ));
    }
    let output = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-E", "-s", "-B"])
        .env("FFIX_REFERENCE_READ_ONLY", "1")
        .arg(query)
        .arg("--json")
        .args(arguments)
        .output()
        .map_err(|e| format!("could not start Python 3 for FFIX lookup: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "FFIX {} lookup failed ({}): {}",
            arguments[0],
            output.status,
            error.trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid FFIX {} response: {e}", arguments[0]))
}
