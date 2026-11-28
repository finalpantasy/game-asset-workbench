use crate::{output, Args};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Frame {
    index: usize,
    rect: [u32; 4],
    time_seconds: f64,
}

#[derive(Deserialize)]
struct Manifest {
    output: PathBuf,
    clip: String,
    width: u32,
    height: u32,
    duration_seconds: f64,
    frame_duration_seconds: f64,
    frames: Vec<Frame>,
}

struct Animation {
    sheet: usize,
    manifest: Manifest,
}

fn validate(m: &Manifest) -> Result<(), String> {
    if m.clip.is_empty() || m.frames.is_empty() {
        return Err("clip name and frames are required".into());
    }
    let step = m.frame_duration_seconds;
    let rate = (1.0 / step) as f32;
    if !step.is_finite() || step <= 0.0 || !rate.is_finite() || rate <= 0.0 {
        return Err("frame_duration_seconds must give a finite positive playback rate".into());
    }
    let matches_time = |actual: f64, expected: f64| {
        expected.is_finite()
            && (actual - expected).abs() <= f64::from(f32::EPSILON) * expected.abs()
    };
    if !matches_time(m.duration_seconds, step * m.frames.len() as f64) {
        return Err("duration_seconds disagrees with frame count and timing".into());
    }
    for (i, f) in m.frames.iter().enumerate() {
        if f.index != i || !matches_time(f.time_seconds, step * i as f64) {
            return Err(format!("frame {i} has an inconsistent index or timestamp"));
        }
        let [x, y, w, h] = f.rect;
        if w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|r| r > m.width)
            || y.checked_add(h).is_none_or(|b| b > m.height)
        {
            return Err(format!("frame {i} has an empty or out-of-bounds rectangle"));
        }
    }
    Ok(())
}

fn load_manifest(path: &Path, scope: Option<&Path>) -> Result<(Manifest, PathBuf), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let m: Manifest = if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        // Windows PowerShell 5 writes redirected stdout as UTF-16LE.
        if wide.len() % 2 != 0 {
            return Err("truncated UTF-16 manifest".into());
        }
        let words: Vec<_> = wide
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        serde_json::from_str(&String::from_utf16(&words).map_err(|e| e.to_string())?)
    } else {
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
    }
    .map_err(|e| e.to_string())?;
    validate(&m)?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let filename = m
        .output
        .file_name()
        .ok_or("manifest output needs a PNG filename")?;
    let recorded = parent.join(&m.output);
    let path = if recorded.try_exists().map_err(|e| e.to_string())? {
        recorded
    } else {
        parent.join(filename)
    };
    let sheet = fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if scope.is_some_and(|root| !crate::project::within(&sheet, root)) {
        return Err("the manifest's sprite sheet must be inside the project folder".into());
    }
    if !sheet
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
    {
        return Err("sheet must be a PNG".into());
    }
    let (w, h) = image::ImageReader::open(&sheet)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| format!("{}: {e}", sheet.display()))?;
    if (w, h) != (m.width, m.height) {
        return Err(format!(
            "{} is {w} x {h}, manifest declares {} x {}",
            sheet.display(),
            m.width,
            m.height
        ));
    }
    Ok((m, sheet))
}

// Both paths are canonical. Relative external resources keep working if the project is moved.
fn relative_resource(base: &Path, sheet: &Path) -> Result<String, String> {
    let common = base
        .components()
        .zip(sheet.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return Err("the resource and its sheets must share a filesystem root".into());
    }
    let mut rel = PathBuf::new();
    for _ in base.components().skip(common) {
        rel.push("..");
    }
    rel.extend(sheet.components().skip(common));
    let text = rel.to_str().ok_or("Godot resource paths must be UTF-8")?;
    Ok(if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    })
}

