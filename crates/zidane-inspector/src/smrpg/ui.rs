use super::{decode_png, render_model, Catalog, KINDS};
use crate::theme;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Vec2};
use serde_json::Value;
use std::{fs, path::PathBuf, sync::{mpsc, Arc}, time::Duration};
use wb_core::{image_textures, render::Camera, Model, Texture};

enum Preview {
    Model { mesh: Model, maps: Vec<Option<Texture>>, camera: Camera },
    Texture,
}

enum Edit {
    Replace(PathBuf),
    Upscale,
    PreparePaint,
    ApplyPaint(PathBuf),
}

struct Browser {
    catalog: Arc<Catalog>,
    asset: String,
    variant: String,
    variants: Vec<String>,
    category: String,
    filter: String,
    preview: Option<Preview>,
    screen: Option<TextureHandle>,
    sheet: Option<TextureHandle>,
    image: usize,
    name: String,
    target: u32,
    algorithm: String,
    kit: String,
    material: String,
    fresh_uv: bool,
    result: Option<mpsc::Receiver<Result<Value,String>>>,
    fingerprints: Option<([usize;2],[u32;3])>,
    external_event: String,
    status: String,
    error: bool,
}

impl Browser {
    fn load(&mut self, ctx: &egui::Context, asset: String, variant: String) {
        let camera=match &self.preview {
            Some(Preview::Model { camera, .. }) if self.asset==asset => Some(*camera),
            _=>None,
        };
        let result=(|| {
            let selected=self.catalog.get(&asset)?;
            let path=self.catalog.variant_path(selected,&variant)?;
            if selected.kind=="Texture" {
                return Ok::<_,String>(Preview::Texture);
            }
            let mesh=Model::open(&path)?;
            let maps=image_textures(&mesh);
            let mut framed=camera.unwrap_or_else(||Camera::frame(&mesh));
            if camera.is_none() {
                framed.yaw = if selected.kind=="Environment" { 35.0f32.to_radians() } else { -0.28 };
                framed.pitch = if selected.kind=="Environment" { 33.0f32.to_radians() } else { 0.08 };
            }
            Ok(Preview::Model {mesh,maps,camera:framed})
        })();
        match result {
            Ok(preview)=>{
                let is_same=self.asset==asset;
                self.asset=asset;
                self.variant=variant;
                self.variants=self.catalog.variants(self.catalog.get(&self.asset).unwrap());
                self.preview=Some(preview);
                self.screen=None;
                self.fingerprints=None;
                if !is_same || matches!(&self.preview, Some(Preview::Model { mesh, .. }) if self.image >= mesh.images.len()) {
                    self.image=0;
                }
                self.refresh_sheet(ctx);
            }
            Err(err)=>self.message(err,true),
        }
    }

    fn message(&mut self, text: String, error: bool) {
        self.status=text;
        self.error=error;
    }

    fn refresh_sheet(&mut self, ctx: &egui::Context) {
        self.sheet=None;
        let result = match &self.preview {
            Some(Preview::Model { mesh, .. }) => {
                let Some(image) = mesh.images.get(self.image) else {
                    self.message("No embedded textures".into(), false);
                    return;
                };
                decode_png(&image.bytes)
            }
            Some(Preview::Texture) => self.catalog.get(&self.asset).and_then(|asset| {
                let (bytes, _) = self.catalog.paint_selection(asset, &self.variant, 0)?;
                decode_png(&bytes)
            }),
            None => return,
        };
        match result {
            Ok(png)=>{
                let (w,h)=png.dimensions();
                let thumbnail=image::DynamicImage::ImageRgba8(png).thumbnail(1536,1536).to_rgba8();
                let pixels=ColorImage::from_rgba_unmultiplied([thumbnail.width() as usize,thumbnail.height() as usize], thumbnail.as_raw());
                self.sheet=Some(ctx.load_texture("SMRPG texture",pixels,TextureOptions::LINEAR));
                self.message(format!("{w} × {h} texture"),false);
            }
            Err(err)=>self.message(err,true),
        }
    }

