//! Place a PNG patch over a scene, matching chroma and preserving its coverage.
use crate::{output, project, texturecmd::mask, texturepaint, Args};
use image::{
    codecs::png::PngEncoder, DynamicImage, GrayImage, ImageBuffer, ImageDecoder, ImageEncoder, Rgba,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use wb_core::hair::{lab, rgb};

mod prepare;
mod purple;

pub const MAX_DEFRINGE: u32 = 64;
pub const USAGE: &str = "  gaw scene-patch SCENE.png PATCH.png --mask MASK.png --out-dir NEW [--at X,Y] [--strength 0..1]
      Match patch color and blend it inside a grayscale mask, keeping source alpha and unmasked pixels.
      --fit W,H sets the placed size. --defringe 0..64 cleans partially transparent replacement edges.
      --purple-strength 0..1 reduces local purple drift against the source. Default 0.
      --strokes RECIPE.json paints or clones after the blend, inside visible patch coverage.
      purple-drift.png maps remaining drift in placed patch coordinates.
      --source-sample X,Y,W,H and --patch-sample X,Y,W,H pick the same material in each image.
      Use placed-patch-size or scene-size masks. All coordinates are in pixels from the top left.";

pub(crate) type Pixels = ImageBuffer<Rgba<u16>, Vec<u16>>;
pub type Sample = [u32; 4];

pub struct Raster {
    pub pixels: Pixels,
    sixteen_bit: bool,
    profile: Option<Vec<u8>>,
    name: String,
}

impl Raster {
    pub(crate) fn is_sixteen_bit(&self) -> bool {
        self.sixteen_bit
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let mut decoder = mask::open_png(path)?;
        let profile = decoder
            .icc_profile()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let image = DynamicImage::from_decoder(decoder)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            sixteen_bit: mask::is_sixteen_bit(&image),
            pixels: image.into_rgba16(),
            profile,
            name,
        })
    }

    pub(crate) fn native_image(&self, pixels: Pixels) -> DynamicImage {
        let image = DynamicImage::ImageRgba16(pixels);
        if self.sixteen_bit {
            image
        } else {
            DynamicImage::ImageRgba8(image.into_rgba8())
        }
    }

    pub(crate) fn write_verified(&self, png: &Path, image: &DynamicImage) -> Result<Self, String> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(png)
            .map_err(|err| format!("{}: {err}", png.display()))?;
        let mut encoder = PngEncoder::new(file);
        if let Some(profile) = &self.profile {
            encoder
                .set_icc_profile(profile.clone())
                .map_err(|err| err.to_string())?;
        }
        encoder
            .write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                image.color().into(),
            )
            .map_err(|err| err.to_string())?;
        let result = Self::open(png)?;
        let exact = match image {
            DynamicImage::ImageRgba16(expected) => &result.pixels == expected,
            DynamicImage::ImageRgba8(expected) => result
                .pixels
                .as_raw()
                .iter()
                .zip(expected.as_raw())
                .all(|(&pixel, &value)| pixel == u16::from(value) * 257),
            _ => false,
        };
        if !exact
            || result.sixteen_bit != self.sixteen_bit
            || result.profile != self.profile
            || result.pixels.dimensions() != self.pixels.dimensions()
        {
            return Err("Saved PNG failed pixel, profile, or dimensions readback".into());
        }
        Ok(result)
    }
}

pub fn open_mask(path: &Path) -> Result<GrayImage, String> {
    match mask::read_png(path)? {
        DynamicImage::ImageLuma8(mask) => Ok(mask),
        _ => Err(format!(
            "{}: use an 8-bit grayscale PNG mask",
            path.display()
        )),
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct Settings {
    pub at: [u32; 2],
    pub strength: f64,
    pub source_sample: Option<Sample>,
    pub patch_sample: Option<Sample>,
    pub fit: Option<[u32; 2]>,
    pub defringe: u32,
    pub purple_strength: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            at: [0, 0],
            strength: 1.0,
            source_sample: None,
            patch_sample: None,
            fit: None,
            defringe: 0,
            purple_strength: 0.0,
        }
    }
}

