use crate::Args;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;
use wb_core::glb::read_metadata_with_bin;
pub(crate) mod mask;
mod usage;
pub(crate) mod uvmask;

struct Image {
    name: String,
    mime: Option<String>,
    storage: &'static str,
    uri: Option<String>,
    bytes: Option<u64>,
    start: Option<u64>,
}

fn describe(doc: &Value, bin: Option<u64>, image: &Value, index: usize) -> Result<Image, String> {
    let mut row = Image {
        name: image["name"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("image{index}")),
        mime: image["mimeType"].as_str().map(str::to_owned),
        storage: "embedded",
        uri: None,
        bytes: None,
        start: None,
    };
    if let Some(uri) = image.get("uri") {
        let uri = uri.as_str().ok_or("invalid image URI")?;
        if image.get("bufferView").is_some() {
            return Err("image declares both uri and bufferView".into());
        }
        if uri.starts_with("data:") {
            row.storage = "data-uri";
        } else {
            row.storage = "external-uri";
            row.uri = Some(uri.to_owned());
        }
        return Ok(row);
    }
    let id = |item: &Value| item.as_u64().and_then(|n| usize::try_from(n).ok());
    let view_id = id(&image["bufferView"]).ok_or("expected an image URI or bufferView index")?;
    let view = doc["bufferViews"]
        .get(view_id)
        .ok_or("missing bufferView")?;
    let buffer_id = id(&view["buffer"]).ok_or("missing buffer index")?;
    let buffer = doc["buffers"].get(buffer_id).ok_or("missing buffer")?;
    let length = view["byteLength"]
        .as_u64()
        .ok_or("invalid bufferView byteLength")?;
    let offset = match view.get("byteOffset") {
        Some(value) => value.as_u64().ok_or("invalid bufferView byteOffset")?,
        None => 0,
    };
    let size = buffer["byteLength"]
        .as_u64()
        .ok_or("invalid buffer byteLength")?;
    if length == 0 || offset.checked_add(length).is_none_or(|end| end > size) {
        return Err(format!(
            "bufferView {view_id} lies outside buffer {buffer_id} or is empty"
        ));
    }
    row.bytes = Some(length);
    if let Some(uri) = buffer.get("uri") {
        let uri = uri.as_str().ok_or("invalid buffer URI")?;
        if uri.starts_with("data:") {
            row.storage = "data-uri-buffer";
        } else {
            row.storage = "external-buffer";
            row.uri = Some(uri.to_owned());
        }
    } else if buffer_id == 0 {
        row.start = Some(bin.ok_or("missing BIN chunk")? + offset);
    } else {
        return Err(format!("buffer {buffer_id} requires a URI"));
    }
    Ok(row)
}

pub fn run(args: &Args) -> Result<u8, String> {
    match args.0.split_first() {
        Some((command, rest)) if command == "check" => mask::run(rest),
        Some((command, rest)) if command == "paint" => crate::texturepaint::run(rest),
        Some((command, rest)) if command == "uv-mask" => uvmask::run(rest),
        _ => run_model(args).map(|()| 0),
    }
}

fn run_model(args: &Args) -> Result<(), String> {
    let (mut input, mut selected, mut output) = (None, None, None);
    let mut as_json = false;
    let mut with_usage = false;
    let mut words = args.0.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--json" => as_json = true,
            "--usage" if !with_usage => with_usage = true,
            "--extract" if selected.is_none() => {
                selected = Some(
                    words
                        .next()
                        .and_then(|s| s.parse::<usize>().ok())
                        .ok_or("--extract requires a nonnegative image index")?,
                );
            }
            "--out" if output.is_none() => {
                output = Some(
                    words
                        .next()
                        .filter(|s| !s.starts_with("--"))
                        .ok_or("--out requires a new file path")?,
                );
            }
            _ if word.starts_with("--") => {
                return Err(format!("unknown or repeated option {word}"))
            }
            _ if input.is_none() => input = Some(word),
            _ => return Err("textures takes one GLB path".into()),
        }
    }
    let input = input.ok_or("textures requires MODEL.glb")?;
    if selected.is_some() != output.is_some() {
        return Err("use --extract INDEX together with --out NEW_FILE".into());
    }
    if with_usage && selected.is_some() {
        return Err("--usage lists references; run --extract separately to save an image".into());
    }
    let mut file = File::open(input).map_err(|e| format!("{input}: {e}"))?;
    let (doc, _, bin) = read_metadata_with_bin(&mut file).map_err(|e| format!("{input}: {e}"))?;
    if doc["asset"]["version"].as_str() != Some("2.0") {
        return Err("expected glTF asset.version 2.0".into());
    }
    let images = match doc.get("images") {
        Some(value) => value
            .as_array()
            .ok_or("images must be an array")?
            .as_slice(),
        None => &[],
    };
    if let (Some(index), Some(out)) = (selected, output) {
        let image = images
            .get(index)
            .ok_or_else(|| format!("no image {index} in {input} ({} images)", images.len()))?;
        let row = describe(&doc, bin, image, index).map_err(|e| format!("image {index}: {e}"))?;
        let start = row.start.ok_or_else(|| {
            format!(
                "image {index} uses {}; extraction requires a BIN bufferView",
                row.storage
            )
        })?;
        let bytes = row.bytes.ok_or("missing image length")?;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| format!("{input}: {e}"))?;
        crate::output::write_new(Path::new(out), &mut file, bytes)?;
        if as_json {
            println!(
                "{}",
                json!({"input":input, "index":index, "name":row.name, "mime_type":row.mime,"bytes":bytes,"output":out})
            );
        } else {
            println!("{} ({bytes} bytes) saved to {out}", row.name);
        }
    } else {
        let usage = with_usage
            .then(|| usage::collect(&doc, images.len()))
            .transpose()
            .map_err(|e| format!("{input}: {e}"))?;
        let mut rows = Vec::new();
        for (index, image) in images.iter().enumerate() {
            let row =
                describe(&doc, bin, image, index).map_err(|e| format!("image {index}: {e}"))?;
            let mut item = json!({"index":index,"name":row.name,"mime_type":row.mime,"storage":row.storage,"uri":row.uri,"bytes":row.bytes});
            if let Some(u) = &usage {
                item["texture_sources"] = json!(u.image_sources[index]);
            }
            rows.push(item);
        }
        if as_json {
            let mut result = json!({"input":input,"images":rows});
            if let Some(u) = usage {
                result["textures"] = json!(u.textures);
                result["materials"] = json!(u.materials);
            }
            println!("{result}");
        } else {
            println!("{} images in {input}", rows.len());
            for (index, row) in rows.into_iter().enumerate() {
                println!(
                    "[{}] {}  {}  {}  {} bytes",
                    row["index"],
                    row["name"],
                    row["mime_type"].as_str().unwrap_or("unknown format"),
                    row["storage"].as_str().unwrap_or(""),
                    row["bytes"]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "?".into())
                );
                if let Some(u) = &usage {
                    u.print_image(index);
                }
            }
        }
    }
    Ok(())
}
