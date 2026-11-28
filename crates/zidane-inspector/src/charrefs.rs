use crate::Args;
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use wb_core::terrain::draw::Canvas;

pub const USAGE: &str =
    "  gaw character-references FRONT.png SIDE.png --landmarks POINTS.json --out-dir NEW
      Aligns front and side orthographic references at a shared ground origin and scale.
      Writes aligned PNGs, a reference sheet, the landmarks, and a JSON measurement report.";

pub type Point = [f64; 2];
const PIXELS: u32 = 768;
const MARGIN: f64 = 18.0;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Anchors {
    pub crown: Point,
    pub ground: Point,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub name: String,
    pub front: [Point; 2],
    pub side: [Point; 2],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub height: f64,
    pub tolerance_percent: f64,
    pub front: Anchors,
    pub side: Anchors,
    pub sections: Vec<Section>,
}

#[derive(Clone, Copy, Serialize)]
struct View {
    image_size: [u32; 2],
    origin_px: Point,
    units_per_pixel: f64,
}

impl View {
    fn new(image_size: [u32; 2], marks: Anchors, height: f64, label: &str) -> Result<Self, String> {
        validate_point(marks.crown, image_size).map_err(|e| format!("{label} crown: {e}"))?;
        validate_point(marks.ground, image_size).map_err(|e| format!("{label} ground: {e}"))?;
        let span = marks.ground[1] - marks.crown[1];
        if span < 2.0 {
            return Err(format!("{label}: mark the ground below the crown"));
        }
        Ok(Self {
            image_size,
            origin_px: marks.ground,
            units_per_pixel: height / span,
        })
    }

    fn world(&self, point: Point) -> Point {
        [
            (point[0] - self.origin_px[0]) * self.units_per_pixel,
            (self.origin_px[1] - point[1]) * self.units_per_pixel,
        ]
    }

    fn image(&self, point: Point) -> Point {
        [
            self.origin_px[0] + point[0] / self.units_per_pixel,
            self.origin_px[1] - point[1] / self.units_per_pixel,
        ]
    }
}

#[derive(Serialize)]
pub struct Measurement {
    pub name: String,
    pub width: f64,
    pub depth: f64,
    pub front_z: f64,
    pub side_z: f64,
    pub height_difference: f64,
    pub front_edge_difference: f64,
    pub side_edge_difference: f64,
    pub within_tolerance: bool,
    x_bounds: Point,
    y_bounds: Point,
}

#[derive(Serialize)]
struct Registration {
    image_size: [u32; 2],
    origin_px: Point,
    pixels_per_unit: f64,
}

#[derive(Serialize)]
pub struct Report {
    schema_version: u32,
    pub aligned: bool,
    height: f64,
    tolerance_percent: f64,
    tolerance_units: f64,
    front: View,
    side: View,
    registration: Registration,
    pub sections: Vec<Measurement>,
}

fn validate_point(point: Point, size: [u32; 2]) -> Result<(), &'static str> {
    if point
        .into_iter()
        .zip(size)
        .all(|(p, limit)| (0.0..f64::from(limit)).contains(&p))
    {
        Ok(())
    } else {
        Err("landmark lies outside its image")
    }
}

fn span(view: View, mut points: [Point; 2], label: &str) -> Result<(Point, f64, f64), String> {
    for point in points {
        validate_point(point, view.image_size).map_err(|e| format!("{label}: {e}"))?;
    }
    points.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if points[1][0] - points[0][0] < 1.0 {
        return Err(format!("{label}: the edges must span at least one pixel"));
    }
    let [low, high] = points.map(|point| view.world(point));
    Ok((
        [low[0], high[0]],
        (low[1] + high[1]) / 2.0,
        (low[1] - high[1]).abs(),
    ))
}