pub fn coordinates<const N: usize>(value: &str) -> Result<[u32; N], String> {
    value
        .split(',')
        .map(|field| field.trim().parse::<u32>())
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .and_then(|values| values.try_into().ok())
        .ok_or_else(|| format!("Enter {N} nonnegative pixel values separated by commas"))
}

impl Settings {
    pub fn from_args(args: &Args) -> Result<Self, String> {
        let option = |flag: &str| {
            let value = args.opt(flag).filter(|value| !value.starts_with("--"));
            if value.is_none() && args.flag(flag) {
                Err(format!("{flag} needs a value"))
            } else {
                Ok(value)
            }
        };
        Ok(Self {
            at: option("--at")?
                .map(coordinates)
                .transpose()?
                .unwrap_or([0, 0]),
            strength: option("--strength")?
                .unwrap_or("1")
                .parse()
                .map_err(|_| "Use --strength 0..1")?,
            source_sample: option("--source-sample")?.map(coordinates).transpose()?,
            patch_sample: option("--patch-sample")?.map(coordinates).transpose()?,
            fit: option("--fit")?.map(coordinates).transpose()?,
            defringe: option("--defringe")?
                .unwrap_or("0")
                .parse()
                .map_err(|_| "Use --defringe 0..64 in replacement pixels")?,
            purple_strength: option("--purple-strength")?
                .unwrap_or("0")
                .parse()
                .map_err(|_| "Use --purple-strength 0..1")?,
        })
    }
}

#[derive(Clone, Serialize)]
pub struct Report {
    pub source: String,
    pub replacement: String,
    pub source_size: [u32; 2],
    pub patch_size: [u32; 2],
    pub replacement_size: [u32; 2],
    pub edge_pixels_cleaned: u64,
    pub purple_drift: purple::Drift,
    pub settings: Settings,
    pub source_median_ab: Option<[f64; 2]>,
    pub patch_median_ab: Option<[f64; 2]>,
    pub chroma_shift_ab: [f64; 2],
    pub changed_pixels: u64,
    pub protected_pixels: u64,
    pub changed_outside_mask: u64,
    pub alpha_changes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touchup: Option<TouchupReport>,
}

#[derive(Clone, Serialize)]
pub struct TouchupReport {
    stroke_count: usize,
    changed_pixels: u64,
}

pub struct Preview {
    pub image: DynamicImage,
    pub mask: GrayImage,
    pub purple_map: GrayImage,
    pub report: Report,
    coverage: GrayImage,
}

impl Preview {
    pub fn touchup_inputs(&self, source: &Raster) -> (Raster, GrayImage) {
        let [left, top] = self.report.settings.at;
        let raw = Raster {
            name: source.name.clone(),
            pixels: self.image.to_rgba16(),
            profile: source.profile.clone(),
            sixteen_bit: source.sixteen_bit,
        };
        let mut mask = GrayImage::new(raw.pixels.width(), raw.pixels.height());
        image::imageops::replace(&mut mask, &self.coverage, left.into(), top.into());
        (raw, mask)
    }

    fn with_touchup(&self, source: &Raster, recipe: &texturepaint::Recipe) -> Result<Self, String> {
        recipe.validate(self.report.source_size)?;
        let (base, mask) = self.touchup_inputs(source);
        let pixels = texturepaint::render(&base, &mask, recipe)?.into_rgba16();
        let [left, top] = self.report.settings.at;
        let mut report = self.report.clone();
        let drift = &mut report.purple_drift;
        drift.after_pixels = 0;
        drift.after_feathered_pixels = 0;
        drift.after_bounds = None;
        report.changed_pixels = 0;
        let mut changed_pixels = 0;
        let purple_map = GrayImage::from_fn(self.mask.width(), self.mask.height(), |x, y| {
            let (sx, sy) = (left + x, top + y);
            let original = source.pixels.get_pixel(sx, sy);
            let painted = pixels.get_pixel(sx, sy);
            report.changed_pixels += u64::from(original != painted);
            changed_pixels += u64::from(painted != base.pixels.get_pixel(sx, sy));
            let coverage = self.coverage.get_pixel(x, y)[0];
            if coverage == 0 {
                return image::Luma([0]);
            }
            drift.measure_after(lab_pixel(original), painted, [sx, sy], coverage < 255)
        });
        report.touchup = Some(TouchupReport {
            stroke_count: recipe.strokes.len(),
            changed_pixels,
        });
        Ok(Self {
            image: source.native_image(pixels),
            mask: self.mask.clone(),
            purple_map,
            report,
            coverage: self.coverage.clone(),
        })
    }
}

