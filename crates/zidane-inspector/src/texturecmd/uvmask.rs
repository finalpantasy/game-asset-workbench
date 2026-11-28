use super::{mask, usage};
use crate::{output, project, Args};
use image::{GrayImage, Rgba, RgbaImage};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use wb_core::glb::{read_metadata, Glb};

const USAGE: &str = "gaw textures uv-mask MODEL.glb --image-index N --mesh-index N [--primitive-index N] --out-dir NEW";
const BASE_COLOR: &str = "pbrMetallicRoughness.baseColorTexture";
const FILTER_PAD: f64 = std::f64::consts::SQRT_2;
const WORK_LIMIT: u64 = 256_000_000;
const SELECTED: u8 = 1;
const SHARED: u8 = 2;
const GUARDED: u8 = 4;

#[derive(Clone, Copy)]
pub struct Selection {
    pub image: usize,
    pub mesh: usize,
    pub primitive: Option<usize>,
}

impl Selection {
    pub fn from_args(args: &Args) -> Result<Self, String> {
        let index = |key| -> Result<Option<usize>, String> {
            if !args.flag(key) {
                return Ok(None);
            }
            args.opt(key)
                .and_then(|v| v.parse().ok())
                .map(Some)
                .ok_or_else(|| format!("{key} needs a nonnegative glTF index"))
        };
        Ok(Self {
            image: index("--image-index")?.ok_or("--image-index is required")?,
            mesh: index("--mesh-index")?.ok_or("--mesh-index is required")?,
            primitive: index("--primitive-index")?,
        })
    }

    fn selects(self, binding: &usage::Binding<'_>) -> bool {
        binding.slot == BASE_COLOR
            && binding.mesh == self.mesh
            && self.primitive.is_none_or(|part| part == binding.primitive)
    }
}

pub struct ImageChoice {
    pub image: usize,
    pub name: String,
    pub meshes: Vec<MeshChoice>,
}

pub struct MeshChoice {
    pub mesh: usize,
    pub name: String,
    pub primitives: Vec<usize>,
}

pub fn choices(path: &Path) -> Result<Vec<ImageChoice>, String> {
    let (doc, _) = read_metadata(&mut std::fs::File::open(path).map_err(|err| err.to_string())?)?;
    let images = doc["images"].as_array().ok_or("The model has no images")?;
    let references = usage::collect(&doc, images.len())?;
    let mut result = Vec::new();
    for (image, entry) in images.iter().enumerate().filter(|(_, item)| {
        item["mimeType"] == "image/png"
            && item.get("bufferView").is_some()
            && item.get("uri").is_none()
    }) {
        let mut meshes = BTreeMap::<usize, MeshChoice>::new();
        for binding in references
            .bindings(image)
            .into_iter()
            .filter(|bind| bind.slot == BASE_COLOR)
        {
            let row = meshes.entry(binding.mesh).or_insert_with(|| MeshChoice {
                mesh: binding.mesh,
                name: binding.mesh_name.unwrap_or("Unnamed mesh").to_owned(),
                primitives: Vec::new(),
            });
            if !row.primitives.contains(&binding.primitive) {
                row.primitives.push(binding.primitive);
            }
        }
        if !meshes.is_empty() {
            for mesh in meshes.values_mut() {
                mesh.primitives.sort_unstable();
            }
            result.push(ImageChoice {
                image,
                name: entry["name"].as_str().unwrap_or("Unnamed atlas").to_owned(),
                meshes: meshes.into_values().collect(),
            });
        }
    }
    if result.is_empty() {
        return Err("The GLB has no embedded base-color PNG atlases with mesh assignments".into());
    }
    Ok(result)
}

#[derive(Serialize)]
pub struct Blocker {
    pub mesh_index: usize,
    pub primitive_index: usize,
    pub mesh_name: Option<String>,
    pub slot: String,
    pub material_index: usize,
    pub tex_coord: u64,
}