fn encode(animations: &[Animation], textures: &[String]) -> String {
    let count: usize = animations.iter().map(|a| a.manifest.frames.len()).sum();
    let mut text = format!(
        "[gd_resource type=\"SpriteFrames\" load_steps={} format=3]\n",
        1 + textures.len() + count
    );
    for (i, path) in textures.iter().enumerate() {
        writeln!(
            text,
            "\n[ext_resource type=\"Texture2D\" path={} id=\"Texture_{i}\"]",
            serde_json::to_string(path).unwrap()
        )
        .unwrap();
    }
    for (ai, a) in animations.iter().enumerate() {
        for frame in &a.manifest.frames {
            let [x, y, w, h] = frame.rect;
            writeln!(
                text,
                "\n[sub_resource type=\"AtlasTexture\" id=\"Frame_{ai}_{}\"]",
                frame.index
            )
            .unwrap();
            writeln!(text, "atlas = ExtResource(\"Texture_{}\")", a.sheet).unwrap();
            writeln!(
                text,
                "region = Rect2({x}, {y}, {w}, {h})\nfilter_clip = true"
            )
            .unwrap();
        }
    }
    text.push_str("\n[resource]\nanimations = [");
    for (ai, a) in animations.iter().enumerate() {
        if ai > 0 {
            text.push_str(", ");
        }
        text.push_str("{\n\"frames\": [");
        for frame in &a.manifest.frames {
            if frame.index > 0 {
                text.push_str(", ");
            }
            write!(
                text,
                "{{\"duration\": 1.0, \"texture\": SubResource(\"Frame_{ai}_{}\")}}",
                frame.index
            )
            .unwrap();
        }
        let name = serde_json::to_string(&a.manifest.clip).unwrap();
        write!(
            text,
            "],\n\"loop\": true,\n\"name\": &{name},\n\"speed\": {}\n}}",
            1.0 / a.manifest.frame_duration_seconds
        )
        .unwrap();
    }
    text.push_str("]\n");
    text
}

pub fn run(args: &Args) -> Result<(), String> {
    let mut inputs = Vec::new();
    let mut output = None;
    let mut json = false;
    let mut scope = None;
    let mut words = args.0.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--out" if output.is_none() => {
                output = Some(Path::new(
                    words
                        .next()
                        .filter(|x| !x.starts_with("--"))
                        .ok_or("--out requires NEW.tres")?,
                ))
            }
            "--json" => json = true,
            "--project-only" => scope = Some(crate::project::get().root.as_path()),
            _ if word.starts_with("--") => {
                return Err(format!("unknown or repeated sprite-frames option {word}"))
            }
            _ => inputs.push(Path::new(word)),
        }
    }
    if inputs.is_empty() {
        return Err("sprite-frames requires at least one sprite-sheet JSON manifest".into());
    }
    let out = output.ok_or("sprite-frames requires --out NEW.tres")?;
    if !out
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("tres"))
    {
        return Err("--out must end in .tres".into());
    }
    let base = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|e| format!("{}: {e}", out.display()))?;
    let mut sheet_ids = HashMap::new();
    let mut textures = Vec::new();
    let mut animations = Vec::new();
    let mut names = HashSet::new();
    for path in inputs {
        let (m, sheet) = load_manifest(path, scope).map_err(|e| format!("{}: {e}", path.display()))?;
        if !names.insert(m.clip.clone()) {
            return Err(format!(
                "duplicate animation name {:?} in {}",
                m.clip,
                path.display()
            ));
        }
        let index = match sheet_ids.entry(sheet) {
            std::collections::hash_map::Entry::Occupied(e) => *e.get(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let index = textures.len();
                textures.push(relative_resource(&base, e.key())?);
                e.insert(index);
                index
            }
        };
        animations.push(Animation {
            sheet: index,
            manifest: m,
        });
    }
    let text = encode(&animations, &textures);
    output::write_new(out, text.as_bytes(), text.len() as u64)?;
    if json {
        let rows:Vec<_>=animations.iter().map(|a|serde_json::json!({"name":a.manifest.clip,"frames":a.manifest.frames.len(),"fps":1.0/a.manifest.frame_duration_seconds})).collect();
        println!(
            "{}",
            serde_json::json!({"output":out,"animations":rows,"textures":textures})
        );
    } else {
        println!(
            "Wrote {} with {} animations from {} PNG sheets",
            out.display(),
            animations.len(),
            textures.len()
        );
    }
    Ok(())
}
