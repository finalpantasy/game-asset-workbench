use crate::characterscene::{self, Inputs, ROLES};
use crate::theme;
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

struct SavedScene {
    folder: PathBuf,
    layers: usize,
    bones: usize,
}

#[derive(Default)]
pub(in crate::app) struct SceneDialog {
    open: bool,
    inputs: Inputs,
    blender: Option<String>,
    pending: Option<Receiver<Result<SavedScene, String>>>,
    result: Option<Result<SavedScene, String>>,
}

impl SceneDialog {
    pub(super) fn open(&mut self, references: Option<&Path>) {
        if self.pending.is_none() && self.inputs.references.is_none() {
            self.inputs.references = references.map(Path::to_path_buf);
        }
        self.open = true;
    }

    pub(in crate::app) fn start(
        &mut self,
        ctx: &egui::Context,
        inputs: Inputs,
        out: PathBuf,
        blender: Option<String>,
    ) {
        if self.busy() {
            return;
        }
        self.open = true;
        self.inputs = inputs.clone();
        self.blender = blender.clone();
        self.result = None;
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                characterscene::build(&inputs, &out, blender.as_deref()).map(|report| SavedScene {
                    folder: out,
                    layers: report["layers"]
                        .as_object()
                        .map_or(0, |layers| layers.len()),
                    bones: report["rig"]["bones"].as_array().map_or(0, Vec::len),
                });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub(in crate::app) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn saved_blend(&self) -> Option<PathBuf> {
        let scene = self.result.as_ref()?.as_ref().ok()?;
        Some(scene.folder.join("character.blend"))
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.result.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub(super) fn summary(&self) -> Option<String> {
        let scene = self.result.as_ref()?.as_ref().ok()?;
        Some(format!(
            "Blender scene reopened. Layers {}. Bones {}",
            scene.layers, scene.bones
        ))
    }

    fn receive(&mut self) {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.pending = None;
                    self.result =
                        Some(result.unwrap_or_else(|_| Err("The Blender worker stopped.".into())));
                }
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        self.receive();
        let mut open = self.open;
        egui::Window::new("Build Blender character scene")
            .open(&mut open)
            .default_width(490.0)
            .resizable(false)
            .show(ctx, |ui| self.controls(ui, ctx));
        self.open = open;
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal(|ui| {
                if ui.button("References folder…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose exported character references")
                        .pick_folder()
                    {
                        self.inputs.references = Some(path);
                        self.result = None;
                    }
                }
                path_label(ui, self.inputs.references.as_deref(), "No folder selected");
            });
            if choose_glb(ui, "Body GLB…", &mut self.inputs.body) {
                self.result = None;
            }
            ui.horizontal(|ui| {
                if ui.small_button("Blender executable…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose Blender executable")
                        .pick_file()
                    {
                        self.blender = Some(path.display().to_string());
                        self.result = None;
                    }
                }
                path_label(ui, self.blender.as_deref().map(Path::new), "Auto-detect");
            });
            ui.separator();
            ui.strong("Optional layers");
            ui.label(
                "Use weights from the same rest rig, or name a body bone for an unskinned part.",
            );
            for (role, part) in ROLES.into_iter().zip(&mut self.inputs.parts) {
                ui.push_id(role, |ui| {
                    if choose_glb(ui, &format!("{} GLB…", title_case(role)), &mut part.model) {
                        self.result = None;
                    }
                    if part.model.is_some() {
                        ui.horizontal(|ui| {
                            ui.label("Rigid bone");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut part.bone)
                                        .hint_text("Leave blank for a skinned GLB"),
                                )
                                .changed()
                            {
                                self.result = None;
                            }
                            if ui.small_button("Remove").clicked() {
                                *part = Default::default();
                                self.result = None;
                            }
                        });
                    }
                });
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.inputs.ready(),
                    egui::Button::new("Save new Blender scene…"),
                )
                .clicked()
            {
                if let Some(folder) = rfd::FileDialog::new()
                    .set_title("Choose an empty Blender output folder")
                    .pick_folder()
                {
                    self.start(ctx, self.inputs.clone(), folder, self.blender.clone());
                }
            }
        });
        if self.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Building and checking the Blender scene…");
            });
        }
        if let Some(result) = &self.result {
            match result {
                Ok(scene) => {
                    ui.label(
                        RichText::new(format!(
                            "Scene reopened · Layers {} · Bones {}",
                            scene.layers, scene.bones
                        ))
                        .color(theme::GREEN)
                        .strong(),
                    );
                    path_label(ui, Some(&scene.folder), "");
                    if ui.small_button("Copy .blend path").clicked() {
                        ctx.copy_text(scene.folder.join("character.blend").display().to_string());
                    }
                }
                Err(error) => {
                    ui.colored_label(theme::RED, error);
                }
            }
        }
    }
}

fn title_case(role: &str) -> String {
    role[..1].to_ascii_uppercase() + &role[1..]
}

fn choose_glb(ui: &mut egui::Ui, label: &str, value: &mut Option<PathBuf>) -> bool {
    ui.horizontal(|ui| {
        let mut changed = false;
        if ui.button(label).clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Binary glTF", &["glb"])
                .pick_file()
            {
                *value = Some(path);
                changed = true;
            }
        }
        path_label(ui, value.as_deref(), "No file selected");
        changed
    })
    .inner
}

fn path_label(ui: &mut egui::Ui, path: Option<&Path>, empty: &str) {
    if let Some(path) = path {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        ui.add(egui::Label::new(name).truncate())
            .on_hover_text(path.display().to_string());
    } else {
        ui.label(RichText::new(empty).color(theme::WEAK));
    }
}
