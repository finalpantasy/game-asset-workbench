//! Unlit camera passes from the native Workbench renderer.
use crate::{output, Args};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use serde_json::json;
use std::collections::BTreeSet;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use wb_core::{
    preview,
    render::{self, Camera, Filter, Options, SurfacePasses},
    Model, Texture,
};

pub const USAGE: &str = "  gaw shot MODEL.glb --out-dir NEW [--passes albedo,depth,id,uv,position]
      Unlit PNG and registered NumPy passes from an embedded GLB, in glTF Y-up coordinates.
      --size W[,H]  --camera ortho|persp  --yaw DEG  --pitch DEG  --target x,y,z
      --ortho-scale HEIGHT  --distance N  --fov DEG  --part NAME  --clip NAME  --time SEC";

pub fn run(args: &Args) -> Result<(), String> {
    if args.flag("--help") || args.flag("-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let files = args.positionals();
    let [source] = files.as_slice() else {
        return Err("shot expects one embedded GLB".into());
    };
    let out = PathBuf::from(args.opt("--out-dir").ok_or("shot needs --out-dir NEW")?);
    output::check_new(&out)?;
    crate::project::get().ensure_not_game(&out)?;
    let requested: BTreeSet<_> = args
        .opt("--passes")
        .unwrap_or("albedo")
        .split(',')
        .collect();
    if let Some(unknown) = requested
        .iter()
        .find(|name| !["albedo", "depth", "id", "uv", "position"].contains(name))
    {
        return Err(format!("unknown shot pass {unknown:?}"));
    }
    let (width, height) = size(args.opt("--size").unwrap_or("512"))?;
    let model = Model::open(source)?;
    let clip = args
        .opt("--clip")
        .map(|name| {
            model
                .clips
                .iter()
                .position(|clip| clip == name)
                .ok_or_else(|| format!("unknown clip {name:?}"))
        })
        .transpose()?;
    let time = number(args, "--time", 0.0)?;
    if time < 0.0 || (clip.is_none() && args.opt("--time").is_some()) {
        return Err("--time requires a clip and a nonnegative time".into());
    }
    let mut pose = preview::Preview::new(&model, clip)?.pose(time)?;
    if let Some(part) = args.opt("--part") {
        pose.retain(|instance| model.meshes[instance.mesh].name.eq_ignore_ascii_case(part));
    }
    if pose.is_empty() {
        return Err("no visible mesh primitive matched this shot".into());
    }
    let (lo, hi) = preview::bounds(&model, &pose)?.ok_or("the shot has no vertices")?;
    let camera = camera(args, lo, hi, width as f32 / height as f32)?;
    let image_indices: BTreeSet<_> = pose
        .iter()
        .filter_map(|p| model.meshes[p.mesh].image)
        .collect();
    let textures = model
        .images
        .iter()
        .enumerate()
        .map(|(i, image)| {
            image_indices
                .contains(&i)
                .then(|| {
                    Texture::decode(&image.bytes)
                        .map_err(|error| format!("image {i} ({}): {error}", image.name))
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut passes = SurfacePasses {
        depth: requested.contains("depth").then(Vec::new),
        uv: requested.contains("uv").then(Vec::new),
        position: requested.contains("position").then(Vec::new),
        instance: requested.contains("id").then(Vec::new),
    };
    let options = Options {
        cam: camera,
        w: width,
        h: height,
        background: ([0; 3], [0; 3]),
        filter: Filter::Smooth,
        positions: None,
    };
    let mut frame = render::render_passes(
        &model,
        &textures,
        &options,
        &pose,
        &|_, _| true,
        &mut passes,
    );
    if frame.pick.iter().all(|&id| id < 0) {
        return Err("the camera sees no surface; check the target, scale, and part".into());
    }
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::create_dir(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    if requested.contains("albedo") {
        frame.transparent_background();
        output::create_new(&out.join("albedo.png"), |file| {
            PngEncoder::new(file)
                .write_image(
                    &frame.rgba,
                    width as u32,
                    height as u32,
                    ExtendedColorType::Rgba8,
                )
                .map_err(|error| error.to_string())
        })?;
    }
    let shape = [height, width];
    if let Some(values) = passes.depth {
        npy(
            &out.join("depth.npy"),
            "<f4",
            &shape,
            values.into_iter().map(f32::to_le_bytes),
        )?;
    }
    if let Some(values) = passes.uv {
        npy(
            &out.join("uv.npy"),
            "<f4",
            &[height, width, 2],
            values.into_iter().flatten().map(f32::to_le_bytes),
        )?;
    }
    if let Some(values) = passes.position {
        npy(
            &out.join("position.npy"),
            "<f4",
            &[height, width, 3],
            values.into_iter().flatten().map(f32::to_le_bytes),
        )?;
    }
    if let Some(values) = passes.instance {
        npy(
            &out.join("id.npy"),
            "<u4",
            &shape,
            values.into_iter().map(u32::to_le_bytes),
        )?;
        npy(
            &out.join("triangle.npy"),
            "<i4",
            &shape,
            frame.pick.into_iter().map(i32::to_le_bytes),
        )?;
        let offsets = render::tri_offsets(&model);
        let ids: Vec<_> = pose.iter().enumerate().map(|(i, instance)| {
            let mesh = &model.meshes[instance.mesh];
            json!({"id": i + 1, "primitive": instance.mesh, "name": mesh.name, "image": mesh.image,
                "first_triangle": offsets[instance.mesh], "triangle_count": mesh.tris.len()})
        }).collect();
        write_json(
            &out.join("id.json"),
            &json!({"instances": ids, "background": 0, "triangle_background": -1}),
        )?;
    }
    write_json(
        &out.join("camera.json"),
        &json!({
            "schema_version": 1, "size": [width, height], "axes": "glTF Y-up",
            "projection": if camera.ortho { "orthographic" } else { "perspective" },
            "yaw_deg": camera.yaw.to_degrees(), "pitch_deg": camera.pitch.to_degrees(), "target": camera.target,
            "distance": camera.dist, "fov_y_deg": camera.fov_y.to_degrees(), "ortho_scale": camera.ortho_half * 2.0,
            "clip": args.opt("--clip"), "time_seconds": time, "passes": requested,
        }),
    )?;
    println!("Rendered {} × {} to {}", width, height, out.display());
    Ok(())
}

fn size(value: &str) -> Result<(usize, usize), String> {
    let (w, h) = value.split_once(',').unwrap_or((value, value));
    let dimension = |text: &str| {
        text.parse::<usize>()
            .ok()
            .filter(|i| (16..=4096).contains(i))
    };
    dimension(w)
        .zip(dimension(h))
        .ok_or_else(|| "--size needs dimensions between 16 and 4096".into())
}

fn number(args: &Args, key: &str, default: f32) -> Result<f32, String> {
    let Some(value) = args.opt(key) else {
        return Ok(default);
    };
    value
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key} needs a finite number"))
}

fn camera(args: &Args, lo: [f32; 3], hi: [f32; 3], aspect: f32) -> Result<Camera, String> {
    let ortho = match args.opt("--camera").unwrap_or("ortho") {
        "ortho" => true,
        "persp" => false,
        _ => return Err("--camera needs ortho or persp".into()),
    };
    let mut camera = Camera::fit_bounds(lo, hi, aspect, 0.8, ortho);
    camera.yaw = number(args, "--yaw", 180.0)?.rem_euclid(360.0).to_radians();
    let pitch = number(args, "--pitch", 0.0)?;
    let fov = number(args, "--fov", 30.0)?;
    let scale = number(args, "--ortho-scale", camera.ortho_half * 2.0)?;
    camera.fov_y = fov.to_radians();
    camera.ortho_half = scale * 0.5;
    camera.dist = number(args, "--distance", camera.dist)?;
    if pitch.abs() >= 90.0 || !(1.0..179.0).contains(&fov) || scale <= 0.0 || camera.dist <= 0.0 {
        return Err("shot needs pitch between -90 and 90, FOV between 1 and 179, and positive scale and distance".into());
    }
    camera.pitch = pitch.to_radians();
    if let Some(target) = args.opt("--target") {
        camera.target = target
            .split(',')
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()
            .and_then(|v| <[f32; 3]>::try_from(v).ok())
            .filter(|v| v.iter().all(|x| x.is_finite()))
            .ok_or("--target needs three finite comma-separated coordinates")?;
    }
    Ok(camera)
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    output::create_new(path, |file| {
        serde_json::to_writer_pretty(file, value).map_err(|error| error.to_string())
    })
}

fn npy<const N: usize>(
    path: &Path,
    dtype: &str,
    dims: &[usize],
    values: impl Iterator<Item = [u8; N]>,
) -> Result<(), String> {
    let sizes = dims
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut header =
        format!("{{'descr': '{dtype}', 'fortran_order': False, 'shape': ({sizes}), }}");
    let padding = (64 - (10 + header.len() + 1) % 64) % 64;
    header.push_str(&" ".repeat(padding));
    header.push('\n');
    output::create_new(path, |file| {
        let mut out = BufWriter::new(file);
        let write = || -> std::io::Result<()> {
            out.write_all(b"\x93NUMPY\x01\x00")?;
            out.write_all(&(header.len() as u16).to_le_bytes())?;
            out.write_all(header.as_bytes())?;
            for value in values {
                out.write_all(&value)?;
            }
            out.flush()
        };
        write().map_err(|error| error.to_string())
    })
}
