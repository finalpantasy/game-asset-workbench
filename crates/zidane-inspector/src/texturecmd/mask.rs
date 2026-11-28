use image::codecs::png::PngDecoder;
use image::{ColorType, DynamicImage, GrayImage, Limits};
use serde::Serialize;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::{Path, PathBuf};

const USAGE: &str =
    "gaw textures check BEFORE.png AFTER.png --mask MASK.png [--allow-alpha] [--require-change] [--json]";

#[derive(Default, Serialize)]
pub(crate) struct Region {
    pub pixels: u64,
    pub bbox: Option<[u32; 4]>,
}

impl Region {
    fn add(&mut self, x: u32, y: u32) {
        self.pixels += 1;
        self.bbox = Some(match self.bbox {
            None => [x, y, x + 1, y + 1],
            Some([left, top, right, bottom]) => {
                [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
            }
        });
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Report {
    pub dimensions: [u32; 2],
    pub changed_inside_mask: u64,
    pub changed_outside_mask: Region,
    pub alpha_changes: Region,
    pub violations: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MaskCheck {
    pub path: PathBuf,
    pub allow_alpha: bool,
    pub require_change: bool,
}

fn static_png<R: BufRead + Seek>(input: R, label: &str) -> Result<PngDecoder<R>, String> {
    let decoder = PngDecoder::with_limits(input, Limits::default())
        .map_err(|error| format!("{label}: {error}"))?;
    if decoder
        .is_apng()
        .map_err(|error| format!("{label}: {error}"))?
    {
        return Err(format!(
            "{label}: expected a static PNG, found an animation"
        ));
    }
    Ok(decoder)
}

fn decode_png(input: impl BufRead + Seek, label: &str) -> Result<DynamicImage, String> {
    DynamicImage::from_decoder(static_png(input, label)?).map_err(|error| format!("{label}: {error}"))
}

pub(crate) fn open_png(path: &Path) -> Result<PngDecoder<BufReader<File>>, String> {
    let input = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    static_png(BufReader::new(input), &path.display().to_string())
}

pub(crate) fn read_png(path: &Path) -> Result<DynamicImage, String> {
    DynamicImage::from_decoder(open_png(path)?).map_err(|error| format!("{}: {error}", path.display()))
}

pub(super) fn read_embedded_png(bytes: &[u8]) -> Result<DynamicImage, String> {
    decode_png(Cursor::new(bytes), "Embedded atlas")
}

pub(crate) fn is_sixteen_bit(image: &DynamicImage) -> bool {
    matches!(
        image.color(),
        ColorType::L16 | ColorType::La16 | ColorType::Rgb16 | ColorType::Rgba16
    )
}

fn measure<T: PartialEq>(before: &[T], after: &[T], mask: &GrayImage) -> Report {
    let mut report = Report {
        dimensions: [mask.width(), mask.height()],
        ..Report::default()
    };
    for (((x, y, allowed), old), new) in mask
        .enumerate_pixels()
        .zip(before.chunks_exact(4))
        .zip(after.chunks_exact(4))
    {
        if old == new {
            continue;
        }
        if allowed[0] != 0 {
            report.changed_inside_mask += 1;
        } else {
            report.changed_outside_mask.add(x, y);
        }
        if old[3] != new[3] {
            report.alpha_changes.add(x, y);
        }
    }
    report
}

pub(crate) fn verify_preserved(before: &[u16], after: &[u16], mask: &GrayImage) -> Result<Report, String> {
    let report = measure(before, after, mask);
    if report.changed_outside_mask.pixels > 0 || report.alpha_changes.pixels > 0 {
        return Err("Paint export changed protected pixels or alpha".into());
    }
    Ok(report)
}

impl MaskCheck {
    pub(crate) fn compare_embedded(&self, before: &[u8], after: &[u8]) -> Result<Report, String> {
        self.compare(
            decode_png(Cursor::new(before), "Original texture")?,
            decode_png(Cursor::new(after), "Painted PNG")?,
        )
    }

    fn compare(&self, before: DynamicImage, after: DynamicImage) -> Result<Report, String> {
        let mask = read_png(&self.path)?;
        let mask = mask.as_luma8().ok_or_else(|| {
            format!(
                "{}: expected an 8-bit grayscale PNG mask",
                self.path.display()
            )
        })?;
        for (label, image) in [("Original texture", &before), ("Painted PNG", &after)] {
            if (image.width(), image.height()) != mask.dimensions() {
                return Err(format!(
                    "{label}: dimensions {}×{} do not match mask dimensions {}×{}",
                    image.width(),
                    image.height(),
                    mask.width(),
                    mask.height()
                ));
            }
        }
        let mut report = if is_sixteen_bit(&before) || is_sixteen_bit(&after) {
            measure(
                before.into_rgba16().as_raw(),
                after.into_rgba16().as_raw(),
                mask,
            )
        } else {
            measure(
                before.into_rgba8().as_raw(),
                after.into_rgba8().as_raw(),
                mask,
            )
        };
        if report.changed_outside_mask.pixels > 0 {
            report.violations.push("outside_mask");
        }
        if !self.allow_alpha && report.alpha_changes.pixels > 0 {
            report.violations.push("alpha");
        }
        if self.require_change
            && report.changed_inside_mask == 0
            && report.changed_outside_mask.pixels == 0
        {
            report.violations.push("no_change");
        }
        Ok(report)
    }
}

pub(super) fn run(words: &[String]) -> Result<u8, String> {
    if matches!(words, [word] if word == "--help" || word == "-h") {
        println!("{USAGE}");
        return Ok(0);
    }
    let mut inputs = Vec::new();
    let mut mask_path = None;
    let (mut allow_alpha, mut require_change, mut as_json) = (false, false, false);
    let mut words = words.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--allow-alpha" if !allow_alpha => allow_alpha = true,
            "--require-change" if !require_change => require_change = true,
            "--json" if !as_json => as_json = true,
            "--mask" if mask_path.is_none() => {
                mask_path = Some(
                    words
                        .next()
                        .filter(|path| !path.starts_with("--"))
                        .ok_or("--mask requires a PNG path")?,
                );
            }
            _ if word.starts_with("--") => {
                return Err(format!("unknown or repeated option {word}"))
            }
            _ => inputs.push(word),
        }
    }
    let ([before_path, after_path], Some(mask_path)) = (inputs.as_slice(), mask_path) else {
        return Err(USAGE.into());
    };
    let check = MaskCheck {
        path: PathBuf::from(mask_path),
        allow_alpha,
        require_change,
    };
    let report = check.compare(
        read_png(Path::new(before_path))?,
        read_png(Path::new(after_path))?,
    )?;
    if as_json {
        let json = serde_json::to_string(&report).map_err(|error| error.to_string())?;
        println!("{json}");
    } else {
        println!(
            "{} changed pixels inside the mask, {} outside, {} with alpha changes",
            report.changed_inside_mask,
            report.changed_outside_mask.pixels,
            report.alpha_changes.pixels
        );
        for (label, region) in [
            ("Outside mask", &report.changed_outside_mask),
            ("Alpha changes", &report.alpha_changes),
        ] {
            if let Some([left, top, right, bottom]) = region.bbox {
                println!("{label}: x {left}..{right}, y {top}..{bottom}");
            }
        }
        if !report.violations.is_empty() {
            println!("Violations: {}", report.violations.join(", "));
        }
    }
    Ok(if report.violations.is_empty() { 0 } else { 2 })
}