pub fn touchup_recipe(args: &Args) -> Result<Option<texturepaint::Recipe>, String> {
    match args.opt("--strokes").filter(|argument| !argument.starts_with("--")) {
        Some(path) => texturepaint::Recipe::open(Path::new(path)).map(Some),
        None if args.flag("--strokes") => Err("Use --strokes with a scene-size stroke recipe".into()),
        None => Ok(None),
    }
}

fn inside([x, y, w, h]: Sample, (width, height): (u32, u32)) -> bool {
    w > 0
        && h > 0
        && x.checked_add(w).is_some_and(|end| end <= width)
        && y.checked_add(h).is_some_and(|end| end <= height)
}

pub fn validate_placement(
    at: [u32; 2],
    (width, height): (u32, u32),
    scene: (u32, u32),
) -> Result<(), String> {
    if inside([at[0], at[1], width, height], scene) {
        Ok(())
    } else {
        Err("Place the entire patch inside the source canvas with a positive size".into())
    }
}

pub fn placed_mask(
    mask: &GrayImage,
    scene: (u32, u32),
    at: [u32; 2],
    target: (u32, u32),
) -> Result<GrayImage, String> {
    if mask.dimensions() == target {
        Ok(mask.clone())
    } else if mask.dimensions() == scene {
        validate_placement(at, target, scene)?;
        Ok(image::imageops::crop_imm(mask, at[0], at[1], target.0, target.1).to_image())
    } else {
        Err("Mask dimensions must match the placed patch or the source canvas".into())
    }
}

fn chroma(options: impl Iterator<Item = [f64; 3]>) -> Option<[f64; 2]> {
    let (mut a, mut b): (Vec<_>, Vec<_>) = options.map(|[_, a, b]| (a, b)).unzip();
    let mid = a.len() / 2;
    if a.is_empty() {
        return None;
    }
    Some([
        *a.select_nth_unstable_by(mid, f64::total_cmp).1,
        *b.select_nth_unstable_by(mid, f64::total_cmp).1,
    ])
}

fn lab_pixel(pixel: &Rgba<u16>) -> [f64; 3] {
    lab(std::array::from_fn(|i| f64::from(pixel[i]) / 257.0))
}

fn sample(image: &Pixels, rect: Sample) -> Result<[f64; 2], String> {
    if !inside(rect, image.dimensions()) {
        return Err("A color sample is outside its image or has zero size".into());
    }
    let [left, top, width, height] = rect;
    let points = || {
        (top..top + height)
            .flat_map(move |y| (left..left + width).map(move |x| image.get_pixel(x, y)))
            .filter(|pixel| pixel[3] == u16::MAX)
    };
    chroma(
        points()
            .step_by(points().count().div_ceil(8192).max(1))
            .map(lab_pixel),
    )
    .ok_or_else(|| "Choose a color sample with opaque pixels".into())
}

fn matched_samples(
    source: &Pixels,
    patch: &Pixels,
    mask: &GrayImage,
    at: [u32; 2],
) -> Result<[[f64; 2]; 2], String> {
    let points = || {
        mask.enumerate_pixels().filter_map(|(x, y, weight)| {
            let old = source.get_pixel(x + at[0], y + at[1]);
            let new = patch.get_pixel(x, y);
            (weight[0] >= 128 && old[3] == u16::MAX && new[3] == u16::MAX).then_some([old, new])
        })
    };
    let count = points().count();
    if count == 0 {
        return Err("Choose opaque color samples, or set color matching to zero".into());
    }
    let stride = count.div_ceil(8192);
    Ok(std::array::from_fn(|index| {
        chroma(points().step_by(stride).map(|pair| lab_pixel(pair[index]))).unwrap()
    }))
}

