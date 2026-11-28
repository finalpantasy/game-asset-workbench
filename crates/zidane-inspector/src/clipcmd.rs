use crate::Args;
use serde::Serialize;
use serde_json::Value;
use std::{collections::HashMap, io::Write, path::Path};
use wb_core::glb::{read_metadata, Glb};

/// The same selector is used for inspection and rendering so a listed index is reproducible.
pub fn select(args: &Args, names: &[String]) -> Result<Option<usize>, String> {
    let mut selectors = args
        .0
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.as_str(), "--clip" | "--clip-index"));
    let Some((pos, flag)) = selectors.next() else {
        return Ok(None);
    };
    if selectors.next().is_some() {
        return Err("select one clip by name or index".into());
    }
    let value = args
        .0
        .get(pos + 1)
        .filter(|s| !s.starts_with("--"))
        .ok_or_else(|| format!("{flag} requires a value"))?;
    if flag == "--clip-index" {
        let i = value
            .parse::<usize>()
            .map_err(|_| "--clip-index requires a nonnegative integer")?;
        if i >= names.len() {
            return Err(format!("no clip at index {i} ({} clips)", names.len()));
        }
        return Ok(Some(i));
    }
    let mut hits = names.iter().enumerate().filter(|(_, name)| *name == value);
    let (index, _) = hits
        .next()
        .ok_or_else(|| format!("no clip named {value}; clips: {}", names.join(", ")))?;
    if hits.next().is_some() {
        return Err(format!("multiple clips named {value}; use --clip-index"));
    }
    Ok(Some(index))
}

#[derive(Clone, Copy)]
struct Timeline {
    start: f64,
    end: f64,
    keys: usize,
}

fn timeline(glb: &Glb, index: usize) -> Result<Timeline, String> {
    let times = wb_core::clip_diff::key_times(glb, index)?;
    let start = times[0];
    let end = times[times.len() - 1];
    Ok(Timeline {
        start,
        end,
        keys: times.len(),
    })
}

#[derive(Serialize)]
struct Channel<'a> {
    index: usize,
    sampler_index: usize,
    node_index: Option<usize>,
    node_name: Option<&'a str>,
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pointer: Option<&'a str>,
    interpolation: &'a str,
    key_count: usize,
    start_seconds: f64,
    end_seconds: f64,
    key_values_vary: bool,
    nonzero_segment_tangents: bool,
}

#[derive(Serialize)]
struct Clip<'a> {
    index: usize,
    name: &'a str,
    start_seconds: f64,
    end_seconds: f64,
    duration_seconds: f64,
    varying_channels: usize,
    channels: Vec<Channel<'a>>,
}

fn id(v: &Value, what: &str) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("invalid {what} index"))
}