#[derive(Serialize)]
pub struct Report {
    schema_version: u32,
    image_index: usize,
    mesh_index: usize,
    primitive_index: Option<usize>,
    pub size: [u32; 2],
    pub selected_texels: u64,
    pub shared_texels: u64,
    pub filter_guard_texels: u64,
    pub paintable_texels: u64,
    filter_guard_radius_px: f64,
    pub blockers: Vec<Blocker>,
}

struct Kit {
    atlas: Vec<u8>,
    mask: GrayImage,
    conflicts: RgbaImage,
    report: Report,
}

#[derive(Clone, Copy)]
enum Wrap {
    Repeat,
    Mirror,
    Clamp,
}

impl Wrap {
    fn parse(sampler: &Value, axis: &str) -> Result<Self, String> {
        match sampler
            .get(axis)
            .map(|v| v.as_u64().unwrap_or(0))
            .unwrap_or(10497)
        {
            10497 => Ok(Self::Repeat),
            33648 => Ok(Self::Mirror),
            33071 => Ok(Self::Clamp),
            _ => Err(format!("Unsupported sampler {axis}")),
        }
    }

    fn texel(self, coord: i64, size: i64) -> u32 {
        (match self {
            Self::Repeat => coord.rem_euclid(size),
            Self::Mirror => {
                let tile = coord.rem_euclid(2 * size);
                tile.min(2 * size - 1 - tile)
            }
            Self::Clamp => coord.clamp(0, size - 1),
        }) as u32
    }
}

fn index(value: &Value, label: &str) -> Result<usize, String> {
    value
        .as_u64()
        .and_then(|id| usize::try_from(id).ok())
        .ok_or_else(|| format!("Missing or invalid {label}"))
}

#[derive(Clone, Copy)]
struct UvTransform {
    scale: [f64; 2],
    offset: [f64; 2],
    sin: f64,
    cos: f64,
}

impl UvTransform {
    fn parse(value: &Value) -> Result<Self, String> {
        let pair = |name, default| -> Result<[f64; 2], String> {
            let Some(value) = value.get(name) else {
                return Ok(default);
            };
            let pair = value
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| format!("Invalid texture transform {name}"))?;
            match (pair[0].as_f64(), pair[1].as_f64()) {
                (Some(x), Some(y)) => Ok([x, y]),
                _ => Err(format!("Invalid texture transform {name}")),
            }
        };
        if !value.is_null() && !value.is_object() {
            return Err("Invalid KHR_texture_transform".into());
        }
        let rotation = match value.get("rotation") {
            Some(value) => value.as_f64().ok_or("Invalid texture transform rotation")?,
            None => 0.0,
        };
        let (sin, cos) = rotation.sin_cos();
        Ok(Self {
            scale: pair("scale", [1.0; 2])?,
            offset: pair("offset", [0.0; 2])?,
            sin,
            cos,
        })
    }

    fn map(self, [u, v]: [f64; 2], [w, h]: [u32; 2]) -> [f64; 2] {
        let [u, v] = [u * self.scale[0], v * self.scale[1]];
        [
            (u * self.cos - v * self.sin + self.offset[0]) * f64::from(w),
            (u * self.sin + v * self.cos + self.offset[1]) * f64::from(h),
        ]
    }
}

