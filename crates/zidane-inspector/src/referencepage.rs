#[path = "characterscenepage.rs"]
mod characterscenepage;
#[path = "characterlayerpage.rs"]
mod characterlayerpage;

use crate::charrefs::{self, Anchors, Point, Report, Section, Spec};
use crate::theme;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke, Vec2};
use std::path::{Path, PathBuf};

const VIEWS: [&str; 2] = ["Front", "Side"];

struct Reference {
    path: PathBuf,
    image: image::RgbaImage,
    texture: egui::TextureHandle,
}

#[derive(Default)]
struct DraftSection {
    name: String,
    marks: [[Option<Point>; 2]; 2],
}

pub(super) struct ReferencePage {
    images: [Option<Reference>; 2],
    anchors: [[Option<Point>; 2]; 2],
    sections: Vec<DraftSection>,
    selected: usize,
    height: f64,
    tolerance: f64,
    error: Option<String>,
    saved: Option<PathBuf>,
    preview: Option<egui::TextureHandle>,
    pub(super) scene: characterscenepage::SceneDialog,
    pub(super) layers: characterlayerpage::LayerReview,
}

impl Default for ReferencePage {
    fn default() -> Self {
        Self {
            images: [None, None],
            anchors: [[None; 2]; 2],
            sections: ["Head", "Shoulders", "Chest", "Waist", "Hips", "Knees"]
                .into_iter()
                .map(|name| DraftSection {
                    name: name.into(),
                    ..Default::default()
                })
                .collect(),
            selected: 0,
            height: 1.8,
            tolerance: 2.0,
            error: None,
            saved: None,
            preview: None,
            scene: Default::default(),
            layers: Default::default(),
        }
    }
}

