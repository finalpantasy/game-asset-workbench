use crate::characterlayers::{Job, Report, DEFAULT_SAMPLES, SAMPLE_RANGE};
use crate::theme;
use eframe::egui::{self, Vec2};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

struct SavedReview {
    report: Report,
    overlay: egui::TextureHandle,
}

pub(in crate::app) struct LayerReview {
    open: bool,
    scene: Option<PathBuf>,
    clip: String,
    samples: u32,
    blender: Option<String>,
    worker: Option<Receiver<Result<crate::characterlayers::Review, String>>>,
    result: Option<SavedReview>,
    error: Option<String>,
}

impl Default for LayerReview {
    fn default() -> Self {
        Self {
            open: false,
            scene: None,
            clip: String::new(),
            samples: DEFAULT_SAMPLES,
            blender: None,
            worker: None,
            result: None,
            error: None,
        }
    }
}

impl LayerReview {
    pub(super) fn open(&mut self, scene: Option<PathBuf>) {
        if self.scene.is_none() {
            self.scene = scene;
        }
        self.open = true;
    }

    pub(in crate::app) fn start(&mut self, ctx: &egui::Context, job: Job) {
        if self.busy() {
            return;
        }
        self.open = true;
        self.scene = Some(job.scene.clone());
        self.clip = job.clip.clone().unwrap_or_default();
        self.samples = job.samples;
        self.blender = job.blender.clone();
        self.error = None;
        let (sender, receiver) = mpsc::channel();
        self.worker = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(job.check());
            ctx.request_repaint();
        });
    }

    pub(in crate::app) fn busy(&self) -> bool {
        self.worker.is_some()
    }

    pub(in crate::app) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(in crate::app) fn summary(&self) -> Option<String> {
        let result = self.result.as_ref()?;
        Some(format!(
            "Layer review: {} rest crossings, {} peak new crossings",
            result.report.poses[0].crossings,
            result.report.overlay_pose().new_crossings
        ))
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        let result = match worker.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("The Blender layer review stopped.".into()),
        };
        self.worker = None;
        match result {
            Ok(review) => {
                let image = review.overlay;
                let overlay = ctx.load_texture(
                    "Body and clothing crossing overlay",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                );
                self.result = Some(SavedReview {
                    report: review.report,
                    overlay,
                });
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        self.receive(ctx);
        let mut open = self.open;
        egui::Window::new("Review Blender character layers")
            .open(&mut open)
            .default_width(680.0)
            .default_height(690.0)
            .default_pos(egui::pos2(112.0, 60.0))
            .vscroll(true)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| self.controls(ui, ctx));
                if self.busy() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking evaluated Blender meshes…");
                    });
                }
                if let Some(error) = &self.error {
                    ui.colored_label(theme::RED, error);
                }
                if let Some(result) = &self.result {
                    Self::show_result(ui, result);
                }
            });
        self.open = open;
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.button("Open Blender scene…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Blender", &["blend"])
                    .pick_file()
                {
                    self.scene = Some(path);
                    self.clip.clear();
                    self.result = None;
                    self.error = None;
                }
            }
            if let Some(path) = &self.scene {
                ui.add(
                    egui::Label::new(
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy(),
                    )
                    .truncate(),
                )
                .on_hover_text(path.display().to_string());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Action");
            ui.add(
                egui::TextEdit::singleline(&mut self.clip)
                    .desired_width(190.0)
                    .hint_text("Leave empty for rest pose"),
            );
            if let Some(result) = &self.result {
                if !result.report.available_clips.is_empty() {
                    egui::ComboBox::from_id_salt("layer clips")
                        .selected_text("Scene actions")
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.clip, String::new(), "Rest pose only");
                            for clip in &result.report.available_clips {
                                ui.selectable_value(&mut self.clip, clip.clone(), clip);
                            }
                        });
                }
            }
            ui.add_enabled(
                !self.clip.is_empty(),
                egui::DragValue::new(&mut self.samples)
                    .range(SAMPLE_RANGE)
                    .suffix(" samples"),
            );
        });
        if ui
            .add_enabled(
                self.scene.is_some(),
                egui::Button::new("Run review and export…"),
            )
            .clicked()
        {
            if let Some(out) = rfd::FileDialog::new()
                .set_title("Choose a new review folder")
                .set_file_name("layer-review")
                .save_file()
            {
                let scene = self
                    .scene
                    .clone()
                    .expect("the review button requires a scene");
                let clip = (!self.clip.is_empty()).then(|| self.clip.clone());
                self.start(
                    ctx,
                    Job {
                        scene,
                        out,
                        clip,
                        samples: self.samples,
                        blender: self.blender.clone(),
                    },
                );
            }
        }
    }

    fn show_result(ui: &mut egui::Ui, result: &SavedReview) {
        let rest = &result.report.poses[0];
        let displayed = result.report.overlay_pose();
        let label = displayed.frame.map_or_else(
            || "Rest pose".to_owned(),
            |frame| format!("Frame {frame:.2}"),
        );
        ui.separator();
        ui.strong(format!(
            "{label} · {} crossings · {} new",
            displayed.crossings, displayed.new_crossings
        ));
        egui::Grid::new("layer crossing counts")
            .striped(true)
            .show(ui, |ui| {
                for title in [
                    "Layer",
                    "At rest",
                    "At shown pose",
                    "New pairs",
                    "Unclassified",
                ] {
                    ui.strong(title);
                }
                ui.end_row();
                for (layer, rest) in displayed.layers.iter().zip(&rest.layers) {
                    ui.label(&layer.layer);
                    ui.label(rest.crossings.to_string());
                    ui.label(layer.crossings.to_string());
                    ui.label(layer.new_crossings.to_string());
                    ui.label(layer.unclassified_crossings.to_string());
                    ui.end_row();
                }
            });
        ui.label("Front and side views. Coral shows new crossings. Gold shows other crossings.");
        ui.add(
            egui::Image::from_texture(&result.overlay)
                .fit_to_exact_size(Vec2::new(
                    ui.available_width(),
                    ui.available_width() * 416.0 / 844.0,
                ))
                .alt_text(
                    "Front and side projections highlighting crossings between character layers",
                ),
        );
    }
}
