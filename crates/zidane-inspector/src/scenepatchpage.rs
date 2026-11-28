use super::texturepaintpage::{PaintPage, ScenePaintAction};
use crate::scenepatch::{self, Preview, Raster, Settings};
use crate::{texturepaint::Recipe, theme};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use image::{DynamicImage, GrayImage, Luma};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    #[default]
    Source,
    Patch,
    Mask,
    Result,
    Purple,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_placement_size_resizes_mask_and_rejects_invalid_bounds() {
        let files = tempfile::tempdir().unwrap();
        let source = files.path().join("scene.png");
        let patch = files.path().join("patch.png");
        image::RgbaImage::new(6, 5).save(&source).unwrap();
        image::RgbaImage::new(2, 2).save(&patch).unwrap();
        let ctx = egui::Context::default();
        let mut page = PatchPage::new();
        page.open(&ctx, 0, &source).unwrap();
        page.open(&ctx, 1, &patch).unwrap();
        page.settings.at = [1, 1];
        page.mask.as_mut().unwrap().as_mut().fill(255);
        page.set_fit(Some([4, 3])).unwrap();
        assert_eq!(page.mask.as_ref().unwrap().dimensions(), (4, 3));
        assert!(page
            .mask
            .as_ref()
            .unwrap()
            .pixels()
            .all(|weight| weight[0] == 255));
        assert!(page.set_fit(Some([u32::MAX, 3])).is_err());
        assert_eq!(page.settings.fit, Some([4, 3]));
        page.set_fit(None).unwrap();
        assert_eq!(page.mask.as_ref().unwrap().dimensions(), (2, 2));
    }
}

struct Layer {
    name: String,
    raster: Arc<Raster>,
    texture: egui::TextureHandle,
}

struct SavedScene {
    path: PathBuf,
    changed_pixels: u64,
}

type JobResult = Result<(Arc<Preview>, Option<SavedScene>), String>;

struct ResultView {
    preview: Arc<Preview>,
    image: egui::TextureHandle,
    purple: egui::TextureHandle,
}

#[derive(Default)]
pub(super) struct PatchPage {
    layers: [Option<Layer>; 2],
    mask: Option<GrayImage>,
    mask_texture: Option<egui::TextureHandle>,
    settings: Settings,
    fit_text: String,
    samples: [String; 2],
    view: View,
    one_to_one: bool,
    light_matte: bool,
    brush: u32,
    opacity: u8,
    erase: bool,
    last_point: Option<Pos2>,
    worker: Option<mpsc::Receiver<JobResult>>,
    result: Option<ResultView>,
    error: Option<String>,
    saved: Option<SavedScene>,
    touchup: Option<Recipe>,
    editor: Option<PaintPage>,
    open_touchup: bool,
}

