use crate::{output, scenepatch, texturecmd::mask};
use image::{DynamicImage, GrayImage};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

pub const USAGE: &str = "  gaw textures paint SOURCE.png STROKES.json --mask MASK.png --out-dir NEW
      Replay masked paint and clone strokes in atlas pixel coordinates and verify protected pixels.";
pub const MAX_RADIUS: f32 = 512.0;
const MAX_RECIPE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PIXEL_VISITS: u64 = 128_000_000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Brush {
    Paint { color: [u8; 3] },
    Clone { offset: [i32; 2] },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    pub opacity: f32,
    pub brush: Brush,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    schema_version: u32,
    pub size: [u32; 2],
    pub strokes: Vec<Stroke>,
}

impl Recipe {
    pub fn new(size: [u32; 2]) -> Self {
        Self {
            schema_version: 1,
            size,
            strokes: Vec::new(),
        }
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_RECIPE_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|err| format!("{}: {err}", path.display()))?;
        if bytes.len() as u64 > MAX_RECIPE_BYTES {
            return Err("Stroke recipe must be at most 8 MiB".into());
        }
        serde_json::from_slice(&bytes).map_err(|err| format!("{}: {err}", path.display()))
    }

    pub fn validate(&self, size: [u32; 2]) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("Use stroke recipe schema_version 1".into());
        }
        if self.size != size {
            return Err("Stroke recipe size must match the source atlas".into());
        }
        for (i, stroke) in self.strokes.iter().enumerate() {
            if !(0.5..=MAX_RADIUS).contains(&stroke.radius)
                || !(0.0..=1.0).contains(&stroke.opacity)
                || stroke.points.is_empty()
                || stroke.points.iter().any(|point| {
                    !(0.0..=size[0] as f32).contains(&point[0])
                        || !(0.0..=size[1] as f32).contains(&point[1])
                })
            {
                return Err(format!(
                    "Stroke {} needs in-bounds points, a radius of 0.5–512 px, and opacity of 0–1",
                    i + 1
                ));
            }
        }
        Ok(())
    }
}

struct Coverage {
    left: u32,
    top: u32,
    width: u32,
    values: Vec<f32>,
}

fn span(a: f32, b: f32, radius: f32, end: u32) -> std::ops::Range<u32> {
    ((a.min(b) - radius).floor() as u32)..((a.max(b) + radius).ceil() as u32).min(end)
}

impl Coverage {
    fn new(stroke: &Stroke, (width, height): (u32, u32)) -> Self {
        let first = stroke.points[0];
        let (low, high) = stroke.points.iter().fold((first, first), |(low, high), p| {
            (
                [low[0].min(p[0]), low[1].min(p[1])],
                [high[0].max(p[0]), high[1].max(p[1])],
            )
        });
        let x = span(low[0], high[0], stroke.radius, width);
        let y = span(low[1], high[1], stroke.radius, height);
        Self {
            left: x.start,
            top: y.start,
            width: x.end - x.start,
            values: vec![0.0; (x.end - x.start) as usize * (y.end - y.start) as usize],
        }
    }

    fn segment(
        &mut self,
        a: [f32; 2],
        b: [f32; 2],
        radius: f32,
        mask: &GrayImage,
        remaining: &mut u64,
    ) -> Result<(), String> {
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let length_sq = dx * dx + dy * dy;
        let x_range = span(a[0], b[0], radius, mask.width());
        let y_range = span(a[1], b[1], radius, mask.height());
        let visits = (x_range.len() as u64) * (y_range.len() as u64);
        *remaining = remaining.checked_sub(visits)
            .ok_or("Stroke recipe is too large to render in one pass. Export and continue in another pass.")?;
        for y in y_range {
            for x in x_range.clone() {
                if mask.get_pixel(x, y)[0] == 0 {
                    continue;
                }
                let px = x as f32 + 0.5 - a[0];
                let py = y as f32 + 0.5 - a[1];
                let t = if length_sq == 0.0 {
                    0.0
                } else {
                    ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0)
                };
                let weight = wb_core::edit::falloff((px - t * dx).hypot(py - t * dy), radius);
                let index =
                    (y - self.top) as usize * self.width as usize + (x - self.left) as usize;
                self.values[index] = self.values[index].max(weight);
            }
        }
        Ok(())
    }
}