    fn show_model(&mut self, ui: &mut egui::Ui) {
        let Some(Preview::Model { mesh,maps,camera })=&mut self.preview else { return; };
        let (rect, response)=ui.allocate_exact_size(ui.available_size(),egui::Sense::drag());
        if response.dragged() {
            let motion=ui.input(|i|i.pointer.delta());
            camera.yaw-=motion.x*0.012;
            camera.pitch=(camera.pitch+motion.y*0.012).clamp(-1.4,1.4);
        }
        if response.hovered() {
            let scale=ui.input(|i|i.smooth_scroll_delta.y);
            if scale!=0.0 { camera.zoom((1.0-scale*0.002).clamp(0.55,1.8)); }
        }
        let px=ui.ctx().pixels_per_point();
        let cap=(940.0/(rect.width()*px).max(1.0)).min(1.0);
        let width=(rect.width()*px*cap).max(40.0) as usize;
        let height=(rect.height()*px*cap).max(40.0) as usize;
        let key=([width,height],[camera.yaw.to_bits(),camera.pitch.to_bits(),camera.dist.to_bits()]);
        if self.fingerprints!=Some(key) {
            if let Ok(frame)=render_model(mesh,maps,*camera,width,height) {
                let color=ColorImage::from_rgba_unmultiplied([width,height],frame.as_raw());
                self.screen=Some(ui.ctx().load_texture("SMRPG orbit",color,TextureOptions::LINEAR));
                self.fingerprints=Some(key);
            }
        }
        if let Some(texture)=&self.screen {
            ui.painter().image(texture.id(),rect, egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),egui::Color32::WHITE);
        }
    }

    fn image_preview(&self,ui: &mut egui::Ui) {
        if let Some(sheet)=&self.sheet {
            let model=matches!(self.preview,Some(Preview::Model {..}));
            let available=if model { Vec2::new(ui.available_width(),ui.available_height().min(345.0).max(140.0)) }
                else { ui.available_size() };
            let original=sheet.size_vec2();
            let factor=(available.x/original.x).min(available.y/original.y).min(1.0);
            ui.add(egui::Image::new((sheet.id(),original*factor)));
        }
    }

    fn begin_edit(&mut self, ctx: &egui::Context, edit: Edit) {
        let catalog=Arc::clone(&self.catalog);
        let id=self.asset.clone();
        let variant=self.variant.clone();
        let output=self.name.trim().to_owned();
        let image=self.image;
        let longest=self.target;
        let algorithm=self.algorithm.clone();
        let kit=self.kit.trim().to_owned();
        let material=self.material.trim().to_owned();
        let fresh_uv=self.fresh_uv;
        let ctx=ctx.clone();
        let (tx,rx)=mpsc::channel();
        self.result=Some(rx);
        self.message("Preparing texture variant…".into(),false);
        std::thread::spawn(move || {
            let result=catalog.get(&id).and_then(|asset| match edit {
                Edit::Replace(path)=>catalog.retexture(asset,&variant,image,&path,&output),
                Edit::Upscale=>catalog.upscale(asset,&variant,image,longest,&algorithm,&output),
                Edit::PreparePaint=>catalog.prepare_paint(asset,&variant,image,&kit,longest,&material,fresh_uv),
                Edit::ApplyPaint(path)=>catalog.apply_paint(asset,&kit,&path,&output),
            });
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }

    fn check_selection(&mut self,ctx: &egui::Context) {
        if let Ok(text)=fs::read_to_string(self.catalog.root.join("view-selection.jsonl")) {
            if let Some(last)=text.lines().last().filter(|last|*last!=self.external_event) {
                if let Ok(event)=serde_json::from_str::<Value>(last) {
                    self.external_event=last.to_owned();
                    if let (Some(asset),Some(variant))=(event["asset"].as_str(),event["variant"].as_str()) {
                        self.load(ctx,asset.to_owned(),variant.to_owned());
                    }
                }
            }
        }
        if let Some(result)=&self.result {
            let message = match result.try_recv() {
                Ok(message) => Some(message),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Texture job stopped before reporting a result".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(message) = message {
                self.result=None;
                match message {
                    Ok(value)=>{
                        if let (Some(asset),Some(variant))=(value["asset"].as_str(),value["variant"].as_str()) {
                            self.load(ctx,asset.to_owned(),variant.to_owned());
                            if let Some(reference)=value["reference"].as_str() {
                                ctx.copy_text(reference.to_owned());
                                self.message("Saved the paint guide and copied its path".into(),false);
                            } else {
                                self.message(format!("Saved {variant}"),false);
                            }
                        }
                    }
                    Err(err)=>self.message(err,true),
                }
            }
        }
    }
}

impl eframe::App for Browser {
    fn update(&mut self,ctx: &egui::Context,_: &mut eframe::Frame) {
        self.check_selection(ctx);
        ctx.request_repaint_after(Duration::from_millis(600));
        egui::TopBottomPanel::top("smrpg-title").show(ctx,|ui| {
            ui.horizontal(|ui| {
                ui.heading("Super Mario RPG");
                if let Ok(asset)=self.catalog.get(&self.asset) { ui.label(&asset.name); }
                let mut selected=self.variant.clone();
                egui::ComboBox::from_id_salt("variant").selected_text(&selected).show_ui(ui,|ui| {
                    for item in &self.variants { ui.selectable_value(&mut selected,item.clone(),item); }
                });
                if selected!=self.variant { self.load(ctx,self.asset.clone(),selected); }
                if self.variant!="stock" && ui.button("View stock").clicked() {
                    self.load(ctx,self.asset.clone(),"stock".into());
                }
            });
        });
        egui::SidePanel::left("smrpg-catalog").default_width(265.).show(ctx,|ui| {
            ui.heading("Assets");
            ui.text_edit_singleline(&mut self.filter);
            egui::ComboBox::from_id_salt("category").selected_text(&self.category).show_ui(ui,|ui| {
                ui.selectable_value(&mut self.category,"All".into(),"All");
                for group in KINDS { ui.selectable_value(&mut self.category,group.to_owned(),group); }
            });
            ui.separator();
            let needle=self.filter.to_lowercase();
            let mut open=None;
            egui::ScrollArea::vertical().show(ui,|ui| {
                for asset in &self.catalog.assets {
                    if (self.category=="All" || asset.kind==self.category)
                        && (asset.name.to_lowercase().contains(&needle) || asset.id.contains(&needle))
                        && ui.selectable_label(self.asset==asset.id,&asset.name).clicked() {
                        open=Some(asset.id.clone());
                    }
                }
            });
            if let Some(asset)=open { self.load(ctx,asset,"stock".into()); }
        });
        egui::SidePanel::right("smrpg-edit").default_width(280.).show(ctx,|ui| {
            ui.heading("Texture");
            let mut selected=self.image;
            if let Some(Preview::Model { mesh, .. })=&self.preview {
                if let Some(image) = mesh.images.get(selected) {
                    egui::ComboBox::from_id_salt("model-image").selected_text(&image.name).show_ui(ui,|ui| {
                        for (index,img) in mesh.images.iter().enumerate() { ui.selectable_value(&mut selected,index,&img.name); }
                    });
                }
            }
            if selected!=self.image { self.image=selected; self.refresh_sheet(ctx); }
            if matches!(self.preview,Some(Preview::Model {..})) { self.image_preview(ui); }
            ui.separator();
            ui.label("New variant name");
            ui.text_edit_singleline(&mut self.name);
            let available=self.result.is_none() && self.sheet.is_some();
            ui.add_enabled_ui(available,|ui|{
                if ui.button("Replace from PNG…").clicked() {
                    if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).pick_file() {
                        self.begin_edit(ctx,Edit::Replace(path));
                    }
                }
                ui.horizontal(|ui|{
                    ui.label("Longest edge");
                    ui.add(egui::DragValue::new(&mut self.target).range(128..=4096).suffix(" px"));
                });
                let has_pbrify=self.catalog.pbrify.is_some() && self.catalog.get(&self.asset).is_ok_and(|asset|asset.map=="color");
                if !has_pbrify { self.algorithm="lanczos".into(); }
                egui::ComboBox::from_id_salt("upscale-model").selected_text(&self.algorithm).show_ui(ui,|ui|{
                    ui.selectable_value(&mut self.algorithm,"lanczos".into(),"Lanczos");
                    if has_pbrify { ui.selectable_value(&mut self.algorithm,"pbrify-v4".into(),"PBRify V4"); }
                });
                if ui.button("Upscale texture").clicked() { self.begin_edit(ctx,Edit::Upscale); }
                ui.collapsing("Paint kit", |ui| {
                    ui.label("Kit name");
                    ui.text_edit_singleline(&mut self.kit);
                    ui.label("Material and paint instructions");
                    ui.text_edit_multiline(&mut self.material);
                    if matches!(self.preview, Some(Preview::Model { .. })) {
                        ui.checkbox(&mut self.fresh_uv, "Create fresh UVs");
                    } else {
                        self.fresh_uv = false;
                    }
                    if ui.button("Export paint guide").clicked() {
                        self.begin_edit(ctx, Edit::PreparePaint);
                    }
                    if ui.button("Apply painted PNG…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).pick_file() {
                            self.begin_edit(ctx, Edit::ApplyPaint(path));
                        }
                    }
                });
            });
            if self.error { ui.colored_label(egui::Color32::LIGHT_RED,&self.status); } else { ui.label(&self.status); }
        });
        egui::CentralPanel::default().show(ctx,|ui|{
            if matches!(self.preview,Some(Preview::Model {..})) { self.show_model(ui); }
            else if matches!(self.preview,Some(Preview::Texture)) { self.image_preview(ui); }
        });
    }
}

pub(super) fn run(catalog: Arc<Catalog>,asset: String,variant: String) -> Result<(),String> {
    let options=eframe::NativeOptions{
        viewport:egui::ViewportBuilder::default().with_inner_size([1440.,870.]).with_min_inner_size([940.,610.]).with_title("GAW · Super Mario RPG"),
        renderer:eframe::Renderer::Wgpu,..Default::default()
    };
    eframe::run_native("gaw-smrpg",options,Box::new(move |env|{
        theme::install(&env.egui_ctx);
        let mut app=Browser {
            catalog,asset:String::new(),variant:String::new(),variants:Vec::new(),category:"All".into(),filter:String::new(),
            preview:None,screen:None,sheet:None,image:0,name:"candidate".into(),target:4096,algorithm:"lanczos".into(),
            kit:"paint-guide".into(),material:String::new(),fresh_uv:false,
            result:None,fingerprints:None,external_event:String::new(),status:String::new(),error:false
        };
        app.load(&env.egui_ctx,asset,variant);
        Ok(Box::new(app))
    })).map_err(|e|e.to_string())
}