pub(super) fn texture(ctx: &egui::Context, name: &str, image: image::RgbaImage) -> egui::TextureHandle {
    let limit = ctx.input(|input| input.max_texture_side).min(8192) as u32;
    let size = image.width().max(image.height());
    let image = if size > limit {
        let ratio = f64::from(limit) / f64::from(size);
        let scale = |n| (f64::from(n) * ratio).round().max(1.0) as u32;
        image::imageops::resize(
            &image,
            scale(image.width()),
            scale(image.height()),
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    ctx.load_texture(
        name,
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::NEAREST,
    )
}

impl PatchPage {
    pub(super) fn new() -> Self {
        Self {
            brush: 24,
            opacity: 255,
            ..Self::default()
        }
    }

    pub(super) fn startup(
        &mut self,
        ctx: &egui::Context,
        args: &crate::Args,
    ) -> Result<(), String> {
        self.settings = Settings::from_args(args)?;
        if let Some(size) = self.settings.fit {
            self.fit_text = size.map(|value| value.to_string()).join(",");
        }
        for (field, rect) in self
            .samples
            .iter_mut()
            .zip([self.settings.source_sample, self.settings.patch_sample])
        {
            if let Some(rect) = rect {
                *field = rect.map(|v| v.to_string()).join(",");
            }
        }
        for (i, flag) in ["--patch-source", "--patch-image"].into_iter().enumerate() {
            if let Some(path) = args.opt(flag) {
                self.open(ctx, i, Path::new(path))?;
            }
        }
        if let Some(path) = args.opt("--mask") {
            self.load_mask(Path::new(path))?;
        }
        self.touchup = scenepatch::touchup_recipe(args)?;
        if let Some(recipe) = &self.touchup {
            let (width, height) = self.scene_size();
            recipe.validate([width, height])?;
        }
        self.open_touchup = args.flag("--patch-touchup") || self.touchup.is_some();
        let out = args.opt("--patch-out").map(PathBuf::from);
        if out.is_some() || self.open_touchup || args.flag("--patch-preview") {
            self.start(ctx, out, false)?;
            if args.flag("--patch-purple-map") {
                self.view = View::Purple;
            }
        }
        Ok(())
    }

    fn invalidate(&mut self) {
        self.result = None;
        self.saved = None;
        self.error = None;
        if matches!(self.view, View::Result | View::Purple) {
            self.view = View::Source;
        }
    }

    fn open(&mut self, ctx: &egui::Context, i: usize, path: &Path) -> Result<(), String> {
        let raster = Arc::new(Raster::open(path)?);
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let size = match (i, self.settings.fit) {
            (1, Some([width, height])) => {
                scenepatch::validate_placement(
                    self.settings.at,
                    (width, height),
                    self.scene_size(),
                )?;
                (width, height)
            }
            _ => raster.pixels.dimensions(),
        };
        let tex = texture(
            ctx,
            &name,
            DynamicImage::ImageRgba16(raster.pixels.clone()).into_rgba8(),
        );
        self.layers[i] = Some(Layer {
            name,
            raster,
            texture: tex,
        });
        self.invalidate();
        if i == 0 {
            self.touchup = None;
        }
        if i == 1
            && self
                .mask
                .as_ref()
                .is_none_or(|mask| mask.dimensions() != size)
        {
            self.mask = Some(GrayImage::new(size.0, size.1));
            self.mask_texture = None;
        }
        Ok(())
    }

    pub(super) fn browse(&mut self, ctx: &egui::Context, layer: usize) {
        if self.busy() || self.editor.is_some() {
            return;
        }
        let titles = ["Open source scene PNG", "Open replacement PNG"];
        if let Some(path) = rfd::FileDialog::new()
            .set_title(titles[layer])
            .add_filter("PNG", &["png"])
            .pick_file()
        {
            self.error = self.open(ctx, layer, &path).err();
        }
    }

    fn scene_size(&self) -> (u32, u32) {
        self.layers[0]
            .as_ref()
            .map_or((0, 0), |scene| scene.raster.pixels.dimensions())
    }

    fn set_fit(&mut self, fit: Option<[u32; 2]>) -> Result<(), String> {
        let patch = self.layers[1].as_ref().ok_or("Open a replacement first")?;
        let size = if let Some([width, height]) = fit {
            scenepatch::validate_placement(self.settings.at, (width, height), self.scene_size())?;
            (width, height)
        } else {
            patch.raster.pixels.dimensions()
        };
        if let Some(mask) = &self.mask {
            if mask.dimensions() != size {
                self.mask = Some(image::imageops::resize(
                    mask,
                    size.0,
                    size.1,
                    image::imageops::FilterType::Triangle,
                ));
                self.mask_texture = None;
            }
        }
        self.settings.fit = fit;
        self.fit_text = fit.map_or_else(String::new, |v| v.map(|n| n.to_string()).join(","));
        self.invalidate();
        Ok(())
    }

    fn load_mask(&mut self, path: &Path) -> Result<(), String> {
        let size = self
            .mask
            .as_ref()
            .ok_or("Open a replacement first")?
            .dimensions();
        let image = scenepatch::open_mask(path)?;
        let image = scenepatch::placed_mask(&image, self.scene_size(), self.settings.at, size)?;
        self.invalidate();
        self.mask = Some(image);
        self.mask_texture = None;
        self.view = View::Mask;
        Ok(())
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        out: Option<PathBuf>,
        export_only: bool,
    ) -> Result<(), String> {
        let [Some(scene), Some(patch)] = &self.layers else {
            return Err("Open a scene and a replacement PNG".into());
        };
        let source = scene.raster.clone();
        let patch = patch.raster.clone();
        let mask = self.mask.clone().ok_or("Import or paint a mask")?;
        let mut settings = self.settings;
        let parse = |text: &str| {
            (!text.trim().is_empty())
                .then(|| scenepatch::coordinates(text))
                .transpose()
        };
        settings.source_sample = parse(&self.samples[0])?;
        settings.patch_sample = parse(&self.samples[1])?;
        let previous = if export_only {
            Some(
                self.result
                    .as_ref()
                    .ok_or("Preview the current patch before exporting")?
                    .preview
                    .clone(),
            )
        } else {
            None
        };
        let touchup = if out.is_some() { self.touchup.clone() } else { None };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let preview = match previous {
                    Some(preview) => preview,
                    None => Arc::new(scenepatch::render(&source, &patch, &mask, settings)?),
                };
                let saved = out
                    .map(|path| {
                        let changed_pixels = scenepatch::save(&path, &source, &preview, touchup.as_ref())?;
                        Ok::<_, String>(SavedScene { path, changed_pixels })
                    })
                    .transpose()?;
                Ok((preview, saved))
            })();
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker = Some(receiver);
        self.error = None;
        Ok(())
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        let result = match worker.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The patch job stopped before returning a result".into())
            }
        };
        self.worker = None;
        match result {
            Ok((preview, saved)) => {
                if self
                    .result
                    .as_ref()
                    .is_none_or(|prior| !Arc::ptr_eq(&prior.preview, &preview))
                {
                    let image = texture(ctx, "Scene patch preview", preview.image.to_rgba8());
                    let map = &preview.purple_map;
                    let overlay = image::RgbaImage::from_fn(map.width(), map.height(), |x, y| {
                        let weight = map.get_pixel(x, y)[0];
                        image::Rgba([255, 153, 65, if weight == 0 { 0 } else { 96 + weight / 2 }])
                    });
                    let purple = texture(ctx, "Purple drift overlay", overlay);
                    self.result = Some(ResultView { preview, image, purple });
                }
                self.saved = saved;
                if self.view != View::Purple {
                    self.view = View::Result;
                }
                if std::mem::take(&mut self.open_touchup) {
                    self.error = self.edit_touchup(ctx).err();
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn edit_touchup(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let result = self.result.as_ref().ok_or("Preview the patch first")?;
        let source = &self.layers[0].as_ref().ok_or("Open the source scene")?.raster;
        self.editor = Some(PaintPage::for_scene(
            ctx,
            source,
            &result.preview,
            result.purple.clone(),
            self.touchup.clone(),
            self.view == View::Purple,
        )?);
        Ok(())
    }

    pub(super) fn busy(&self) -> bool {
        self.worker.is_some() || self.editor.as_ref().is_some_and(PaintPage::busy)
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| self.editor.as_ref().and_then(PaintPage::error))
    }

    pub(super) fn summary(&self) -> Option<String> {
        let report = &self.result.as_ref()?.preview.report;
        Some(format!(
            "scene patch: {} pixels changed, {} protected; export {}",
            self.saved.as_ref().map_or(report.changed_pixels, |saved| saved.changed_pixels),
            report.protected_pixels,
            if self.saved.is_some() {
                "verified"
            } else {
                "pending"
            }
        ))
    }

    fn controls(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("scene-patch-controls").resizable(false).default_width(294.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    ui.heading("Layers");
                    for (index, label) in ["Source", "Replacement"].into_iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.button(format!("Open {label}…")).clicked() {
                                self.browse(ctx, index);
                            }
                            if let Some(layer) = &self.layers[index] {
                                ui.add(egui::Label::new(&layer.name).truncate()).on_hover_text(&layer.name);
                            }
                        });
                    }
                    ui.separator();
                    ui.heading("Placement");
                    ui.horizontal(|ui| {
                        let x = ui.add(egui::DragValue::new(&mut self.settings.at[0]).prefix("X ").suffix(" px"));
                        let y = ui.add(egui::DragValue::new(&mut self.settings.at[1]).prefix("Y ").suffix(" px"));
                        if x.changed() || y.changed() { self.invalidate(); }
                    });
                    ui.add_enabled_ui(self.layers.iter().all(Option::is_some), |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.fit_text).desired_width(84.0)
                                .hint_text("Width,height"))
                                .on_hover_text("Enter the exact placed width and height in pixels");
                            if ui.button("Set size").clicked() {
                                self.error = scenepatch::coordinates(&self.fit_text)
                                    .and_then(|size| self.set_fit(Some(size))).err();
                            }
                            if ui.add_enabled(self.settings.fit.is_some(), egui::Button::new("Reset")).clicked() {
                                self.error = self.set_fit(None).err();
                            }
                        });
                    });
                    if let Some(mask) = &self.mask {
                        ui.label(format!("Placed size {} × {} px", mask.width(), mask.height()));
                    }
                    ui.separator();
                    ui.heading("Mask");
                    ui.add_enabled_ui(self.layers[1].is_some(), |ui| {
                        ui.horizontal(|ui| {
                            if ui.button("Import…").clicked() {
                                if let Some(path) = rfd::FileDialog::new().add_filter("Grayscale PNG", &["png"]).pick_file() {
                                    self.error = self.load_mask(&path).err();
                                }
                            }
                            for (label, value) in [("Fill", 255), ("Clear", 0)] {
                                if ui.button(label).clicked() {
                                    if let Some(mask) = &mut self.mask { mask.as_mut().fill(value); }
                                    self.mask_texture = None;
                                    self.invalidate();
                                    self.view = View::Mask;
                                }
                            }
                        });
                        if self.view == View::Mask {
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut self.erase, false, "Paint");
                                ui.selectable_value(&mut self.erase, true, "Erase");
                                ui.add(egui::DragValue::new(&mut self.brush).range(1..=256).prefix("Radius ").suffix(" px"));
                            });
                            if !self.erase {
                                ui.add(egui::Slider::new(&mut self.opacity, 1..=255).text("Mask weight"));
                            }
                        }
                    });
                    ui.separator();
                    ui.heading("Color match");
                    if ui.add(egui::Slider::new(&mut self.settings.strength, 0.0..=1.0)
                        .max_decimals(2).text("Strength")).changed()
                    {
                        self.invalidate();
                    }
                    ui.collapsing("Choose color samples", |ui| {
                        ui.label("Choose the same material in each image. Enter X, Y, width, height in pixels.");
                        for (i, label) in ["Source sample", "Replacement sample"].into_iter().enumerate() {
                            ui.label(label);
                            if ui.add(egui::TextEdit::singleline(&mut self.samples[i]).hint_text("Automatic")).changed() {
                                self.invalidate();
                            }
                        }
                    });
                    if ui.add(egui::DragValue::new(&mut self.settings.defringe)
                        .range(0..=scenepatch::MAX_DEFRINGE).prefix("Defringe radius ").suffix(" px"))
                        .on_hover_text("Clean partially transparent pixels near opaque replacement color. Radius is in input pixels. Zero keeps the edge colors.")
                        .changed()
                    {
                        self.invalidate();
                    }
                    if ui.add(egui::Slider::new(&mut self.settings.purple_strength, 0.0..=1.0)
                        .max_decimals(2).text("Purple reduction"))
                        .on_hover_text("For excess purple compared with the original at the same pixel. Review deliberate color changes in the drift view.")
                        .changed()
                    {
                        self.invalidate();
                    }
                    ui.separator();
                    if ui.add_enabled(self.result.is_some(), egui::Button::new("Paint or clone touchups")).clicked() {
                        self.error = self.edit_touchup(ctx).err();
                    }
                    if let Some(recipe) = &self.touchup {
                        ui.label(format!("{} touchup strokes included in export", recipe.strokes.len()));
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(self.layers.iter().all(Option::is_some), egui::Button::new("Preview patch")).clicked() {
                            self.error = self.start(ctx, None, false).err();
                        }
                        if ui.add_enabled(self.result.is_some(), egui::Button::new("Export…")).clicked() {
                            if let Some(path) = rfd::FileDialog::new().set_title("New export folder").set_file_name("scene-patch").save_file() {
                                self.error = self.start(ctx, Some(path), true).err();
                            }
                        }
                    });
                });
                if self.busy() {
                    ui.label("Processing scene patch…");
                    ui.spinner();
                }
                if let Some(result) = &self.result {
                    let report = &result.preview.report;
                    ui.separator();
                    ui.label(format!("{} pixels changed", report.changed_pixels));
                    ui.label(format!("{} pixels protected", report.protected_pixels));
                    let [a, b] = report.chroma_shift_ab;
                    ui.label(format!("Chroma adjustment a* {a:+.1}   b* {b:+.1}"));
                    if report.settings.defringe != 0 {
                        ui.label(format!("{} edge pixels cleaned", report.edge_pixels_cleaned));
                    }
                    let drift = &report.purple_drift;
                    ui.label(format!("Purple drift: {} → {} px", drift.before_pixels, drift.after_pixels))
                        .on_hover_text("Counts compare the fitted blend before color correction and the finished result with the original.");
                    if drift.before_feathered_pixels > 0 || drift.after_feathered_pixels > 0 {
                        ui.label(format!("Feathered pixels: {} → {}", drift.before_feathered_pixels, drift.after_feathered_pixels))
                            .on_hover_text("Purple drift on pixels with partial mask weight or replacement alpha.");
                    }
                }
                if let Some(saved) = &self.saved {
                    ui.label(format!("Export verified · {} pixels changed", saved.changed_pixels))
                        .on_hover_text(saved.path.display().to_string());
                }
                if let Some(error) = &self.error {
                    ui.colored_label(theme::RED, error);
                }
            });
        });
    }

    fn paint(&mut self, point: Pos2, dragging: bool) {
        let Some(mask) = &mut self.mask else { return };
        let radius = self.brush.max(1) as f32;
        let previous = self.last_point.unwrap_or(point);
        let steps = ((point.distance(previous) / (radius * 0.4)).ceil() as usize).max(1);
        let value = if self.erase { 0 } else { self.opacity };
        for step in 0..=steps {
            let center = previous.lerp(point, step as f32 / steps as f32);
            let left = ((center.x - radius).floor() as u32).min(mask.width());
            let top = ((center.y - radius).floor() as u32).min(mask.height());
            let right = ((center.x + radius).ceil() as u32).min(mask.width());
            let bottom = ((center.y + radius).ceil() as u32).min(mask.height());
            for y in top..bottom {
                for x in left..right {
                    if center.distance_sq(Pos2::new(x as f32 + 0.5, y as f32 + 0.5))
                        <= radius * radius
                    {
                        mask.put_pixel(x, y, Luma([value]));
                    }
                }
            }
        }
        self.last_point = dragging.then_some(point);
        self.mask_texture = None;
        self.invalidate();
    }

    fn canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let index = usize::from(self.view == View::Patch);
        let Some(layer) = &self.layers[index] else {
            ui.centered_and_justified(|ui| ui.label("Open a source scene and a replacement PNG."));
            return;
        };
        let native = Vec2::new(
            layer.raster.pixels.width() as f32,
            layer.raster.pixels.height() as f32,
        );
        let id = if matches!(self.view, View::Result | View::Purple) {
            self.result
                .as_ref()
                .map(|result| result.image.id())
                .unwrap_or_else(|| layer.texture.id())
        } else {
            layer.texture.id()
        };
        let fit = (ui.available_width() / native.x).min((ui.available_height() - 24.0) / native.y);
        let scale = if self.one_to_one {
            1.0 / ctx.pixels_per_point()
        } else {
            fit.clamp(0.01, 2.0)
        };
        let (display, response) = ui.allocate_exact_size(native * scale, Sense::click_and_drag());
        let matte = if self.light_matte {
            Color32::from_gray(220)
        } else {
            Color32::from_gray(28)
        };
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().rect_filled(display, 0.0, matte);
        ui.painter().image(id, display, uv, Color32::WHITE);
        if let Some(pointer) = response.hover_pos() {
            let point = (pointer - display.min) / scale;
            ui.label(format!("X {}   Y {} px", point.x as u32, point.y as u32));
        }
        if index != 0 {
            return;
        }
        let Some(mask) = &self.mask else { return };
        let at = self.settings.at;
        let placement = Rect::from_min_size(
            display.min + Vec2::new(at[0] as f32, at[1] as f32) * scale,
            Vec2::new(mask.width() as f32, mask.height() as f32) * scale,
        );
        if self.view == View::Purple {
            if let Some(result) = &self.result {
                ui.painter().image(result.purple.id(), placement, uv, Color32::WHITE);
            }
        }
        if self.view == View::Mask {
            if self.mask_texture.is_none() {
                let step = mask.width().max(mask.height()).div_ceil(1280);
                let overlay = image::RgbaImage::from_fn(
                    mask.width().div_ceil(step),
                    mask.height().div_ceil(step),
                    |x, y| {
                        image::Rgba([
                            50,
                            205,
                            200,
                            (u16::from(mask.get_pixel(x * step, y * step)[0]) * 156 / 255) as u8,
                        ])
                    },
                );
                self.mask_texture = Some(texture(ctx, "Scene mask", overlay));
            }
            let painter = ui
                .painter()
                .with_clip_rect(display.intersect(ui.clip_rect()));
            painter.image(
                self.mask_texture.as_ref().unwrap().id(),
                placement,
                uv,
                Color32::WHITE,
            );
            painter.rect_stroke(
                placement,
                0.0,
                Stroke::new(1.5, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
            if let Some(pos) = response.hover_pos().filter(|p| placement.contains(*p)) {
                painter.circle_stroke(
                    pos,
                    self.brush.max(1) as f32 * scale,
                    Stroke::new(1.3, Color32::WHITE),
                );
            }
            let pressed = response.clicked() || response.dragged();
            if !self.busy() && pressed {
                if let Some(pos) = response
                    .interact_pointer_pos()
                    .filter(|p| placement.contains(*p) && display.contains(*p))
                {
                    self.paint(
                        Pos2::ZERO + (pos - placement.min) / scale,
                        response.dragged(),
                    );
                    ctx.request_repaint();
                } else {
                    self.last_point = None;
                }
            } else {
                self.last_point = None;
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        self.receive(ctx);
        if let Some(editor) = &mut self.editor {
            if let Some(action) = editor.show_editor(ctx) {
                self.touchup = self.editor.take().and_then(PaintPage::into_recipe)
                    .filter(|recipe| !recipe.strokes.is_empty());
                self.saved = None;
                if let ScenePaintAction::Export(path) = action {
                    self.error = self.start(ctx, Some(path), true).err();
                }
            }
            return;
        }
        self.controls(ctx);
        let native = self.layers[usize::from(self.view == View::Patch)]
            .as_ref()
            .is_some_and(|layer| {
                layer.texture.size()
                    == [
                        layer.raster.pixels.width() as usize,
                        layer.raster.pixels.height() as usize,
                    ]
            });
        if !native {
            self.one_to_one = false;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Scene Patch");
                for (view, label, enabled) in [
                    (View::Source, "Before", true),
                    (View::Patch, "Replacement", self.layers[1].is_some()),
                    (View::Mask, "Mask", self.mask.is_some()),
                    (View::Result, if self.touchup.is_some() { "Patch preview" } else { "Result" }, self.result.is_some()),
                    (View::Purple, "Purple drift", self.result.is_some()),
                ] {
                    ui.add_enabled_ui(enabled, |ui| { ui.selectable_value(&mut self.view, view, label); });
                }
                ui.separator();
                ui.selectable_value(&mut self.one_to_one, false, "Fit");
                ui.add_enabled_ui(native, |ui| { ui.selectable_value(&mut self.one_to_one, true, "100%"); });
                ui.selectable_value(&mut self.light_matte, false, "Dark matte");
                ui.selectable_value(&mut self.light_matte, true, "Light matte");
            });
            ui.separator();
            if self.view == View::Mask {
                ui.label("Paint the selection inside the replacement outline. White in the mask applies the full patch.");
            }
            if self.view == View::Purple {
                ui.label("Orange marks remaining purple drift from the original.");
            }
            if self.one_to_one {
                egui::ScrollArea::both().show(ui, |ui| self.canvas(ui, ctx));
            } else {
                self.canvas(ui, ctx);
            }
        });
    }
}
