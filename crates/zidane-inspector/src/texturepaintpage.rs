use super::scenepatchpage::texture;
use crate::scenepatch::{self, Raster};
use crate::texturecmd::uvmask;
use crate::texturepaint::{self, Brush, Recipe, Stroke};
use crate::theme;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Vec2};
use image::{DynamicImage, GrayImage};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

#[path = "uvmaskcontrols.rs"]
mod uvmaskcontrols;

struct Source {
    name: String,
    raster: Arc<Raster>,
    texture: egui::TextureHandle,
}

struct SceneOverlay {
    at: [u32; 2],
    size: [u32; 2],
    texture: egui::TextureHandle,
}

pub(super) enum ScenePaintAction {
    Back,
    Export(PathBuf),
}

type JobResult = Result<(DynamicImage, Option<u64>), String>;

#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    Source,
    Mask,
    Coverage,
    #[default]
    Painted,
}

pub(super) struct PaintPage {
    source: Option<Source>,
    mask: Option<(Arc<GrayImage>, egui::TextureHandle)>,
    recipe: Option<Recipe>,
    redo: Vec<Stroke>,
    active: Option<Stroke>,
    preview: Option<egui::TextureHandle>,
    worker: Option<mpsc::Receiver<JobResult>>,
    error: Option<String>,
    saved: Option<u64>,
    view: View,
    zoom: f32,
    color: [u8; 3],
    radius: f32,
    opacity: f32,
    cloning: bool,
    offset: [i32; 2],
    clone_source: Option<[i32; 2]>,
    uv_mask: uvmaskcontrols::Controls,
    coverage: Option<(uvmask::Report, egui::TextureHandle)>,
    scene_overlay: Option<SceneOverlay>,
    show_scene_overlay: bool,
}

impl Default for PaintPage {
    fn default() -> Self {
        Self {
            source: None,
            mask: None,
            recipe: None,
            redo: Vec::new(),
            active: None,
            preview: None,
            worker: None,
            error: None,
            saved: None,
            view: View::Painted,
            zoom: 0.0,
            color: [172, 127, 93],
            radius: 8.0,
            opacity: 0.7,
            cloning: false,
            offset: [0, 0],
            clone_source: None,
            uv_mask: Default::default(),
            coverage: None,
            scene_overlay: None,
            show_scene_overlay: false,
        }
    }
}

impl PaintPage {
    pub(super) fn for_scene(
        ctx: &egui::Context,
        source: &Raster,
        preview: &scenepatch::Preview,
        overlay: egui::TextureHandle,
        recipe: Option<Recipe>,
        show_drift: bool,
    ) -> Result<Self, String> {
        let size = preview.report.source_size;
        let recipe = recipe.unwrap_or_else(|| Recipe::new(size));
        recipe.validate(size)?;
        let (raster, mask) = preview.touchup_inputs(source);
        let mut page = Self {
            source: Some(Source {
                name: "Scene patch".into(),
                raster: Arc::new(raster),
                texture: texture(ctx, "Scene patch before touchups", preview.image.to_rgba8()),
            }),
            recipe: Some(recipe),
            scene_overlay: Some(SceneOverlay {
                at: preview.report.settings.at,
                size: preview.report.patch_size,
                texture: overlay,
            }),
            show_scene_overlay: show_drift,
            ..Self::default()
        };
        page.set_mask(ctx, mask);
        if page
            .recipe
            .as_ref()
            .is_some_and(|recipe| !recipe.strokes.is_empty())
        {
            page.start(ctx, None)?;
        }
        Ok(page)
    }

    pub(super) fn into_recipe(self) -> Option<Recipe> {
        self.recipe
    }