fn apply(
    pixels: &mut scenepatch::Pixels,
    mask: &GrayImage,
    stroke: &Stroke,
    sixteen_bit: bool,
    remaining: &mut u64,
) -> Result<(), String> {
    if stroke.opacity == 0.0 {
        return Ok(());
    }
    let mut coverage = Coverage::new(stroke, pixels.dimensions());
    let radius = stroke.radius;
    if stroke.points.len() == 1 {
        coverage.segment(stroke.points[0], stroke.points[0], radius, mask, remaining)?;
    }
    for pair in stroke.points.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        // Divide long diagonals to avoid scanning their entire bounding rectangle.
        let count = (dx.hypot(dy) / radius.max(16.0)).ceil().max(1.0) as u32;
        let mut start = a;
        for i in 1..=count {
            let fraction = i as f32 / count as f32;
            let end = if i == count {
                b
            } else {
                [a[0] + dx * fraction, a[1] + dy * fraction]
            };
            coverage.segment(start, end, radius, mask, remaining)?;
            start = end;
        }
    }
    let clone = matches!(stroke.brush, Brush::Clone { .. }).then(|| pixels.clone());
    let quantum = if sixteen_bit { 1.0 } else { 257.0 };
    for (index, weight) in coverage
        .values
        .into_iter()
        .enumerate()
        .filter(|(_, weight)| *weight > 0.0)
    {
        let x = index as u32 % coverage.width + coverage.left;
        let y = index as u32 / coverage.width + coverage.top;
        let pixel = pixels.get_pixel_mut(x, y);
        if pixel[3] == 0 {
            continue;
        }
        let color: [u16; 3] = match stroke.brush {
            Brush::Paint { color } => color.map(|c| u16::from(c) * 257),
            Brush::Clone { offset } => {
                let Some((sx, sy)) = x
                    .checked_add_signed(offset[0])
                    .zip(y.checked_add_signed(offset[1]))
                else {
                    continue;
                };
                let Some(sample) = clone
                    .as_ref()
                    .and_then(|sheet| sheet.get_pixel_checked(sx, sy))
                else {
                    continue;
                };
                if sample[3] == 0 {
                    continue;
                }
                [sample[0], sample[1], sample[2]]
            }
        };
        let opacity = weight * stroke.opacity * (f32::from(mask.get_pixel(x, y)[0]) / 255.0);
        for i in 0..3 {
            let channel =
                f32::from(pixel[i]) + (f32::from(color[i]) - f32::from(pixel[i])) * opacity;
            pixel[i] = ((channel / quantum).round() * quantum) as u16;
        }
    }
    Ok(())
}

pub fn render(
    source: &scenepatch::Raster,
    mask: &GrayImage,
    recipe: &Recipe,
) -> Result<DynamicImage, String> {
    let (w, h) = source.pixels.dimensions();
    if mask.dimensions() != (w, h) {
        return Err("Mask dimensions must match the source atlas".into());
    }
    recipe.validate([w, h])?;
    let mut pixels = source.pixels.clone();
    let mut remaining = MAX_PIXEL_VISITS;
    for stroke in &recipe.strokes {
        apply(
            &mut pixels,
            mask,
            stroke,
            source.is_sixteen_bit(),
            &mut remaining,
        )?;
    }
    Ok(source.native_image(pixels))
}