fn channel<'a>(
    glb: &'a Glb,
    entry: &'a Value,
    index: usize,
    samplers: &'a [Value],
    times: &mut HashMap<usize, Timeline>,
) -> Result<Channel<'a>, String> {
    let target = &entry["target"];
    let path = target["path"].as_str().ok_or("missing target path")?;
    let pointer = target["extensions"]["KHR_animation_pointer"]["pointer"].as_str();
    let node_index = target.get("node").map(|v| id(v, "node")).transpose()?;
    match path {
        "pointer" if pointer.is_some() => (),
        "rotation" | "translation" | "scale" | "weights" if node_index.is_some() => (),
        _ => return Err(format!("unsupported or incomplete channel target {path}")),
    }
    let node = node_index
        .map(|n| {
            glb.list("nodes")
                .get(n)
                .ok_or_else(|| format!("missing node {n}"))
        })
        .transpose()?;
    let si = id(&entry["sampler"], "sampler")?;
    let sampler = samplers
        .get(si)
        .ok_or_else(|| format!("missing sampler {si}"))?;
    let input = id(&sampler["input"], "input accessor")?;
    let time = match times.entry(input) {
        std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
        std::collections::hash_map::Entry::Vacant(entry) => *entry.insert(timeline(glb, input)?),
    };
    let interpolation = wb_core::clip_diff::interpolation(sampler)?;
    let (a, blocks) = wb_core::clip_diff::key_values(glb, sampler, path, time.keys)?;
    let width = a.data.len() / (time.keys * blocks);
    let at = if blocks == 3 { width } else { 0 };
    let first = &a.data[at..at + width];
    let mut key_values_vary = false;
    let mut nonzero_segment_tangents = false;
    for (k, group) in a.data.chunks_exact(width * blocks).enumerate() {
        let value = &group[at..at + width];
        // q and -q describe the same orientation for stepped and shortest-path linear sampling.
        let equivalent_rotation =
            path == "rotation" && blocks == 1 && value.iter().zip(first).all(|(a, b)| *a == -*b);
        key_values_vary |= value != first && !equivalent_rotation;
        if blocks == 3 {
            nonzero_segment_tangents |= (k > 0 && group[..width].iter().any(|v| *v != 0.0))
                || (k + 1 < time.keys && group[2 * width..].iter().any(|v| *v != 0.0));
        }
    }
    Ok(Channel {
        index,
        sampler_index: si,
        node_index,
        node_name: node.and_then(|n| n["name"].as_str()),
        path,
        pointer,
        interpolation,
        key_count: time.keys,
        start_seconds: time.start,
        end_seconds: time.end,
        key_values_vary,
        nonzero_segment_tangents,
    })
}

fn export_clip(mut glb: Glb, index: usize, source: &Path, out: &Path) -> Result<(), String> {
    let has_external_uri = ["buffers", "images"].iter().any(|&key| {
        glb.list(key)
            .iter()
            .filter_map(|item| item["uri"].as_str())
            .any(|uri| {
                !uri.get(..5)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
            })
    });
    if has_external_uri {
        let parent = |path: &Path| {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .canonicalize()
                .map_err(|err| format!("{}: {err}", path.display()))
        };
        if parent(source)? != parent(out)? {
            return Err(
                "this GLB references external resources; save the new GLB beside the source".into(),
            );
        }
    }

    glb.json["animations"] = Value::Array(vec![glb.json["animations"][index].take()]);
    let mut json = serde_json::to_vec(&glb.json).map_err(|err| err.to_string())?;
    json.resize(json.len().next_multiple_of(4), b' ');
    glb.chunks[0].data = json;
    let size = glb
        .chunks
        .iter()
        .try_fold(12u64, |size, chunk| {
            size.checked_add(8 + chunk.data.len() as u64)
        })
        .filter(|&size| size <= u64::from(u32::MAX))
        .ok_or("output exceeds the GLB size limit")?;
    crate::output::create_new(out, |file| {
        // Write the original chunks directly so large exports need no second copy of the BIN.
        let mut write = |bytes: &[u8]| file.write_all(bytes).map_err(|err| err.to_string());
        write(b"glTF")?;
        write(&glb.version.to_le_bytes())?;
        write(&(size as u32).to_le_bytes())?;
        for chunk in &glb.chunks {
            write(&(chunk.data.len() as u32).to_le_bytes())?;
            write(&chunk.kind.to_le_bytes())?;
            write(&chunk.data)?;
        }
        let (reopened, written_size) = read_metadata(file)?;
        if reopened != glb.json || written_size != size {
            return Err("saved GLB did not match the selected clip and source metadata".into());
        }
        Ok(())
    })
}

