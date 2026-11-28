use crate::theme::{self, card, pill};
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use wb_core::terrain::artifacts::{self, Report};
use wb_core::terrain::draw::{self, Canvas, ShadeOpts};
use wb_core::terrain::Field;

#[derive(Default)]
pub(super) struct TerrainPage {
    input: Option<PathBuf>,
    pending: Option<Receiver<Result<Review, String>>>,
    result: Option<Result<Preview, String>>,
    show_overlay: bool,
}

struct Review {
    grid: String,
    heights: String,
    report: Report,
    hillshade: egui::ColorImage,
    overlay: egui::ColorImage,
}

struct Preview {
    grid: String,
    heights: String,
    report: Report,
    hillshade: egui::TextureHandle,
    overlay: egui::TextureHandle,
}

fn preview_image(canvas: Canvas, limit: u32) -> egui::ColorImage {
    let width = canvas.w as u32;
    let height = canvas.h as u32;
    if width.max(height) <= limit {
        return egui::ColorImage::from_rgba_unmultiplied([canvas.w, canvas.h], &canvas.rgba);
    }
    let image = image::RgbaImage::from_raw(width, height, canvas.rgba)
        .expect("terrain canvas stores four bytes per pixel");
    let scaled = image::DynamicImage::ImageRgba8(image)
        .resize(limit, limit, image::imageops::FilterType::Triangle)
        .into_rgba8();
    egui::ColorImage::from_rgba_unmultiplied(
        [scaled.width() as usize, scaled.height() as usize],
        scaled.as_raw(),
    )
}

fn review(path: &Path, limit: u32) -> Result<Review, String> {
    let field = Field::load(path)?;
    let report = artifacts::analyze(&field, &artifacts::Opts::default())?;
    let scale = draw::auto_scale(&field, 900);
    let mut hillshade = draw::shade(
        &field,
        &ShadeOpts {
            scale,
            ..Default::default()
        },
    );
    draw::decorate(&mut hillshade, &field, scale as f64);
    let hillshade = preview_image(hillshade, limit);
    let overlay = preview_image(artifacts::overlay(&field, &report, scale), limit);
    let (low, high) = field.min_max();
    Ok(Review {
        grid: format!("{} × {} cells at {} m", field.nx, field.nz, field.cell),
        heights: format!("{low:.2} to {high:.2} m"),
        report,
        hillshade,
        overlay,
    })
}