pub fn measure(spec: &Spec, front_size: [u32; 2], side_size: [u32; 2]) -> Result<Report, String> {
    if !(1e-6..=1e6).contains(&spec.height) {
        return Err("Height must be between 0.000001 and 1000000 model units".to_owned());
    }
    if !(0.0..=100.0).contains(&spec.tolerance_percent) {
        return Err("Tolerance must be between 0 and 100 percent".to_owned());
    }
    if !(1..=32).contains(&spec.sections.len()) {
        return Err("Measure between 1 and 32 sections".to_owned());
    }
    let front = View::new(front_size, spec.front, spec.height, "Front")?;
    let side = View::new(side_size, spec.side, spec.height, "Side")?;
    let tolerance = spec.height * spec.tolerance_percent / 100.0;
    let mut names = HashSet::new();
    let mut sections = Vec::with_capacity(spec.sections.len());
    for section in &spec.sections {
        let name = section.name.trim();
        if name.is_empty()
            || name.chars().count() > 40
            || name.chars().any(char::is_control)
            || !names.insert(name.to_lowercase())
        {
            return Err(
                "Section names must be distinct, nonempty, and no longer than 40 characters"
                    .to_owned(),
            );
        }
        let (x_bounds, front_z, front_edge_difference) =
            span(front, section.front, &format!("{name} front"))?;
        let (y_bounds, side_z, side_edge_difference) =
            span(side, section.side, &format!("{name} side"))?;
        let height_difference = (front_z - side_z).abs();
        sections.push(Measurement {
            name: name.to_owned(),
            width: x_bounds[1] - x_bounds[0],
            depth: y_bounds[1] - y_bounds[0],
            front_z,
            side_z,
            height_difference,
            front_edge_difference,
            side_edge_difference,
            within_tolerance: height_difference
                .max(front_edge_difference)
                .max(side_edge_difference)
                <= tolerance + spec.height * 1e-12,
            x_bounds,
            y_bounds,
        });
    }

    // Fit the complete source images into canvases with one scale and one origin.
    let corners = [front, side].into_iter().flat_map(|view| {
        [
            view.world([0.0, 0.0]),
            view.world(view.image_size.map(f64::from)),
        ]
    });
    let (mut radius, mut bottom, mut top) = (0.0_f64, 0.0_f64, 0.0_f64);
    for [x, z] in corners {
        radius = radius.max(x.abs());
        bottom = bottom.min(z);
        top = top.max(z);
    }
    let drawable = f64::from(PIXELS) - 2.0 * MARGIN;
    let pixels_per_unit = (drawable / (2.0 * radius)).min(drawable / (top - bottom));
    let registration = Registration {
        image_size: [PIXELS, PIXELS],
        origin_px: [
            f64::from(PIXELS) / 2.0,
            (f64::from(PIXELS) + (top + bottom) * pixels_per_unit) / 2.0,
        ],
        pixels_per_unit,
    };
    Ok(Report {
        schema_version: 1,
        aligned: sections.iter().all(|section| section.within_tolerance),
        height: spec.height,
        tolerance_percent: spec.tolerance_percent,
        tolerance_units: tolerance,
        front,
        side,
        registration,
        sections,
    })
}

pub fn load_png(path: &Path) -> Result<RgbaImage, String> {
    let image_error = |error: image::ImageError| format!("{}: {error}", path.display());
    let mut reader =
        image::ImageReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    reader.set_format(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode().map_err(image_error)?.into_rgba8())
}

pub fn load_spec(path: &Path) -> Result<Spec, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn align(source: &RgbaImage, view: View, registration: &Registration) -> RgbaImage {
    let [origin_x, origin_y] = registration.origin_px;
    let scale = registration.pixels_per_unit;
    RgbaImage::from_fn(PIXELS, PIXELS, |x, y| {
        let [u, v] = view.image([
            (f64::from(x) - origin_x) / scale,
            (origin_y - f64::from(y)) / scale,
        ]);
        if (0.0..f64::from(source.width())).contains(&u)
            && (0.0..f64::from(source.height())).contains(&v)
        {
            *source.get_pixel(u as u32, v as u32)
        } else {
            Rgba([0, 0, 0, 0])
        }
    })
}