fn linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(c: f64) -> f64 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn composite(base: Rgba<u16>, paint: [f64; 3], alpha: f64, sixteen_bit: bool) -> Rgba<u16> {
    let mut result = base;
    let levels = if sixteen_bit { 65535.0 } else { 255.0 };
    for i in 0..3 {
        let color = if alpha == 1.0 {
            paint[i]
        } else {
            let base = linear(f64::from(base[i]) / 65535.0);
            srgb(base + alpha * (linear(paint[i]) - base))
        };
        let value = (color.clamp(0.0, 1.0) * levels).round() as u16;
        result[i] = if sixteen_bit { value } else { value * 257 };
    }
    result
}

pub fn render(
    source: &Raster,
    patch: &Raster,
    mask: &GrayImage,
    settings: Settings,
) -> Result<Preview, String> {
    let [left, top] = settings.at;
    let (raw_width, raw_height) = patch.pixels.dimensions();
    let [width, height] = settings.fit.unwrap_or([raw_width, raw_height]);
    validate_placement(settings.at, (width, height), source.pixels.dimensions())?;
    if !(0.0..=1.0).contains(&settings.strength) {
        return Err("Color match strength must be between 0 and 1".into());
    }
    if !(0.0..=1.0).contains(&settings.purple_strength) {
        return Err("Purple correction strength must be between 0 and 1".into());
    }
    if settings.defringe > MAX_DEFRINGE {
        return Err(format!(
            "Defringe radius must be between 0 and {MAX_DEFRINGE} pixels"
        ));
    }
    let mask = placed_mask(
        mask,
        source.pixels.dimensions(),
        settings.at,
        (width, height),
    )?;
    let (prepared, edge_pixels_cleaned) =
        prepare::patch(&patch.pixels, (width, height), settings.defringe);
    let samples = match (settings.source_sample, settings.patch_sample) {
        (Some(a), Some(b)) => Some([sample(&source.pixels, a)?, sample(&patch.pixels, b)?]),
        (None, None) if settings.strength == 0.0 => None,
        (None, None) => Some(matched_samples(
            &source.pixels,
            &prepared,
            &mask,
            settings.at,
        )?),
        _ => return Err("Set both color samples or leave both blank".into()),
    };
    let shift = samples.map_or([0.0; 2], |[source, patch]| {
        std::array::from_fn(|i| (source[i] - patch[i]) * settings.strength)
    });
    let mut pixels = source.pixels.clone();
    let mut active = 0;
    let mut changed = 0;
    let mut purple_map = GrayImage::new(width, height);
    let mut coverage = GrayImage::new(width, height);
    let mut purple_drift = purple::Drift::default();
    for (x, y, weight) in mask.enumerate_pixels() {
        let old = pixels.get_pixel_mut(left + x, top + y);
        let new = prepared.get_pixel(x, y);
        if weight[0] == 0 || old[3] == 0 || new[3] == 0 {
            continue;
        }
        let alpha = (f64::from(weight[0]) / 255.0) * (f64::from(new[3]) / 65535.0);
        // Round down so a stroke never receives more opacity than the patch.
        let brush_weight = (u32::from(weight[0]) * u32::from(new[3])) / u32::from(u16::MAX);
        coverage.put_pixel(x, y, image::Luma([brush_weight as u8]));
        let raw = std::array::from_fn(|i| f64::from(new[i]) / 65535.0);
        let paint = if shift == [0.0; 2] {
            raw
        } else {
            let [l, a, b] = lab_pixel(new);
            rgb([l, a + shift[0], b + shift[1]]).map(|c| c / 255.0)
        };
        let base = *old;
        let base_lab = lab_pixel(&base);
        let before = composite(base, raw, alpha, source.sixteen_bit);
        let matched = if shift == [0.0; 2] {
            before
        } else {
            composite(base, paint, alpha, source.sixteen_bit)
        };
        *old = matched;
        if settings.purple_strength > 0.0 {
            let matched_lab = lab_pixel(&matched);
            if let Some([a, b]) = purple::excess(matched_lab, base_lab) {
                let gain = settings.purple_strength;
                let color = rgb([
                    matched_lab[0],
                    matched_lab[1] - a * gain,
                    matched_lab[2] + b * gain,
                ]);
                // The measured color already includes mask and replacement coverage.
                *old = composite(matched, color.map(|c| c / 255.0), 1.0, source.sixteen_bit);
                purple_drift.locally_corrected_pixels += u64::from(*old != matched);
            }
        }
        purple_map.put_pixel(
            x,
            y,
            purple_drift.measure(base_lab, &before, old, [left + x, top + y], alpha < 1.0),
        );
        active += 1;
        changed += u64::from(*old != base);
    }
    if active == 0 {
        return Err("The mask selects no visible source and patch pixels".into());
    }
    let report = Report {
        source: source.name.clone(),
        replacement: patch.name.clone(),
        source_size: [source.pixels.width(), source.pixels.height()],
        patch_size: [width, height],
        replacement_size: [raw_width, raw_height],
        edge_pixels_cleaned,
        purple_drift,
        settings,
        source_median_ab: samples.map(|pair| pair[0]),
        patch_median_ab: samples.map(|pair| pair[1]),
        chroma_shift_ab: shift,
        changed_pixels: changed,
        protected_pixels: u64::from(source.pixels.width()) * u64::from(source.pixels.height())
            - active,
        changed_outside_mask: 0,
        alpha_changes: 0,
        touchup: None,
    };
    let image = source.native_image(pixels);
    Ok(Preview {
        image,
        mask,
        purple_map,
        report,
        coverage,
    })
}