fn triangles(
    glb: &Glb,
    binding: &usage::Binding<'_>,
    size: [u32; 2],
) -> Result<(Vec<[[f64; 2]; 3]>, [Wrap; 2]), String> {
    let primitive = &glb.json["meshes"][binding.mesh]["primitives"][binding.primitive];
    let attributes = &primitive["attributes"];
    let uv_field = format!("TEXCOORD_{}", binding.tex_coord);
    let uv = glb.accessor(index(&attributes[&uv_field], &uv_field)?)?;
    let position_idx = index(&attributes["POSITION"], "POSITION")?;
    if uv.ncomp != 2
        || glb.json["accessors"][position_idx]["count"].as_u64() != Some(uv.count as u64)
    {
        return Err(format!("{uv_field} must provide one VEC2 per vertex"));
    }
    let elements = if let Some(accessor) = primitive.get("indices") {
        let indices = glb.accessor(index(accessor, "indices")?)?;
        if indices.ncomp != 1
            || indices
                .data
                .iter()
                .any(|&v| v < 0.0 || v.fract() != 0.0 || v >= uv.count as f64)
        {
            return Err("Triangle indices are invalid".into());
        }
        indices
            .data
            .into_iter()
            .map(|v| v as usize)
            .collect::<Vec<_>>()
    } else {
        (0..uv.count).collect()
    };
    let triplets: Vec<_> = match primitive["mode"].as_u64().unwrap_or(4) {
        4 if elements.len() % 3 == 0 => elements
            .chunks_exact(3)
            .map(|p| [p[0], p[1], p[2]])
            .collect(),
        5 => elements.windows(3).map(|p| [p[0], p[1], p[2]]).collect(),
        6 if elements.len() >= 3 => elements[1..]
            .windows(2)
            .map(|p| [elements[0], p[0], p[1]])
            .collect(),
        _ => {
            return Err(
                "The image is used by a primitive outside a valid triangle list, strip, or fan"
                    .into(),
            )
        }
    };
    let material = &glb.json["materials"][binding.material];
    let info = binding
        .slot
        .split('.')
        .fold(material, |value, key| &value[key]);
    let transform = UvTransform::parse(&info["extensions"]["KHR_texture_transform"])?;
    let texture = &glb.json["textures"][binding.texture];
    let sampler = if let Some(sampler) = texture.get("sampler") {
        glb.list("samplers")
            .get(index(sampler, "sampler")?)
            .ok_or("Missing sampler")?
    } else {
        &Value::Null
    };
    let wrap = [
        Wrap::parse(sampler, "wrapS")?,
        Wrap::parse(sampler, "wrapT")?,
    ];
    let triangles: Vec<_> = triplets
        .into_iter()
        .map(|p| p.map(|i| transform.map([uv.get(i, 0), uv.get(i, 1)], size)))
        .collect();
    if triangles
        .iter()
        .flatten()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() > 1e9)
    {
        return Err("UV positions are non-finite or outside the raster range".into());
    }
    Ok((triangles, wrap))
}

fn raster(
    points: [[f64; 2]; 3],
    size: [u32; 2],
    wrap: [Wrap; 2],
    pad: f64,
    work: &mut u64,
    mut paint: impl FnMut(usize),
) -> Result<(), String> {
    let lo: [i64; 2] = std::array::from_fn(|i| {
        (points.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min) - pad).floor() as i64
    });
    let hi: [i64; 2] = std::array::from_fn(|i| {
        (points
            .iter()
            .map(|p| p[i])
            .fold(f64::NEG_INFINITY, f64::max)
            + pad)
            .ceil() as i64
    });
    let w = (hi[0] - lo[0]) as usize;
    let h = (hi[1] - lo[1]) as usize;
    *work = work
        .checked_sub((w as u64).saturating_mul(h as u64))
        .ok_or("UVs require too much raster work at this atlas size")?;
    let put = |x: usize, y: usize, paint: &mut dyn FnMut(usize)| {
        let x = wrap[0].texel(x as i64 + lo[0], i64::from(size[0]));
        let y = wrap[1].texel(y as i64 + lo[1], i64::from(size[1]));
        paint(y as usize * size[0] as usize + x as usize);
    };
    let shifted = points.map(|p| [p[0] - lo[0] as f64, p[1] - lo[1] as f64]);
    let within_filter = |x: usize, y: usize| {
        let center = [x as f64 + 0.5, y as f64 + 0.5];
        (0..3).any(|i| {
            let [a, b] = [shifted[i], shifted[(i + 1) % 3]];
            let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
            let [px, py] = [center[0] - a[0], center[1] - a[1]];
            let len = dx * dx + dy * dy;
            let t = if len == 0.0 {
                0.0
            } else {
                ((px * dx + py * dy) / len).clamp(0.0, 1.0)
            };
            (px - t * dx).powi(2) + (py - t * dy).powi(2) <= pad * pad + 1e-9
        })
    };
    if pad == 0.0 {
        wb_core::uv::raster(shifted, w, h, 1e-7, |x, y| put(x, y, &mut paint));
    } else if wb_core::uv::signed_uv_area(shifted).abs() < 1e-10 {
        // Collapsed UVs still sample a line or point.
        for y in 0..h {
            for x in 0..w {
                if within_filter(x, y) {
                    put(x, y, &mut paint);
                }
            }
        }
    } else {
        // The padded triangle is a broad phase. Its mitered corners can
        // extend farther than the filter radius.
        wb_core::edit::raster_tri_pad(
            shifted.map(|p| p.map(|v| v as f32)),
            w,
            h,
            (pad + 0.001) as f32,
            |x, y, bary| {
                if bary.iter().all(|v| *v > 0.0) || within_filter(x, y) {
                    put(x, y, &mut paint);
                }
            },
        );
    }
    Ok(())
}