    pub(super) fn startup(
        &mut self,
        ctx: &egui::Context,
        args: &crate::Args,
    ) -> Result<(), String> {
        if let Some(model) = args.opt("--uv-mask-model") {
            let out = args
                .opt("--uv-mask-out")
                .ok_or("Use --uv-mask-out for the UV mask export")?;
            if [
                "--paint-source",
                "--paint-mask",
                "--paint-strokes",
                "--paint-out",
            ]
            .iter()
            .any(|key| args.flag(key))
            {
                return Err("Open a UV mask or a stroke recipe in separate launches".into());
            }
            self.uv_mask.start(
                ctx,
                model.into(),
                uvmask::Selection::from_args(args)?,
                out.into(),
            );
            return Ok(());
        }
        if let Some(source) = args.opt("--paint-source") {
            self.open(ctx, Path::new(source))?;
        }
        if let Some(mask) = args.opt("--paint-mask") {
            self.load_mask(ctx, Path::new(mask))?;
        }
        if let Some(recipe) = args.opt("--paint-strokes") {
            self.load_recipe(Path::new(recipe))?;
        }
        if let Some(out) = args.opt("--paint-out") {
            self.start(ctx, Some(out.into()))?;
        } else if self.ready() {
            self.start(ctx, None)?;
        }
        Ok(())
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) -> Result<(), String> {
        let raster = Arc::new(Raster::open(path)?);
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let drawable = DynamicImage::ImageRgba16(raster.pixels.clone()).into_rgba8();
        self.recipe = Some(Recipe::new([drawable.width(), drawable.height()]));
        self.source = Some(Source {
            name,
            raster,
            texture: texture(ctx, "Original atlas", drawable),
        });
        self.mask = None;
        self.coverage = None;
        self.preview = None;
        self.clone_source = None;
        self.active = None;
        self.saved = None;
        self.redo.clear();
        self.view = View::Painted;
        Ok(())
    }

    pub(super) fn browse(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
        {
            self.error = self.open(ctx, &path).err();
        }
    }

    fn load_mask(&mut self, ctx: &egui::Context, path: &Path) -> Result<(), String> {
        let recipe = self.recipe.as_ref().ok_or("Open the source atlas first")?;
        let mask = scenepatch::open_mask(path)?;
        if [mask.width(), mask.height()] != recipe.size {
            return Err("Mask dimensions must match the source atlas".into());
        }
        self.set_mask(ctx, mask);
        Ok(())
    }

    fn set_mask(&mut self, ctx: &egui::Context, mask: GrayImage) {
        let display = texture(
            ctx,
            "Editable paint mask",
            DynamicImage::ImageLuma8(mask.clone()).into_rgba8(),
        );
        self.mask = Some((Arc::new(mask), display));
        self.coverage = None;
    }

    fn load_recipe(&mut self, path: &Path) -> Result<(), String> {
        let size = self
            .recipe
            .as_ref()
            .ok_or("Open the source atlas first")?
            .size;
        let recipe = Recipe::open(path)?;
        recipe.validate(size)?;
        self.recipe = Some(recipe);
        self.redo.clear();
        Ok(())
    }