impl TerrainPage {
    pub(super) fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.input = Some(path.clone());
        self.result = None;
        self.show_overlay = false;
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let ctx = ctx.clone();
        let limit = ctx.input(|input| input.max_texture_side).min(2048) as u32;
        std::thread::spawn(move || {
            let _ = sender.send(review(&path, limit));
            ctx.request_repaint();
        });
    }

    pub(super) fn browse(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open a heightfield")
            .add_filter("Heightfield header or data", &["json", "f32"]);
        if let Some(parent) = self.input.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(parent);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(ctx, path);
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.result.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub(super) fn verdict(&self) -> Option<bool> {
        Some(self.result.as_ref()?.as_ref().ok()?.report.pass())
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else { return };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("Terrain review stopped before returning a result".to_owned())
            }
        };
        self.pending = None;
        self.show_overlay = result.as_ref().is_ok_and(|review| !review.report.pass());
        self.result = Some(result.map(|review| Preview {
            grid: review.grid,
            heights: review.heights,
            report: review.report,
            hillshade: ctx.load_texture(
                "terrain hillshade",
                review.hillshade,
                egui::TextureOptions::LINEAR,
            ),
            overlay: ctx.load_texture(
                "terrain artifacts",
                review.overlay,
                egui::TextureOptions::LINEAR,
            ),
        }));
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        self.receive(ctx);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Terrain");
                if ui
                    .add_enabled(!self.busy(), egui::Button::new("Open heightfield…"))
                    .clicked()
                {
                    self.browse(ctx);
                }
                if let Some(path) = &self.input {
                    let filename = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    ui.add(egui::Label::new(filename).truncate())
                        .on_hover_text(path.display().to_string());
                }
            });
            ui.add_space(8.0);
            match &self.result {
                Some(Ok(preview)) => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.show_overlay, false, "Hillshade");
                        ui.selectable_value(&mut self.show_overlay, true, "Artifact overlay");
                    });
                    ui.add_space(6.0);
                    egui::SidePanel::right("terrain report")
                        .exact_width(260.0)
                        .resizable(false)
                        .show_inside(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .show(ui, |ui| show_report(ui, preview, self.show_overlay));
                        });
                    let (texture, description) = if self.show_overlay {
                        (&preview.overlay, "North-up terrain artifact overlay")
                    } else {
                        (&preview.hillshade, "North-up terrain hillshade")
                    };
                    ui.centered_and_justified(|ui| {
                        ui.add(
                            egui::Image::from_texture(texture)
                                .fit_to_fraction(egui::Vec2::splat(1.0))
                                .alt_text(description),
                        );
                    });
                }
                Some(Err(error)) => {
                    ui.label(
                        RichText::new("Could not review the heightfield")
                            .strong()
                            .color(theme::RED),
                    );
                    ui.label(error);
                }
                None if self.busy() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Drawing hillshade and checking terrain artifacts…");
                    });
                }
                None => {
                    ui.label(
                        "Open a .hf.json or .f32 heightfield. Keep both files in the same folder.",
                    );
                }
            }
        });
    }
}

fn show_report(ui: &mut egui::Ui, preview: &Preview, show_overlay: bool) {
    card(ui, "Heightfield", |ui| {
        ui.label(&preview.grid);
        ui.label(format!("Elevation: {}", preview.heights));
    });
    ui.add_space(8.0);
    let report = &preview.report;
    card(ui, "Artifact check", |ui| {
        verdict(ui, report.pass(), "Passed", "Findings detected");
        ui.add_space(6.0);
        verdict(
            ui,
            report.periodic_pass,
            "Repetition passed",
            "Repetition failed",
        );
        ui.label(format!(
            "{} findings in {} windows · peak {:.2}",
            report.periodic.len(),
            report.windows_checked,
            report.periodic_max
        ));
        ui.add_space(6.0);
        verdict(
            ui,
            report.lines_pass,
            "Straight runs passed",
            "Straight runs failed",
        );
        ui.label(format!(
            "{} runs · longest {:.1} m",
            report.lines.len(),
            report.longest_line_m
        ));
        ui.add_space(6.0);
        if let Some(coast) = &report.coast {
            verdict(ui, coast.pass, "Coast passed", "Coast failed");
            ui.label(format!(
                "{} segments · too even: {:.0}% beach, {:.0}% shallows",
                coast.segments.len(),
                coast.share_even_beach * 100.0,
                coast.share_even_shallow * 100.0
            ));
        } else {
            ui.label("Coast skipped · no sea level");
        }
    });
    if show_overlay {
        ui.add_space(8.0);
        card(ui, "Overlay legend", |ui| {
            for (label, color) in [
                ("Repeating features", Color32::from_rgb(240, 200, 0)),
                ("Straight ridges", Color32::from_rgb(250, 106, 106)),
                ("Straight gullies", Color32::from_rgb(106, 147, 255)),
                ("Even coast segments", Color32::from_rgb(230, 100, 230)),
            ] {
                ui.horizontal(|ui| {
                    ui.colored_label(color, "■");
                    ui.label(label);
                });
            }
        });
    }
}

fn verdict(ui: &mut egui::Ui, passed: bool, yes: &str, no: &str) {
    let (label, color) = if passed {
        (yes, theme::GREEN)
    } else {
        (no, theme::RED)
    };
    pill(ui, label, color);
}