fn build(model: &Path, selection: Selection) -> Result<Kit, String> {
    let glb =
        Glb::parse(&std::fs::read(model).map_err(|err| format!("{}: {err}", model.display()))?)?;
    let images = glb.list("images");
    let image = images
        .get(selection.image)
        .ok_or("The selected image does not exist")?;
    if image["mimeType"] != "image/png" || image.get("uri").is_some() {
        return Err("Choose an embedded PNG atlas".into());
    }
    let atlas = glb
        .view_bytes(index(&image["bufferView"], "image bufferView")?)?
        .to_vec();
    let source = mask::read_embedded_png(&atlas)?.into_rgba8();
    let size = [source.width(), source.height()];
    let usage = usage::collect(&glb.json, images.len())?;
    let bindings = usage.bindings(selection.image);
    if !bindings.iter().any(|bind| selection.selects(bind)) {
        return Err("The selected mesh or primitive does not use this atlas as base color".into());
    }
    let mut coverage = vec![0u8; size[0] as usize * size[1] as usize];
    let mut blockers = Vec::new();
    let mut work = WORK_LIMIT;
    let mut seen = BTreeSet::new();
    for selected in [true, false] {
        for binding in bindings.iter().filter(|b| selection.selects(b) == selected) {
            if !seen.insert((
                binding.mesh,
                binding.primitive,
                binding.material,
                binding.slot,
            )) {
                continue;
            }
            let (triangles, wrap) = triangles(&glb, binding, size).map_err(|err| {
                format!(
                    "Mesh {} primitive {} {}: {err}",
                    binding.mesh, binding.primitive, binding.slot
                )
            })?;
            let mut touches = false;
            for triangle in triangles {
                let flag = if selected { SELECTED } else { SHARED };
                raster(triangle, size, wrap, 0.0, &mut work, |i| {
                    coverage[i] |= flag
                })?;
                if !selected {
                    raster(triangle, size, wrap, FILTER_PAD, &mut work, |i| {
                        touches |= coverage[i] & SELECTED != 0;
                        coverage[i] |= GUARDED;
                    })?;
                }
            }
            if touches {
                blockers.push(Blocker {
                    mesh_index: binding.mesh,
                    primitive_index: binding.primitive,
                    mesh_name: binding.mesh_name.map(str::to_owned),
                    slot: binding.slot.to_owned(),
                    material_index: binding.material,
                    tex_coord: binding.tex_coord,
                });
            }
        }
    }
    let mut report = Report {
        schema_version: 1,
        image_index: selection.image,
        mesh_index: selection.mesh,
        primitive_index: selection.primitive,
        size,
        selected_texels: 0,
        shared_texels: 0,
        filter_guard_texels: 0,
        paintable_texels: 0,
        filter_guard_radius_px: FILTER_PAD,
        blockers,
    };
    let mut allowed = Vec::with_capacity(coverage.len());
    let mut conflicts = source;
    for (flag, pixel) in coverage.into_iter().zip(conflicts.pixels_mut()) {
        let selected = flag & SELECTED != 0;
        let shared = flag & SHARED != 0;
        let guarded = flag & GUARDED != 0;
        let editable = selected && !shared && !guarded;
        report.selected_texels += u64::from(selected);
        report.paintable_texels += u64::from(editable);
        report.shared_texels += u64::from(selected && shared);
        report.filter_guard_texels += u64::from(selected && !shared && guarded);
        allowed.push(if editable { 255 } else { 0 });
        if selected {
            *pixel = Rgba(if editable {
                [43, 175, 145, 255]
            } else if shared {
                [255, 135, 77, 255]
            } else {
                [242, 201, 109, 255]
            });
        } else {
            *pixel = Rgba(pixel.0.map(|channel| channel / 2));
        }
    }
    let mask = GrayImage::from_raw(size[0], size[1], allowed).ok_or("Invalid atlas dimensions")?;
    Ok(Kit {
        atlas,
        mask,
        conflicts,
        report,
    })
}

