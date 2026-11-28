use crate::{clipcmd, output, Args};
use image::ImageEncoder;
use serde_json::json;
use std::path::Path;
use wb_core::{
    image_textures,
    preview::{self, Preview},
    render::{self, Camera},
    Model,
};

// Reserve at most 64 MiB for the sheet. The renderer also holds one RGBA tile and its depth/pick buffers.
const MAX_PIXELS: usize = 4096 * 4096;

fn positive(args: &Args, key: &str, default: usize) -> Result<usize, String> {
    args.opt(key).map_or(Ok(default), |s| {
        s.parse::<usize>()
            .ok()
            .filter(|v| *v > 0)
            .ok_or_else(|| format!("{key} requires a positive integer"))
    })
}

fn input_path(args: &Args) -> Result<&str, String> {
    let mut input = None;
    let mut words = args.0.iter().map(String::as_str);
    let mut seen = std::collections::HashSet::new();
    while let Some(word) = words.next() {
        if word.starts_with("--") && !seen.insert(word) {
            return Err(format!("repeated option {word}"));
        }
        match word {
            "--json" => (),
            "--clip" | "--clip-index" | "--out" | "--frames" | "--columns" | "--size" | "--yaw" => {
                words
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("{word} requires a value"))?;
            }
            _ if word.starts_with("--") => {
                return Err(format!("unknown sprite-sheet option {word}"))
            }
            _ if input.is_none() => input = Some(word),
            _ => return Err("sprite-sheet takes one GLB path".into()),
        }
    }
    input.ok_or("sprite-sheet requires MODEL.glb".into())
}

// Fit one camera across every sampled pose to keep the frame stable across the sheet.
fn clip_camera(
    model: &Model,
    preview: &Preview<'_>,
    times: &[f32],
    yaw: f32,
) -> Result<Camera, String> {
    let mut cam = preview.camera()?;
    cam.yaw += yaw.to_radians();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for &time in times {
        if let Some((lower, upper)) = preview::bounds(model, &preview.pose(time)?)? {
            for k in 0..3 {
                lo[k] = lo[k].min(lower[k]);
                hi[k] = hi[k].max(upper[k]);
            }
        }
    }
    if !lo[0].is_finite() {
        return Err("model contains no vertices".into());
    }
    cam.contain_bounds(lo, hi);
    Ok(cam)
}

pub fn run(args: &Args) -> Result<(), String> {
    let input = input_path(args)?;
    let out = Path::new(
        args.opt("--out")
            .ok_or("sprite-sheet requires --out NEW.png")?,
    );
    if !out
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
    {
        return Err("--out must end in .png".into());
    }
    if out
        .try_exists()
        .map_err(|e| format!("{}: {e}", out.display()))?
    {
        return Err(format!("{} already exists", out.display()));
    }
    let frames = positive(args, "--frames", 8)?;
    if frames > 1024 {
        return Err("--frames supports up to 1024 samples".into());
    }
    let columns = positive(args, "--columns", (frames as f64).sqrt().ceil() as usize)?;
    let rows = frames.div_ceil(columns);
    let size = positive(args, "--size", 128)?;
    let yaw: f32 = args
        .opt("--yaw")
        .unwrap_or("0")
        .parse()
        .map_err(|_| "--yaw requires degrees")?;
    if !yaw.is_finite() {
        return Err("--yaw requires finite degrees".into());
    }
    let width = size
        .checked_mul(columns)
        .ok_or("sheet width is too large")?;
    let height = size.checked_mul(rows).ok_or("sheet height is too large")?;
    let pixels = width
        .checked_mul(height)
        .filter(|&n| n <= MAX_PIXELS)
        .ok_or("sheet exceeds 16 megapixels; reduce --size, --frames or --columns")?;
    let model = Model::open(Path::new(input))?;
    let clip = clipcmd::select(args, &model.clips)?
        .ok_or("choose an animation with --clip NAME or --clip-index N; gaw clips lists both")?;
    let preview = Preview::new(&model, Some(clip))?;
    for channel in model.glb.list("animations")[clip]["channels"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let path = channel["target"]["path"].as_str().unwrap_or("(missing)");
        if !matches!(path, "translation" | "rotation" | "scale")
            && !(path == "weights" && preview.uses_scene())
        {
            return Err(format!("clip {clip} animates {path}; sprite-sheet supports translation, rotation, scale and morph weights"));
        }
    }
    let duration = preview.duration();
    if !duration.is_finite() || duration <= 0.0 {
        return Err("clip has no positive playback duration; use render for a single pose".into());
    }
    let interval = f64::from(duration) / frames as f64;
    let times: Vec<_> = (0..frames).map(|i| (i as f64 * interval) as f32).collect();
    let cam = clip_camera(&model, &preview, &times, yaw)?;
    let textures = image_textures(&model);
    for primitive in preview.pose(0.0)? {
        let mesh = &model.meshes[primitive.mesh];
        if let Some(i) = mesh.image {
            if textures.get(i).and_then(Option::as_ref).is_none() {
                return Err(format!(
                    "mesh {} uses image {i}, which could not be decoded",
                    mesh.name
                ));
            }
        }
    }
    let mut sheet = vec![0u8; pixels * 4];
    let mut entries = Vec::new();
    let mut any_visible = false;
    for (i, &time) in times.iter().enumerate() {
        let pose = preview.pose(time)?;
        let opts = render::Options {
            cam,
            w: size,
            h: size,
            background: ([0; 3], [0; 3]),
            filter: render::Filter::Smooth,
            positions: None,
        };
        let mut tile = render::render_preview(&model, &textures, &opts, &pose, &|_, _| None);
        let bounds = tile.transparent_background();
        any_visible |= bounds.is_some();
        let (x, y) = ((i % columns) * size, (i / columns) * size);
        for (dy, row) in tile.rgba.chunks_exact(size * 4).enumerate() {
            let offset = ((y + dy) * width + x) * 4;
            sheet[offset..offset + row.len()].copy_from_slice(row);
        }
        entries.push(
            json!({"index":i,"time_seconds":time,"rect":[x,y,size,size],"visible_bounds":bounds}),
        );
    }
    if !any_visible {
        return Err("no visible triangles at any sampled time".into());
    }
    output::create_new(out, |file| {
        image::codecs::png::PngEncoder::new(file)
            .write_image(
                &sheet,
                width as u32,
                height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| e.to_string())
    })?;
    if args.flag("--json") {
        println!(
            "{}",
            json!({"input":input,"output":out,"clip":model.clips[clip],"clip_index":clip,"duration_seconds":duration,
            "frame_duration_seconds":interval,"frame_size":size,"width":width,"height":height,"columns":columns,"rows":rows,
            "camera":{"yaw_degrees":yaw,"target":cam.target,"distance":cam.dist,"fov_y_radians":cam.fov_y},"frames":entries})
        );
    } else {
        println!("{}: {frames} frames of {} ({duration:.3} s), {columns} columns by {rows} rows, {size} px per tile",out.display(),model.clips[clip]);
    }
    Ok(())
}