    fn ready(&self) -> bool {
        self.source.is_some() && self.mask.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.worker.is_some() || self.uv_mask.busy()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn summary(&self) -> Option<String> {
        if let Some((report, _)) = &self.coverage {
            if self.saved.is_none() {
                return Some(format!(
                    "UV mask: {} paintable, {} shared, {} guarded texels",
                    report.paintable_texels, report.shared_texels, report.filter_guard_texels
                ));
            }
        }
        Some(format!(
            "Texture paint: {} strokes, {} pixels changed, export verified",
            self.recipe.as_ref()?.strokes.len(),
            self.saved?
        ))
    }

    fn start(&mut self, ctx: &egui::Context, out: Option<PathBuf>) -> Result<(), String> {
        let source = Arc::clone(&self.source.as_ref().ok_or("Open the source atlas")?.raster);
        let mask = Arc::clone(&self.mask.as_ref().ok_or("Open the grayscale edit mask")?.0);
        let recipe = self.recipe.as_ref().ok_or("Open the source atlas")?.clone();
        self.error = None;
        self.saved = None;
        self.view = View::Painted;
        let (sender, receiver) = mpsc::channel();
        self.worker = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = texturepaint::render(&source, &mask, &recipe).and_then(|image| {
                let saved = out
                    .map(|folder| texturepaint::save(&folder, &source, &mask, &recipe, &image))
                    .transpose()?;
                Ok((image, saved))
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        Ok(())
    }

    fn receive(&mut self, ctx: &egui::Context) {
        if let Some(result) = self.uv_mask.receive() {
            self.error = result
                .and_then(|kit| {
                    let overlay =
                        crate::texturecmd::mask::read_png(&kit.path.join("coverage.png"))?
                            .into_rgba8();
                    self.open(ctx, &kit.path.join("atlas.png"))?;
                    self.load_mask(ctx, &kit.path.join("mask.png"))?;
                    self.coverage = Some((kit.report, texture(ctx, "Atlas UV coverage", overlay)));
                    self.view = View::Coverage;
                    Ok(())
                })
                .err();
        }
        let Some(worker) = &self.worker else { return };
        let result = match worker.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The texture paint worker stopped.".into())
            }
        };
        self.worker = None;
        match result {
            Ok((image, saved)) => {
                self.preview = Some(texture(ctx, "Painted atlas", image.into_rgba8()));
                self.saved = saved;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        let _ = self.show_editor(ctx);
    }

    pub(super) fn show_editor(&mut self, ctx: &egui::Context) -> Option<ScenePaintAction> {
        self.receive(ctx);
        let scene = self.scene_overlay.is_some();
        let mut action = egui::SidePanel::right("atlas paint settings")
            .default_width(266.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .show(ui, |ui| self.controls(ui, ctx))
                    .inner
            })
            .inner
            .map(ScenePaintAction::Export);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if scene && ui.add_enabled(
                    !self.busy() && self.active.is_none(),
                    egui::Button::new("Back to patch"),
                ).clicked() {
                    action = Some(ScenePaintAction::Back);
                }
                ui.heading(if scene { "Scene touchups" } else { "Texture Paint" });
                ui.selectable_value(&mut self.view, View::Source, if scene { "Patch preview" } else { "Original" });
                ui.selectable_value(&mut self.view, View::Painted, "Painted");
                ui.add_enabled_ui(self.mask.is_some(), |ui| {
                    ui.selectable_value(&mut self.view, View::Mask, "Mask")
                });
                if self.coverage.is_some() {
                    ui.selectable_value(&mut self.view, View::Coverage, "UV coverage");
                }
                ui.separator();
                ui.selectable_value(&mut self.zoom, 0.0, "Fit");
                ui.selectable_value(&mut self.zoom, 1.0, "100%");
                ui.selectable_value(&mut self.zoom, 2.0, "200%");
                if scene {
                    ui.checkbox(&mut self.show_scene_overlay, "Patch drift")
                        .on_hover_text("Show drift before brush strokes. The scene export checks drift again after touchups.");
                }
            });
            ui.separator();
            if scene && self.view == View::Mask {
                ui.label("White allows full brush strength. Gray follows the feathered patch edge.");
            }
            if self.view == View::Coverage {
                ui.horizontal_wrapped(|ui| {
                    for (label, color) in [
                        ("Paintable", Color32::from_rgb(43, 175, 145)),
                        ("Shared", Color32::from_rgb(255, 135, 77)),
                        ("Filter guard", Color32::from_rgb(242, 201, 109)),
                    ] {
                        ui.colored_label(color, label);
                    }
                });
            }
            if self.zoom == 0.0 {
                self.canvas(ui, ctx);
            } else {
                egui::ScrollArea::both().show(ui, |ui| self.canvas(ui, ctx));
            }
        });
        action
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Option<PathBuf> {
        let mut scene_export = None;
        ui.add_enabled_ui(!self.busy() && self.active.is_none(), |ui| {
            let scene = self.scene_overlay.is_some();
            if !scene {
                ui.collapsing("UV mask from GLB", |ui| {
                    if let Err(error) = self.uv_mask.show(ui, ctx) {
                        self.error = Some(error);
                    }
                });
                if ui.button("Open source atlas…").clicked() {
                    self.browse(ctx);
                }
                if let Some(source) = &self.source {
                    ui.label(&source.name);
                    if ui.button("Open editable mask…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Grayscale PNG", &["png"])
                            .pick_file()
                        {
                            self.error = self
                                .load_mask(ctx, &path)
                                .and_then(|()| self.start(ctx, None))
                                .err();
                        }
                    }
                }
            }
            if ui
                .add_enabled(self.ready(), egui::Button::new("Open stroke recipe…"))
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Stroke recipe", &["json"])
                    .pick_file()
                {
                    self.error = self
                        .load_recipe(&path)
                        .and_then(|()| self.start(ctx, None))
                        .err();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.cloning, false, "Paint");
                ui.selectable_value(&mut self.cloning, true, "Clone");
                if !self.cloning {
                    ui.color_edit_button_srgb(&mut self.color);
                }
            });
            ui.add(
                egui::DragValue::new(&mut self.radius)
                    .range(0.5..=texturepaint::MAX_RADIUS)
                    .prefix("Radius ")
                    .suffix(" px"),
            );
            ui.add(egui::Slider::new(&mut self.opacity, 0.0..=1.0).text("Opacity"));
            if self.cloning {
                ui.label("Alt-click a clone source, then drag to paint.");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Clone offset");
                    let x = ui.add(egui::DragValue::new(&mut self.offset[0]).prefix("X "));
                    let y = ui.add(egui::DragValue::new(&mut self.offset[1]).prefix("Y "));
                    if x.changed() || y.changed() {
                        self.clone_source = None;
                    }
                });
                if let Some([x, y]) = self.clone_source {
                    ui.label(format!("Source at {x}, {y}"));
                }
            }
            if let Some(recipe) = &mut self.recipe {
                ui.separator();
                ui.label(format!("{} strokes", recipe.strokes.len()));
                let mut changed = false;
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!recipe.strokes.is_empty(), egui::Button::new("Undo"))
                        .clicked()
                    {
                        self.redo
                            .push(recipe.strokes.pop().expect("undo requires a stroke"));
                        changed = true;
                    }
                    if ui
                        .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"))
                        .clicked()
                    {
                        recipe
                            .strokes
                            .push(self.redo.pop().expect("redo requires a stroke"));
                        changed = true;
                    }
                });
                if changed {
                    self.error = self.start(ctx, None).err();
                }
            }
            let export_label = if scene {
                "Export scene…"
            } else {
                "Export paint and recipe…"
            };
            if ui
                .add_enabled(
                    self.ready() && !self.busy(),
                    egui::Button::new(export_label),
                )
                .clicked()
            {
                if let Some(out) = rfd::FileDialog::new()
                    .set_file_name(if scene {
                        "scene-patch"
                    } else {
                        "texture-paint"
                    })
                    .set_title("Choose a new export folder")
                    .save_file()
                {
                    if scene {
                        scene_export = Some(out);
                    } else {
                        self.error = self.start(ctx, Some(out)).err();
                    }
                }
            }
        });
        if self.busy() {
            ui.spinner();
            ui.label(if self.uv_mask.busy() {
                "Measuring UV coverage…"
            } else {
                "Rendering the stroke recipe…"
            });
        }
        if let Some((report, _)) = &self.coverage {
            ui.label(format!("{} paintable texels", report.paintable_texels));
            ui.label(format!(
                "{} shared · {} guarded",
                report.shared_texels, report.filter_guard_texels
            ));
            if !report.blockers.is_empty() {
                ui.collapsing("Overlapping material uses", |ui| {
                    for row in &report.blockers {
                        ui.label(format!(
                            "{} · mesh {} / primitive {}",
                            row.mesh_name.as_deref().unwrap_or("Unnamed"),
                            row.mesh_index,
                            row.primitive_index,
                        ))
                        .on_hover_text(&row.slot);
                    }
                });
            }
        }
        if let Some(pixels) = self.saved {
            ui.label(format!("Export verified · {pixels} pixels changed"));
        }
        if let Some(error) = &self.error {
            ui.colored_label(theme::RED, error);
        }
        scene_export
    }

    fn canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(source) = &self.source else {
            ui.centered_and_justified(|ui| {
                ui.label("Open a source PNG atlas and its grayscale edit mask.")
            });
            return;
        };
        let native = Vec2::new(
            source.raster.pixels.width() as f32,
            source.raster.pixels.height() as f32,
        );
        let scale = if self.zoom == 0.0 {
            (ui.available_width() / native.x)
                .min((ui.available_height() - 20.0) / native.y)
                .clamp(0.01, 3.0)
        } else {
            self.zoom / ctx.pixels_per_point()
        };
        let display = match self.view {
            View::Painted => self.preview.as_ref(),
            View::Mask => self.mask.as_ref().map(|(_, texture)| texture),
            View::Coverage => self.coverage.as_ref().map(|(_, texture)| texture),
            View::Source => None,
        }
        .unwrap_or(&source.texture);
        let editable = self.ready() && self.view == View::Painted && !self.busy();
        let sense = if editable {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(native * scale, sense);
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(31));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.image(display.id(), rect, uv, Color32::WHITE);
        if let Some(overlay) = self.scene_overlay.as_ref().filter(|_| {
            self.show_scene_overlay && matches!(self.view, View::Source | View::Painted)
        }) {
            let point = Vec2::new(overlay.at[0] as f32, overlay.at[1] as f32);
            let size = Vec2::new(overlay.size[0] as f32, overlay.size[1] as f32);
            let placement = Rect::from_min_size(rect.min + point * scale, size * scale);
            painter.image(overlay.texture.id(), placement, uv, Color32::WHITE);
        }
        let convert = |position: Pos2| ((position - rect.min) / scale).clamp(Vec2::ZERO, native);
        let add_sample = |stroke: &mut Stroke, point: Vec2| {
            let last = stroke
                .points
                .last()
                .copied()
                .unwrap_or([f32::NEG_INFINITY, f32::NEG_INFINITY]);
            if (point - Vec2::from(last)).length_sq() >= (stroke.radius * 0.12).max(0.5).powi(2) {
                stroke.points.push([point.x, point.y]);
            }
        };
        if let Some(pointer) = response.hover_pos() {
            let point = convert(pointer);
            ui.label(format!("X {}  Y {} px", point.x as u32, point.y as u32));
            if editable {
                painter.circle_stroke(
                    pointer,
                    self.radius * scale,
                    egui::Stroke::new(1.0, Color32::WHITE),
                );
            }
        }
        if editable {
            if let Some(pointer) = response.interact_pointer_pos() {
                if response.clicked() && self.cloning && ui.input(|i| i.modifiers.alt) {
                    let point = convert(pointer);
                    self.clone_source = Some([point.x as i32, point.y as i32]);
                    return;
                }
                if response.clicked() || response.drag_started() {
                    let start = convert(ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer));
                    let brush = if self.cloning {
                        if let Some(anchor) = self.clone_source.take() {
                            self.offset = [anchor[0] - start.x as i32, anchor[1] - start.y as i32];
                        }
                        Brush::Clone {
                            offset: self.offset,
                        }
                    } else {
                        Brush::Paint { color: self.color }
                    };
                    self.active = Some(Stroke {
                        points: vec![[start.x, start.y]],
                        radius: self.radius,
                        opacity: self.opacity,
                        brush,
                    });
                }
                if let Some(stroke) = &mut self.active {
                    add_sample(stroke, convert(pointer));
                }
            }
            if response.clicked() || response.drag_stopped() {
                if let Some(stroke) = self.active.take() {
                    if let Some(recipe) = &mut self.recipe {
                        recipe.strokes.push(stroke);
                        self.redo.clear();
                        self.error = self.start(ctx, None).err();
                    }
                }
            }
        }
        if let Some(stroke) = &self.active {
            let points = stroke
                .points
                .iter()
                .map(|point| rect.min + Vec2::from(*point) * scale)
                .collect();
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(1.5, Color32::WHITE),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_canvas(page: &mut PaintPage, ctx: &egui::Context, point: Vec2) {
        let mut frame = |events| {
            let mut origin = Pos2::ZERO;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 240.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    origin = ui.next_widget_position();
                    page.canvas(ui, ctx);
                });
            });
            origin
        };
        let origin = frame(Vec::new());
        let pos = origin + point;
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(vec![click(false)]);
    }

    #[test]
    fn scene_canvas_records_full_scene_coordinates_and_brush_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("scene.png");
        let patch = dir.path().join("patch.png");
        let gray = image::Rgba([75, 75, 75, 255]);
        image::RgbaImage::from_pixel(16, 12, gray)
            .save(&source)
            .unwrap();
        let cutout =
            image::RgbaImage::from_raw(3, 1, vec![75, 75, 75, 255, 75, 75, 75, 128, 75, 75, 75, 0])
                .unwrap();
        cutout.save(&patch).unwrap();
        let source = Raster::open(&source).unwrap();
        let patch = Raster::open(&patch).unwrap();
        let preview = scenepatch::render(
            &source,
            &patch,
            &GrayImage::from_pixel(3, 1, image::Luma([255])),
            scenepatch::Settings {
                at: [4, 3],
                strength: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        let ctx = egui::Context::default();
        let overlay = texture(&ctx, "Test overlay", image::RgbaImage::new(3, 1));
        let mut page = PaintPage::for_scene(&ctx, &source, &preview, overlay, None, false).unwrap();
        page.zoom = 1.0;
        page.radius = 0.5;
        page.opacity = 1.0;
        assert_eq!(page.mask.as_ref().unwrap().0.get_pixel(5, 3)[0], 128);
        assert_eq!(page.mask.as_ref().unwrap().0.get_pixel(6, 3)[0], 0);
        assert_eq!(page.mask.as_ref().unwrap().0.get_pixel(3, 3)[0], 0);

        click_canvas(&mut page, &ctx, Vec2::new(5.5, 3.5));
        let stroke = &page.recipe.as_ref().unwrap().strokes[0];
        assert_eq!(stroke.points, vec![[5.5, 3.5]]);
        let (painted, _) = page
            .worker
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let pixels = painted.into_rgba8();
        assert_eq!(pixels.get_pixel(4, 3), &gray);
        assert_eq!(pixels.get_pixel(5, 3).0, [124, 101, 84, 255]);
        assert_eq!(pixels.get_pixel(6, 3), &gray);
    }

    #[test]
    fn canvas_click_records_a_stroke_in_atlas_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("atlas.png");
        let mask = dir.path().join("mask.png");
        image::RgbaImage::from_pixel(16, 12, image::Rgba([39, 52, 64, 255]))
            .save(&source)
            .unwrap();
        GrayImage::from_pixel(16, 12, image::Luma([255]))
            .save(&mask)
            .unwrap();
        let ctx = egui::Context::default();
        let mut page = PaintPage {
            zoom: 1.0,
            radius: 0.5,
            opacity: 1.0,
            ..Default::default()
        };
        page.open(&ctx, &source).unwrap();
        page.load_mask(&ctx, &mask).unwrap();
        click_canvas(&mut page, &ctx, Vec2::new(4.5, 3.5));
        let stroke = &page.recipe.as_ref().unwrap().strokes[0];
        assert_eq!(stroke.points, vec![[4.5, 3.5]]);
        let (preview, _) = page
            .worker
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(preview.into_rgba8().get_pixel(4, 3).0, [172, 127, 93, 255]);
    }
}