impl ReferencePage {
    pub(super) fn load(
        &mut self,
        ctx: &egui::Context,
        paths: [Option<PathBuf>; 2],
        marks: Option<PathBuf>,
        preview: bool,
    ) {
        for (view, path) in paths.into_iter().enumerate() {
            if let Some(path) = path {
                if let Err(error) = self.open(ctx, view, path) {
                    self.error = Some(error);
                    return;
                }
            }
        }
        if let Some(path) = marks {
            if let Err(error) = self.import(&path) {
                self.error = Some(error);
                return;
            }
        }
        if preview {
            match self.calculate() {
                Ok((_, report)) => self.show_preview(ctx, &report),
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn open(&mut self, ctx: &egui::Context, view: usize, path: PathBuf) -> Result<(), String> {
        let image = charrefs::load_png(&path)?;
        let limit = ctx.input(|input| input.max_texture_side).min(2048) as u32;
        let sized = if image.width().max(image.height()) > limit {
            let scale = limit as f64 / image.width().max(image.height()) as f64;
            let w = (f64::from(image.width()) * scale).round().max(1.0) as u32;
            let h = (f64::from(image.height()) * scale).round().max(1.0) as u32;
            image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle)
        } else {
            image.clone()
        };
        let texture = ctx.load_texture(
            format!("{} character reference", VIEWS[view]),
            egui::ColorImage::from_rgba_unmultiplied(
                [sized.width() as usize, sized.height() as usize],
                sized.as_raw(),
            ),
            egui::TextureOptions::LINEAR,
        );
        self.preview = None;
        self.images[view] = Some(Reference {
            path,
            image,
            texture,
        });
        self.anchors[view] = [None; 2];
        for section in &mut self.sections {
            section.marks[view] = [None; 2];
        }
        self.saved = None;
        self.error = None;
        Ok(())
    }

    fn sizes(&self) -> Result<[[u32; 2]; 2], String> {
        let [Some(front), Some(side)] = &self.images else {
            return Err("Open front and side PNGs to start.".into());
        };
        Ok([
            [front.image.width(), front.image.height()],
            [side.image.width(), side.image.height()],
        ])
    }

    fn import(&mut self, path: &Path) -> Result<(), String> {
        let [front, side] = self.sizes()?;
        let spec = charrefs::load_spec(path)?;
        charrefs::measure(&spec, front, side)?;
        self.height = spec.height;
        self.tolerance = spec.tolerance_percent;
        self.anchors = [
            [Some(spec.front.crown), Some(spec.front.ground)],
            [Some(spec.side.crown), Some(spec.side.ground)],
        ];
        self.sections = spec
            .sections
            .into_iter()
            .map(|section| DraftSection {
                name: section.name,
                marks: [section.front.map(Some), section.side.map(Some)],
            })
            .collect();
        self.selected = 2;
        self.error = None;
        self.saved = None;
        Ok(())
    }

    pub(super) fn browse(&mut self, ctx: &egui::Context, view: usize) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(format!("Open {} reference", VIEWS[view]))
            .add_filter("PNG image", &["png"])
            .pick_file()
        {
            self.error = self.open(ctx, view, path).err();
        }
    }

    fn spec(&self) -> Result<Spec, String> {
        let [front, side] = self.anchors.map(|[crown, ground]| {
            crown
                .zip(ground)
                .map(|(crown, ground)| Anchors { crown, ground })
        });
        let (front, side) = front
            .zip(side)
            .ok_or("Mark the crown and the ground center in both views.")?;
        let mut sections = Vec::new();
        for row in &self.sections {
            let [[fl, fr], [sl, sr]] = row.marks;
            match (fl, fr, sl, sr) {
                (Some(fl), Some(fr), Some(sl), Some(sr)) => sections.push(Section {
                    name: row.name.clone(),
                    front: [fl, fr],
                    side: [sl, sr],
                }),
                (None, None, None, None) => {}
                _ => {
                    return Err(format!(
                        "Finish both edges in each view for {}, or clear that row.",
                        row.name
                    ))
                }
            }
        }
        if sections.is_empty() {
            return Err("Mark two edges in each view for at least one section.".into());
        }
        Ok(Spec {
            height: self.height,
            tolerance_percent: self.tolerance,
            front,
            side,
            sections,
        })
    }

    fn mark(&mut self, view: usize, point: Point) {
        if self.selected < 2 {
            self.anchors[view][self.selected] = Some(point);
            if self
                .anchors
                .iter()
                .all(|marks| marks[self.selected].is_some())
            {
                self.selected += 1;
            }
        } else {
            let pair = &mut self.sections[self.selected - 2].marks[view];
            match *pair {
                [Some(_), None] => pair[1] = Some(point),
                _ => *pair = [Some(point), None],
            }
        }
        self.saved = None;
        self.error = None;
    }

    fn clear(&mut self) {
        if self.selected < 2 {
            for anchors in &mut self.anchors {
                anchors[self.selected] = None;
            }
        } else {
            self.sections[self.selected - 2].marks = [[None; 2]; 2];
        }
        self.error = None;
        self.saved = None;
    }

    fn calculate(&self) -> Result<(Spec, Report), String> {
        let [front, side] = self.sizes()?;
        let spec = self.spec()?;
        let report = charrefs::measure(&spec, front, side)?;
        Ok((spec, report))
    }

    fn show_preview(&mut self, ctx: &egui::Context, report: &Report) {
        let [Some(front), Some(side)] = &self.images else {
            return;
        };
        let sheet = charrefs::preview(&front.image, &side.image, report);
        let texture = ctx.load_texture(
            "aligned character references",
            egui::ColorImage::from_rgba_unmultiplied(
                [sheet.width() as usize, sheet.height() as usize],
                sheet.as_raw(),
            ),
            egui::TextureOptions::LINEAR,
        );
        self.preview = Some(texture);
    }

    fn export(&mut self, spec: &Spec) {
        if let Some(out) = rfd::FileDialog::new()
            .set_title("Choose an empty reference output folder")
            .pick_folder()
        {
            let [Some(front), Some(side)] = &self.images else {
                return;
            };
            match charrefs::export(&front.image, &side.image, spec, &out) {
                Ok(_) => {
                    self.error = None;
                    self.saved = Some(out);
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    pub(super) fn status_hint(&self) -> &'static str {
        if self.preview.is_some() {
            "Orange guides mark sections outside tolerance"
        } else {
            "Click a reference image to place the selected landmark"
        }
    }

    pub(super) fn screenshot_error(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| self.layers.error()).or_else(|| self.scene.error())
    }

    pub(super) fn screenshot_summary(&self) -> Option<String> {
        if let Some(summary) = self.layers.summary() {
            return Some(summary);
        }
        if let Some(summary) = self.scene.summary() {
            return Some(summary);
        }
        let (_, report) = self.calculate().ok()?;
        let matches = report
            .sections
            .iter()
            .filter(|section| section.within_tolerance)
            .count();
        Some(format!(
            "character references: {matches}/{} sections within tolerance",
            report.sections.len()
        ))
    }

    pub(super) fn busy(&self) -> bool {
        self.scene.busy() || self.layers.busy()
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Character references");
                if self.preview.is_some() {
                    if ui.button("Edit landmarks").clicked() {
                        self.preview = None;
                    }
                    return;
                }
                if ui.button("Build Blender scene…").clicked() {
                    self.scene.open(self.saved.as_deref());
                }
                if ui.button("Review Blender layers…").clicked() {
                    self.layers.open(self.scene.saved_blend());
                }
                let ready = self.images.iter().all(Option::is_some);
                if ui
                    .add_enabled(ready, egui::Button::new("Load landmarks…"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Landmarks JSON", &["json"])
                        .pick_file()
                    {
                        self.error = self.import(&path).err();
                    }
                }
            });
            if let Some(error) = &self.error {
                ui.colored_label(theme::RED, error);
            }
            if let Some(texture) = &self.preview {
                ui.centered_and_justified(|ui| {
                    ui.add(
                        egui::Image::from_texture(texture)
                            .fit_to_fraction(Vec2::splat(1.0))
                            .alt_text(
                                "Front and side character references with aligned height guides",
                            ),
                    );
                });
                return;
            }
            egui::SidePanel::right("reference measurements")
                .exact_width(310.0)
                .resizable(false)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
                });
            ui.columns(2, |columns| {
                for (view, column) in columns.iter_mut().enumerate() {
                    self.view(column, ctx, view);
                }
            });
        });
        self.scene.show(ctx);
        self.layers.show(ctx);
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.strong("Landmarks");
        let selected_name = match self.selected {
            0 => "Crown",
            1 => "Ground center",
            index => &self.sections[index - 2].name,
        };
        egui::ComboBox::from_id_salt("reference landmark")
            .selected_text(selected_name)
            .width(165.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.selected, 0, "Crown");
                ui.selectable_value(&mut self.selected, 1, "Ground center");
                for (index, section) in self.sections.iter().enumerate() {
                    ui.selectable_value(&mut self.selected, index + 2, &section.name);
                }
            });
        ui.label(match self.selected {
            0 => "Click the top of the head in both images.",
            1 => "Click where the centerline meets the ground in both images.",
            _ => "Click both silhouette edges at the same height in each image.",
        });
        ui.horizontal(|ui| {
            if ui.small_button("Clear marks").clicked() {
                self.clear();
            }
            if ui
                .add_enabled(
                    self.sections.len() < 32,
                    egui::Button::new("Add section").small(),
                )
                .clicked()
            {
                self.sections.push(DraftSection {
                    name: format!("Section {}", self.sections.len() + 1),
                    ..Default::default()
                });
                self.selected = self.sections.len() + 1;
            }
        });
        if self.selected >= 2 {
            let row = &mut self.sections[self.selected - 2];
            if ui
                .add(
                    egui::TextEdit::singleline(&mut row.name)
                        .hint_text("Section name")
                        .char_limit(40),
                )
                .changed()
            {
                self.saved = None;
            }
            if ui
                .add_enabled(
                    self.sections.len() > 1,
                    egui::Button::new("Remove section").small(),
                )
                .clicked()
            {
                self.sections.remove(self.selected - 2);
                self.selected = 2;
                self.saved = None;
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Height");
            if ui
                .add(
                    egui::DragValue::new(&mut self.height)
                        .range(1e-6..=1e6)
                        .speed(0.01)
                        .suffix(" units"),
                )
                .changed()
            {
                self.saved = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Tolerance");
            if ui
                .add(
                    egui::DragValue::new(&mut self.tolerance)
                        .range(0.0..=100.0)
                        .speed(0.1)
                        .suffix("% of height"),
                )
                .changed()
            {
                self.saved = None;
            }
        });
        ui.separator();
        match self.calculate() {
            Ok((spec, report)) => {
                if ui.button("Preview alignment").clicked() {
                    self.show_preview(ui.ctx(), &report);
                }
                if ui.button("Export aligned references…").clicked() {
                    self.export(&spec);
                }
                if let Some(path) = &self.saved {
                    ui.colored_label(theme::GREEN, "References saved")
                        .on_hover_text(path.display().to_string());
                }
                let (label, color) = if report.aligned {
                    ("Sections agree", theme::GREEN)
                } else {
                    ("Check mismatched heights", theme::GOLD)
                };
                ui.label(RichText::new(label).strong().color(color));
                for row in report.sections {
                    ui.add_space(5.0);
                    ui.strong(&row.name);
                    ui.label(format!("Width {:.3} · Depth {:.3}", row.width, row.depth));
                    if !row.within_tolerance {
                        ui.colored_label(
                            theme::GOLD,
                            format!("Front Z {:.3} · Side Z {:.3}", row.front_z, row.side_z),
                        );
                        if row.front_edge_difference > 0.0 || row.side_edge_difference > 0.0 {
                            ui.label(format!(
                                "Edge offsets {:.3} / {:.3}",
                                row.front_edge_difference, row.side_edge_difference
                            ));
                        }
                    }
                }
            }
            Err(message) => {
                ui.label(RichText::new(message).color(theme::WEAK));
            }
        }
    }

    fn view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, view: usize) {
        ui.horizontal(|ui| {
            ui.strong(VIEWS[view]);
            if ui.small_button("Open PNG…").clicked() {
                self.browse(ctx, view);
            }
        });
        let Some(reference) = &self.images[view] else {
            ui.label(RichText::new("Choose an orthographic reference.").color(theme::WEAK));
            return;
        };
        let filename = reference
            .path
            .file_name()
            .unwrap_or(reference.path.as_os_str())
            .to_string_lossy();
        ui.add(egui::Label::new(filename).truncate())
            .on_hover_text(reference.path.display().to_string());
        let pixels = Vec2::new(
            reference.image.width() as f32,
            reference.image.height() as f32,
        );
        let available = ui.available_size().max(Vec2::splat(1.0));
        let factor = (available.x / pixels.x).min(available.y / pixels.y);
        let (panel, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        let rect = Rect::from_center_size(panel.center(), pixels * factor);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::CARD);
        painter.image(
            reference.texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        let position = |p: Point| rect.min + Vec2::new(p[0] as f32, p[1] as f32) * factor;
        let draw_point = |pos: Pos2, color: Color32| {
            painter.circle_filled(pos, 4.0, color);
            painter.circle_stroke(pos, 4.0, Stroke::new(1.5, theme::BG));
        };
        for point in self.anchors[view].into_iter().flatten() {
            let y = position(point).y;
            painter.hline(rect.x_range(), y, Stroke::new(1.0, theme::A_COLOR));
            draw_point(position(point), theme::A_COLOR);
        }
        if let Some(ground) = self.anchors[view][1] {
            painter.vline(
                position(ground).x,
                rect.y_range(),
                Stroke::new(1.0, theme::A_COLOR),
            );
        }
        for (index, section) in self.sections.iter().enumerate() {
            let [left, right] = section.marks[view].map(|point| point.map(position));
            let color = if index + 2 == self.selected {
                theme::GOLD
            } else {
                theme::GREEN
            };
            if let (Some(left), Some(right)) = (left, right) {
                painter.line_segment([left, right], Stroke::new(1.8, color));
                painter.text(
                    left.lerp(right, 0.5) - Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_BOTTOM,
                    &section.name,
                    egui::FontId::proportional(12.0),
                    color,
                );
            }
            for mark in [left, right].into_iter().flatten() {
                draw_point(mark, color);
            }
        }
        let response = ui.interact(
            rect,
            ui.id().with(("reference image", view)),
            egui::Sense::click(),
        );
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let mark = (pos - rect.min) / factor;
                self.mark(
                    view,
                    [
                        f64::from(mark.x.clamp(0.0, pixels.x - 0.001)),
                        f64::from(mark.y.clamp(0.0, pixels.y - 0.001)),
                    ],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_marks_requires_both_views_and_replaces_a_completed_pair() {
        let mut page = ReferencePage::default();
        page.mark(0, [60.0, 20.0]);
        assert_eq!(page.selected, 0);
        page.mark(1, [75.0, 30.0]);
        assert_eq!(page.selected, 1);
        page.mark(0, [60.0, 140.0]);
        page.mark(1, [75.0, 210.0]);
        assert_eq!(page.selected, 2);

        page.mark(0, [40.0, 60.0]);
        page.mark(0, [80.0, 60.0]);
        page.mark(1, [52.0, 90.0]);
        assert!(page.spec().is_err());
        page.mark(1, [96.0, 90.0]);
        let original = page.spec().unwrap();
        assert_eq!(original.sections[0].front[0], [40.0, 60.0]);

        page.mark(0, [38.0, 60.0]);
        assert!(page.spec().is_err());
        page.mark(0, [82.0, 60.0]);
        let edited = page.spec().unwrap();
        assert_eq!(edited.sections[0].front, [[38.0, 60.0], [82.0, 60.0]]);
        assert_eq!(edited.sections[0].side, original.sections[0].side);
    }
}