pub fn run(args: &Args) -> Result<(), String> {
    let mut file = None;
    let mut output = None;
    let mut words = args.0.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--json" => (),
            "--clip" | "--clip-index" => {
                words
                    .next()
                    .filter(|s| !s.starts_with("--"))
                    .ok_or_else(|| format!("{word} requires a value"))?;
            }
            "--out" if output.is_none() => {
                output = Some(
                    words
                        .next()
                        .filter(|s| !s.starts_with("--"))
                        .ok_or("--out requires a path")?,
                );
            }
            "--out" => return Err("clips takes one output path".into()),
            _ if word.starts_with("--") => return Err(format!("unknown clips option {word}")),
            _ if file.is_none() => file = Some(word),
            _ => return Err("clips takes one GLB path".into()),
        }
    }
    let file = file.ok_or("clips requires MODEL.glb")?;
    let glb = Glb::parse(&std::fs::read(file).map_err(|e| format!("{file}: {e}"))?)?;
    if glb.version != 2 || glb.json["asset"]["version"] != "2.0" {
        return Err("expected a glTF 2.0 GLB".into());
    }
    let animations = match glb.json.get("animations") {
        None => &[][..],
        Some(a) => a
            .as_array()
            .ok_or("animations must be an array")?
            .as_slice(),
    };
    let names: Vec<_> = animations
        .iter()
        .enumerate()
        .map(|(i, a)| {
            a["name"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("clip{i}"))
        })
        .collect();
    let selected = select(args, &names)?;
    let export = output
        .map(|out| {
            selected
                .map(|index| (out, index))
                .ok_or("clips --out requires --clip or --clip-index")
        })
        .transpose()?;
    let mut clips = Vec::new();
    let mut times = HashMap::new();
    for (i, a) in animations
        .iter()
        .enumerate()
        .filter(|(i, _)| selected.is_none_or(|s| s == *i))
    {
        let samplers = a["samplers"]
            .as_array()
            .ok_or_else(|| format!("clip {i} needs samplers"))?;
        let entries = a["channels"]
            .as_array()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| format!("clip {i} needs channels"))?;
        let mut channels = Vec::new();
        for (k, ch) in entries.iter().enumerate() {
            channels.push(
                channel(&glb, ch, k, samplers, &mut times)
                    .map_err(|e| format!("clip {i} ({}) channel {k}: {e}", names[i]))?,
            );
        }
        let start = channels
            .iter()
            .map(|c| c.start_seconds)
            .fold(f64::INFINITY, f64::min);
        let end = channels.iter().map(|c| c.end_seconds).fold(0.0, f64::max);
        let varying_channels = channels
            .iter()
            .filter(|c| c.key_values_vary || c.nonzero_segment_tangents)
            .count();
        clips.push(Clip {
            index: i,
            name: &names[i],
            start_seconds: start,
            end_seconds: end,
            duration_seconds: end,
            varying_channels,
            channels,
        });
    }
    let mut report = args
        .flag("--json")
        .then(|| serde_json::json!({"input":file,"clips":clips}));
    if let Some((out, source_index)) = export {
        export_clip(glb, source_index, Path::new(file), Path::new(out))?;
        if let Some(report) = &mut report {
            report["output"] =
                serde_json::json!({"path":out,"source_clip_index":source_index,"clip_index":0});
        } else {
            println!(
                "Saved clip [{source_index}] {} to {out} as clip [0]",
                names[source_index]
            );
        }
        if let Some(report) = report {
            println!("{report}");
        }
        return Ok(());
    }
    if let Some(report) = report {
        println!("{report}");
    } else {
        println!("{} animation clips in {file}", animations.len());
        for clip in clips {
            println!(
                "[{}] {}  {:.3} s  {} of {} channels vary",
                clip.index,
                clip.name,
                clip.duration_seconds,
                clip.varying_channels,
                clip.channels.len()
            );
            if selected.is_some() {
                for c in clip.channels {
                    let target = match c.node_index {
                        Some(i) => format!("node [{i}] {}", c.node_name.unwrap_or("(unnamed)")),
                        None => c.pointer.unwrap_or("").to_owned(),
                    };
                    let state = if c.key_values_vary || c.nonzero_segment_tangents {
                        "varying"
                    } else {
                        "constant"
                    };
                    println!(
                        "  {target}  {}  {}  {} keys  {state}",
                        c.path, c.interpolation, c.key_count
                    );
                }
            }
        }
    }
    Ok(())
}