pub fn export(model: &Path, selection: Selection, out: &Path) -> Result<Report, String> {
    let out = project::get().ensure_not_game(out)?;
    output::check_new(&out)?;
    let kit = build(model, selection)?;
    let parent = out
        .parent()
        .ok_or("The output needs an existing parent folder")?;
    let stage = tempfile::tempdir_in(parent).map_err(|err| err.to_string())?;
    std::fs::write(stage.path().join("atlas.png"), kit.atlas).map_err(|err| err.to_string())?;
    kit.mask
        .save(stage.path().join("mask.png"))
        .map_err(|err| err.to_string())?;
    kit.conflicts
        .save(stage.path().join("coverage.png"))
        .map_err(|err| err.to_string())?;
    let report = serde_json::to_vec_pretty(&kit.report).map_err(|err| err.to_string())?;
    std::fs::write(stage.path().join("uv-mask.json"), report).map_err(|err| err.to_string())?;
    std::fs::create_dir(&out).map_err(|err| format!("{}: {err}", out.display()))?;
    for name in ["atlas.png", "mask.png", "coverage.png", "uv-mask.json"] {
        let file = std::fs::File::open(stage.path().join(name)).map_err(|err| err.to_string())?;
        let bytes = file.metadata().map_err(|err| err.to_string())?.len();
        output::write_new(&out.join(name), file, bytes)?;
    }
    Ok(kit.report)
}

pub(super) fn run(words: &[String]) -> Result<u8, String> {
    if matches!(words, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return Ok(0);
    }
    let args = Args(words.to_vec());
    let [model]: [PathBuf; 1] = args.positionals().try_into().map_err(|_| USAGE)?;
    let selection = Selection::from_args(&args)?;
    let out = args
        .opt("--out-dir")
        .filter(|path| !path.starts_with("--"))
        .ok_or(USAGE)?;
    if words.len() != if selection.primitive.is_some() { 9 } else { 7 } {
        return Err(USAGE.into());
    }
    let report = export(&model, selection, Path::new(out))?;
    println!(
        "{} paintable, {} shared, {} guarded texels in {out}",
        report.paintable_texels, report.shared_texels, report.filter_guard_texels
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_rasterized_texels_across_a_tile_boundary() {
        let triangle = [[7.0, 0.0], [9.0, 0.0], [8.0, 2.0]];
        for (wrap, wanted) in [
            (Wrap::Repeat, vec![0, 7]),
            (Wrap::Mirror, vec![7]),
            (Wrap::Clamp, vec![7]),
        ] {
            let mut hits = BTreeSet::new();
            raster(triangle, [8, 2], [wrap, Wrap::Clamp], 0.0, &mut 100, |i| {
                hits.insert(i);
            })
            .unwrap();
            assert_eq!(hits.into_iter().collect::<Vec<_>>(), wanted);
        }
    }

    #[test]
    fn protects_bilinear_samples_of_collapsed_uvs() {
        let mut hits = BTreeSet::new();
        raster(
            [[2.0, 2.0]; 3],
            [8, 8],
            [Wrap::Clamp; 2],
            FILTER_PAD,
            &mut 100,
            |i| {
                hits.insert(i);
            },
        )
        .unwrap();
        for i in [9, 10, 17, 18] {
            assert!(hits.contains(&i));
        }
        assert!(!hits.contains(&63));
    }
}
