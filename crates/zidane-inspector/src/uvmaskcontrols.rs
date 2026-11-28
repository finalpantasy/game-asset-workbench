use crate::texturecmd::uvmask::{self, ImageChoice, Report, Selection};
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct Exported {
    pub path: PathBuf,
    pub report: Report,
}

#[derive(Default)]
pub(super) struct Controls {
    model: Option<PathBuf>,
    images: Vec<ImageChoice>,
    image: usize,
    mesh: usize,
    primitive: Option<usize>,
    pending: Option<Receiver<Result<Exported, String>>>,
}

impl Controls {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn start(
        &mut self,
        ctx: &egui::Context,
        model: PathBuf,
        selection: Selection,
        path: PathBuf,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                uvmask::export(&model, selection, &path).map(|report| Exported { path, report });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub fn receive(&mut self) -> Option<Result<Exported, String>> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("The UV mask worker stopped".into()),
        };
        self.pending = None;
        Some(result)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Result<(), String> {
        if ui.button("Choose GLB…").clicked() {
            if let Some(model) = rfd::FileDialog::new()
                .add_filter("Binary glTF", &["glb"])
                .pick_file()
            {
                self.images = uvmask::choices(&model)?;
                self.model = Some(model);
                self.image = 0;
                self.mesh = 0;
                self.primitive = None;
            }
        }
        let Some(model) = &self.model else {
            return Ok(());
        };
        ui.add(
            egui::Label::new(
                model
                    .file_name()
                    .unwrap_or(model.as_os_str())
                    .to_string_lossy(),
            )
            .truncate(),
        )
        .on_hover_text(model.display().to_string());
        let image_before = self.image;
        egui::ComboBox::from_id_salt("atlas image selection")
            .selected_text(&self.images[self.image].name)
            .show_ui(ui, |ui| {
                for (i, choice) in self.images.iter().enumerate() {
                    ui.selectable_value(
                        &mut self.image,
                        i,
                        format!("{} · {}", choice.image, choice.name),
                    );
                }
            });
        if image_before != self.image {
            self.mesh = 0;
            self.primitive = None;
        }
        let image = &self.images[self.image];
        let mesh_before = self.mesh;
        egui::ComboBox::from_id_salt("atlas mesh selection")
            .selected_text(&image.meshes[self.mesh].name)
            .show_ui(ui, |ui| {
                for (i, choice) in image.meshes.iter().enumerate() {
                    ui.selectable_value(
                        &mut self.mesh,
                        i,
                        format!("{} · {}", choice.mesh, choice.name),
                    );
                }
            });
        if mesh_before != self.mesh {
            self.primitive = None;
        }
        let mesh = &image.meshes[self.mesh];
        if mesh.primitives.len() > 1 {
            egui::ComboBox::from_id_salt("atlas primitive selection")
                .selected_text(
                    self.primitive
                        .map_or("All primitives".into(), |p| format!("Primitive {p}")),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.primitive, None, "All primitives");
                    for &part in &mesh.primitives {
                        ui.selectable_value(
                            &mut self.primitive,
                            Some(part),
                            format!("Primitive {part}"),
                        );
                    }
                });
        }
        if ui.button("Export and load mask…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Choose a new UV mask folder")
                .set_file_name("uv-paint-mask")
                .save_file()
            {
                let selection = Selection {
                    image: image.image,
                    mesh: mesh.mesh,
                    primitive: self.primitive,
                };
                self.start(ctx, model.clone(), selection, path);
            }
        }
        Ok(())
    }
}