pub fn save(
    out: &Path,
    source: &scenepatch::Raster,
    mask: &GrayImage,
    recipe: &Recipe,
    image: &DynamicImage,
) -> Result<u64, String> {
    let out = crate::project::get().ensure_not_game(out)?;
    output::check_new(&out)?;
    let parent = out
        .parent()
        .ok_or("Choose a new folder in an existing directory")?;
    let stage =
        tempfile::tempdir_in(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    let painted = source.write_verified(&stage.path().join("painted.png"), image)?;
    let check = mask::verify_preserved(source.pixels.as_raw(), painted.pixels.as_raw(), mask)?;
    mask.save(stage.path().join("mask.png"))
        .map_err(|err| err.to_string())?;
    let report = serde_json::json!({
        "schema_version": 1,
        "readback_verified": true,
        "stroke_count": recipe.strokes.len(),
        "mask_check": check,
    });
    for (name, bytes) in [
        ("strokes.json", serde_json::to_vec_pretty(recipe)),
        ("texture-paint.json", serde_json::to_vec_pretty(&report)),
    ] {
        std::fs::write(
            stage.path().join(name),
            bytes.map_err(|err| err.to_string())?,
        )
        .map_err(|err| err.to_string())?;
    }
    std::fs::create_dir(&out).map_err(|err| format!("{}: {err}", out.display()))?;
    for name in [
        "painted.png",
        "mask.png",
        "strokes.json",
        "texture-paint.json",
    ] {
        let file = std::fs::File::open(stage.path().join(name)).map_err(|err| err.to_string())?;
        let length = file.metadata().map_err(|err| err.to_string())?.len();
        output::write_new(&out.join(name), file, length)?;
    }
    Ok(check.changed_inside_mask)
}

pub fn run(words: &[String]) -> Result<u8, String> {
    if matches!(words, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return Ok(0);
    }
    let args = crate::Args(words.to_vec());
    let [source, recipe]: [std::path::PathBuf; 2] =
        args.positionals().try_into().map_err(|_| USAGE)?;
    if args.0.len() != 6 {
        return Err(USAGE.into());
    }
    let mask = args
        .opt("--mask")
        .filter(|p| !p.starts_with("--"))
        .ok_or(USAGE)?;
    let out = args
        .opt("--out-dir")
        .filter(|p| !p.starts_with("--"))
        .ok_or(USAGE)?;
    let source = scenepatch::Raster::open(&source)?;
    let mask = scenepatch::open_mask(Path::new(mask))?;
    let recipe = Recipe::open(&recipe)?;
    let image = render(&source, &mask, &recipe)?;
    let changed = save(Path::new(out), &source, &mask, &recipe, &image)?;
    println!("Painted {changed} pixels. Verified export in {out}");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn paint_and_clone_respect_soft_mask_and_keep_sixteen_bit_alpha() {
        let source = Rgba([12001, 20002, 30003, 40504]);
        let hidden = Rgba([1001, 2002, 3003, 0]);
        let mut pixels = scenepatch::Pixels::from_pixel(5, 1, source);
        pixels.put_pixel(4, 0, hidden);
        let mask = GrayImage::from_raw(5, 1, vec![255, 128, 0, 255, 255]).unwrap();
        let stroke = Stroke {
            points: vec![[0.5, 0.5], [2.5, 0.5]],
            radius: 0.5,
            opacity: 1.0,
            brush: Brush::Paint {
                color: [128, 0, 255],
            },
        };
        let mut remaining = MAX_PIXEL_VISITS;
        apply(&mut pixels, &mask, &stroke, true, &mut remaining).unwrap();
        assert_eq!(*pixels.get_pixel(0, 0), Rgba([32896, 0, 65535, 40504]));
        assert_eq!(*pixels.get_pixel(1, 0), Rgba([22489, 9962, 47839, 40504]));
        assert_eq!(*pixels.get_pixel(2, 0), source);
        let clone = Stroke {
            points: vec![[3.5, 0.5], [4.5, 0.5]],
            radius: 0.5,
            opacity: 1.0,
            brush: Brush::Clone { offset: [-3, 0] },
        };
        apply(&mut pixels, &mask, &clone, true, &mut remaining).unwrap();
        assert_eq!(*pixels.get_pixel(3, 0), *pixels.get_pixel(0, 0));
        assert_eq!(*pixels.get_pixel(4, 0), hidden);
    }

    #[test]
    fn a_long_stroke_has_no_gaps_or_accumulation_from_repeated_points() {
        let mut clean = scenepatch::Pixels::from_pixel(73, 1, Rgba([0, 0, 0, 65535]));
        let mask = GrayImage::from_pixel(73, 1, image::Luma([255]));
        let stroke = Stroke {
            points: vec![[0.5, 0.5], [72.5, 0.5], [0.5, 0.5]],
            radius: 0.5,
            opacity: 0.5,
            brush: Brush::Paint { color: [255, 0, 0] },
        };
        apply(&mut clean, &mask, &stroke, false, &mut 5000).unwrap();
        assert!(clean.pixels().all(|p| *p == Rgba([32896, 0, 0, 65535])));
    }
}
