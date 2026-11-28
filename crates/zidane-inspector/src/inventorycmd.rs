use crate::{
    glb_tree::{record_error, relative_name},
    Args,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use wb_core::glb::read_metadata;

pub const USAGE: &str = "  gaw inventory DIR [--flat] [--json]
      Lists GLB meshes, triangles, textures, skins and animation clips in a folder tree.
      --flat scans only DIR. Reads container and JSON metadata, skipping binary payloads.
      Errors include paths. The command finishes the scan and exits 1 if any entries failed.";

fn array<'a>(object: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match object.get(key) {
        Some(Value::Array(items)) => Ok(items),
        None => Ok(&[]),
        _ => Err(format!("{key} must be an array")),
    }
}

fn triangle_count(primitive: &Value, accessors: &[Value]) -> Result<u64, String> {
    let mode = match primitive.get("mode") {
        Some(value) => value.as_u64().ok_or("invalid primitive mode")?,
        None => 4,
    };
    let attributes = primitive["attributes"]
        .as_object()
        .ok_or("missing primitive attributes")?;
    let index = primitive
        .get("indices")
        .or_else(|| attributes.get("POSITION"))
        .or_else(|| attributes.values().next())
        .and_then(Value::as_u64)
        .and_then(|i| usize::try_from(i).ok())
        .ok_or("missing index or vertex accessor")?;
    let count = accessors
        .get(index)
        .and_then(|a| a["count"].as_u64())
        .ok_or_else(|| format!("missing accessor {index} or its count"))?;
    match mode {
        0..=3 => Ok(0),
        4 => Ok(count / 3),
        5 | 6 => Ok(count.saturating_sub(2)),
        _ => Err(format!("unknown primitive mode {mode}")),
    }
}

fn describe(path: &Path) -> Result<Value, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let (document, bytes) = read_metadata(&mut file)?;
    if document["asset"]["version"].as_str() != Some("2.0") {
        return Err("expected glTF asset.version 2.0".into());
    }
    let meshes = array(&document, "meshes")?;
    let accessors = array(&document, "accessors")?;
    let mut triangles = 0_u64;
    let mut primitives = 0;
    for (mi, mesh) in meshes.iter().enumerate() {
        let parts = mesh["primitives"]
            .as_array()
            .ok_or_else(|| format!("mesh {mi} requires primitives"))?;
        primitives += parts.len();
        for (pi, part) in parts.iter().enumerate() {
            let count = triangle_count(part, accessors)
                .map_err(|e| format!("mesh {mi} primitive {pi}: {e}"))?;
            triangles = triangles
                .checked_add(count)
                .ok_or("triangle total exceeds u64")?;
        }
    }
    let clips: Vec<_> = array(&document, "animations")?
        .iter()
        .enumerate()
        .map(|(i, a)| {
            a["name"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("clip{i}"))
        })
        .collect();
    Ok(json!({
        "bytes": bytes, "meshes": meshes.len(), "primitives": primitives, "triangles": triangles,
        "materials": array(&document, "materials")?.len(), "textures": array(&document, "textures")?.len(),
        "images": array(&document, "images")?.len(), "skins": array(&document, "skins")?.len(), "clips": clips,
    }))
}

pub fn run(args: &Args) -> Result<(), String> {
    let mut root = None;
    let mut flat = false;
    let mut as_json = false;
    for arg in &args.0 {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--flat" => flat = true,
            "--json" => as_json = true,
            p if !p.starts_with('-') && root.is_none() => root = Some(PathBuf::from(p)),
            _ => return Err(format!("unexpected inventory argument {arg}\n{USAGE}")),
        }
    }
    let root = root.ok_or(USAGE)?;
    let (paths, mut errors) = crate::glb_tree::scan(&root, flat);
    let mut files = Vec::new();
    for path in paths {
        match describe(&path) {
            Ok(mut row) => {
                row["path"] = json!(relative_name(&path, &root));
                files.push(row);
            }
            Err(e) => record_error(&mut errors, &path, &root, e),
        }
    }
    errors.sort_by(|a, b| a.path.cmp(&b.path).then(a.error.cmp(&b.error)));
    if as_json {
        println!(
            "{:#}",
            json!({"root": root, "files": files, "errors": errors})
        );
    } else {
        for row in &files {
            println!(
                "{}  {} meshes  {} triangles  {} textures  {} skins  {} clips",
                row["path"].as_str().unwrap_or("?"),
                row["meshes"],
                row["triangles"],
                row["textures"],
                row["skins"],
                row["clips"].as_array().map_or(0, Vec::len)
            );
        }
        for err in &errors {
            println!("ERROR {}  {}", err.path, err.error);
        }
        println!("{} models, {} errors", files.len(), errors.len());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "inventory found {} errors under {}",
            errors.len(),
            root.display()
        ))
    }
}