pub fn save(
    out: &Path,
    source: &Raster,
    preview: &Preview,
    recipe: Option<&texturepaint::Recipe>,
) -> Result<u64, String> {
    let out = project::get().ensure_not_game(out)?;
    output::check_new(&out)?;
    let painted = recipe
        .map(|recipe| preview.with_touchup(source, recipe))
        .transpose()?;
    let preview = painted.as_ref().unwrap_or(preview);
    let parent = out
        .parent()
        .ok_or("Choose an output with an existing parent folder")?;
    let staged = tempfile::tempdir_in(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let png = staged.path().join("scene.png");
    let result = source.write_verified(&png, &preview.image)?;
    let [left, top] = preview.report.settings.at;
    for (x, y, before) in source.pixels.enumerate_pixels() {
        let after = result.pixels.get_pixel(x, y);
        if after == before {
            continue;
        }
        let allowed = x
            .checked_sub(left)
            .zip(y.checked_sub(top))
            .and_then(|(x, y)| preview.mask.get_pixel_checked(x, y));
        if before[3] != after[3] || before[3] == 0 || allowed.is_none_or(|p| p[0] == 0) {
            return Err(format!("Scene export changed a protected pixel at {x},{y}"));
        }
    }
    preview
        .mask
        .save(staged.path().join("mask.png"))
        .map_err(|e| e.to_string())?;
    preview
        .purple_map
        .save(staged.path().join("purple-drift.png"))
        .map_err(|e| e.to_string())?;
    let mut report = serde_json::to_value(&preview.report).map_err(|e| e.to_string())?;
    report["readback_verified"] = true.into();
    std::fs::write(
        staged.path().join("scene-patch.json"),
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut files = vec!["scene.png", "mask.png", "purple-drift.png", "scene-patch.json"];
    if let Some(recipe) = recipe {
        let json = serde_json::to_vec_pretty(recipe).map_err(|e| e.to_string())?;
        std::fs::write(staged.path().join("strokes.json"), json).map_err(|e| e.to_string())?;
        files.push("strokes.json");
    }
    std::fs::create_dir(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    for name in files {
        let file = std::fs::File::open(staged.path().join(name)).map_err(|e| e.to_string())?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        output::write_new(&out.join(name), file, length)?;
    }
    Ok(preview.report.changed_pixels)
}

pub fn run(args: &Args) -> Result<(), String> {
    if args.flag("--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let [source, patch]: [PathBuf; 2] = args.positionals().try_into().map_err(|_| USAGE)?;
    let source = Raster::open(&source)?;
    let patch = Raster::open(&patch)?;
    let mask = open_mask(Path::new(
        args.opt("--mask")
            .ok_or("Select a grayscale mask with --mask")?,
    ))?;
    let out = Path::new(
        args.opt("--out-dir")
            .ok_or("Use --out-dir with a new folder")?,
    );
    let preview = render(&source, &patch, &mask, Settings::from_args(args)?)?;
    let recipe = touchup_recipe(args)?;
    let changed = save(out, &source, &preview, recipe.as_ref())?;
    println!("Wrote {changed} changed pixels to {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(w: u32, h: u32, rgba: [u16; 4], sixteen_bit: bool) -> Raster {
        Raster {
            pixels: Pixels::from_pixel(w, h, Rgba(rgba)),
            sixteen_bit,
            profile: None,
            name: String::new(),
        }
    }

    #[test]
    fn color_samples_restore_chroma_without_repainting_outside_the_crop() {
        let mut source = filled(4, 3, [32003, 25001, 17401, 65535], true);
        source
            .pixels
            .put_pixel(2, 1, Rgba([32003, 25001, 17401, 34001]));
        let patch = filled(2, 1, [46003, 20101, 38601, 65535], true);
        let mut mask = GrayImage::new(4, 3);
        mask.put_pixel(2, 1, image::Luma([255]));
        let settings = Settings {
            at: [1, 1],
            source_sample: Some([0, 0, 1, 1]),
            patch_sample: Some([0, 0, 1, 1]),
            ..Settings::default()
        };
        let preview = render(&source, &patch, &mask, settings).unwrap();
        let saved = preview.image.as_rgba16().unwrap();
        for (x, y, pixel) in source.pixels.enumerate_pixels() {
            if (x, y) != (2, 1) {
                assert_eq!(saved.get_pixel(x, y), pixel);
            }
        }
        assert_eq!(saved.get_pixel(2, 1)[3], 34001);
        let expected = lab_pixel(source.pixels.get_pixel(0, 0));
        let original = lab_pixel(patch.pixels.get_pixel(0, 0));
        let corrected = lab_pixel(saved.get_pixel(2, 1));
        assert!((expected[1] - corrected[1]).hypot(expected[2] - corrected[2]) < 0.08);
        assert!((corrected[0] - original[0]).abs() < 0.025);
        assert_eq!(preview.report.changed_pixels, 1);
        assert_eq!(preview.report.protected_pixels, 11);
    }

    #[test]
    fn partial_mask_blends_in_linear_light_and_ignores_hidden_patch_color() {
        let source = filled(2, 1, [0, 0, 0, 65535], false);
        let mut patch = filled(2, 1, [65535, 65535, 65535, 65535], false);
        patch.pixels.put_pixel(1, 0, Rgba([65535, 0, 65535, 0]));
        let mask = GrayImage::from_raw(2, 1, vec![128, 255]).unwrap();
        let settings = Settings {
            strength: 0.0,
            ..Settings::default()
        };
        let preview = render(&source, &patch, &mask, settings).unwrap();
        let saved = preview.image.as_rgba8().unwrap();
        assert_eq!(saved.get_pixel(0, 0).0, [188, 188, 188, 255]);
        assert_eq!(saved.get_pixel(1, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn local_correction_keeps_existing_purple_new_green_and_protected_pixels() {
        let rgba = |r, g, b, a| Rgba([r, g, b, a].map(|value: u8| u16::from(value) * 257));
        let stone = rgba(132, 98, 67, 255);
        let purple = rgba(175, 76, 145, 255);
        let green = rgba(50, 132, 60, 255);
        let mut source = filled(4, 1, stone.0, false);
        source.pixels.put_pixel(2, 0, purple);
        source.pixels.get_pixel_mut(0, 0)[3] = 147 * 257;
        let mut patch = filled(4, 1, purple.0, false);
        patch.pixels.put_pixel(1, 0, green);
        let mask = GrayImage::from_raw(4, 1, vec![255, 255, 255, 0]).unwrap();
        let settings = Settings {
            strength: 0.0,
            purple_strength: 1.0,
            ..Settings::default()
        };
        let preview = render(&source, &patch, &mask, settings).unwrap();
        let result = preview.image.into_rgba16();
        assert_eq!(result.get_pixel(0, 0)[3], 147 * 257);
        assert_eq!(result.get_pixel(1, 0), &green);
        assert_eq!(result.get_pixel(2, 0), &purple);
        assert_eq!(result.get_pixel(3, 0), &stone);
        assert_eq!(preview.purple_map.into_raw(), [0, 0, 0, 0]);
        assert!((lab_pixel(result.get_pixel(0, 0))[0] - lab_pixel(&purple)[0]).abs() < 0.5);
    }
}