fn draw_sheet(fronts: &RgbaImage, sides: &RgbaImage, report: &Report) -> RgbaImage {
    let size = PIXELS as usize;
    let heading = 34;
    let gap = 16;
    let mut canvas = Canvas::new(2 * size + gap, size + heading, [25, 29, 36]);
    let [cx, base] = report.registration.origin_px;
    let scale = report.registration.pixels_per_unit;
    let py = |z: f64| (heading as f64 + base - z * scale).round() as i64;
    for (column, (title, image)) in [("FRONT X/Z", fronts), ("SIDE Y/Z", sides)]
        .into_iter()
        .enumerate()
    {
        let offset = column * (size + gap);
        for (x, y, pixel) in image.enumerate_pixels() {
            canvas.blend(
                (offset as u32 + x) as i64,
                (heading as u32 + y) as i64,
                [pixel[0], pixel[1], pixel[2]],
                f32::from(pixel[3]) / 255.0,
            );
        }
        canvas.text(offset as i64 + 10, 9, title, 2, [31, 41, 55]);
        canvas.line(
            offset as f64 + cx,
            heading as f64,
            offset as f64 + cx,
            canvas.h as f64 - 1.0,
            [94, 187, 213],
            1,
        );
        for row in [py(0.0), py(report.height)] {
            canvas.line(
                offset as f64,
                row as f64,
                (offset + size - 1) as f64,
                row as f64,
                [94, 187, 213],
                2,
            );
        }
        for (index, measurement) in report.sections.iter().enumerate() {
            let z = if column == 0 {
                measurement.front_z
            } else {
                measurement.side_z
            };
            let row = py(z);
            let color = if measurement.within_tolerance {
                [94, 224, 179]
            } else {
                [255, 164, 99]
            };
            canvas.line(
                offset as f64,
                row as f64,
                (offset + size - 1) as f64,
                row as f64,
                color,
                1,
            );
            let label = format!("{}  {}", index + 1, measurement.name);
            let ink = if measurement.within_tolerance {
                [10, 91, 64]
            } else {
                [146, 53, 17]
            };
            canvas.text(offset as i64 + 10, row - 20, &label, 2, ink);
        }
    }
    RgbaImage::from_raw(canvas.w as u32, canvas.h as u32, canvas.rgba)
        .expect("canvas stores one RGBA pixel per cell")
}

pub fn preview(front: &RgbaImage, side: &RgbaImage, report: &Report) -> RgbaImage {
    let front = align(front, report.front, &report.registration);
    let side = align(side, report.side, &report.registration);
    draw_sheet(&front, &side, report)
}

pub fn export(
    front: &RgbaImage,
    side: &RgbaImage,
    spec: &Spec,
    out: &Path,
) -> Result<Report, String> {
    let report = measure(spec, front.dimensions().into(), side.dimensions().into())?;
    let out = crate::relayoutjob::check_dir(out)?;
    let front = align(front, report.front, &report.registration);
    let side = align(side, report.side, &report.registration);
    for (name, image) in [("aligned-front.png", &front), ("aligned-side.png", &side)] {
        image
            .save(out.join(name))
            .map_err(|e| format!("{name}: {e}"))?;
    }
    draw_sheet(&front, &side, &report)
        .save(out.join("reference-sheet.png"))
        .map_err(|e| format!("reference-sheet.png: {e}"))?;
    for (name, json) in [
        ("landmarks.json", serde_json::to_vec_pretty(spec)),
        ("reference-report.json", serde_json::to_vec_pretty(&report)),
    ] {
        std::fs::write(out.join(name), json.map_err(|e| e.to_string())?)
            .map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(report)
}

pub fn run(args: &Args) -> Result<(), String> {
    let paths = args.positionals();
    let [front, side] = paths.as_slice() else {
        return Err(USAGE.to_owned());
    };
    let marks = args
        .opt("--landmarks")
        .ok_or("--landmarks POINTS.json is required")?;
    let out = args.opt("--out-dir").ok_or("--out-dir NEW is required")?;
    let report = export(
        &load_png(front)?,
        &load_png(side)?,
        &load_spec(Path::new(marks))?,
        Path::new(out),
    )?;
    println!(
        "Aligned front and side at a shared scale. {} of {} sections agree within tolerance.",
        report
            .sections
            .iter()
            .filter(|section| section.within_tolerance)
            .count(),
        report.sections.len()
    );
    println!("Saved reference-report.json and aligned images in {out}");
    Ok(())
}
