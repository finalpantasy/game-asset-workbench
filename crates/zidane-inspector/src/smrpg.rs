//! Local model and texture catalog for Super Mario RPG.
use crate::{theme, Args};
use image::{imageops::FilterType, DynamicImage, ImageFormat, RgbaImage};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Cursor, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wb_core::{image_textures, render, swap, Model};

pub const USAGE: &str = "  gaw smrpg --catalog FILE [--asset ID] [--variant NAME] [--screenshot NEW.png]
      Browse the local Super Mario RPG models and texture maps, or render one asset headlessly.
  gaw smrpg --catalog FILE --mcp
      Run the local stdio MCP server for the same catalog and its texture variants.";

const KINDS: [&str; 4] = ["Character", "Item", "Environment", "Texture"];

#[derive(Clone)]
struct Asset {
    id: String,
    name: String,
    kind: String,
    path: PathBuf,
    map: String,
}

struct Catalog {
    root: PathBuf,
    assets: Vec<Asset>,
    pbrify: Option<[PathBuf; 3]>,
}

fn string<'a>(v: &'a Value, name: &str) -> Result<&'a str, String> {
    v[name].as_str().ok_or_else(|| format!("{name} must be a string"))
}

fn short_id(id: &str) -> Result<&str, String> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return Err(format!("Invalid ID or variant name: {id}"));
    }
    Ok(id)
}

fn safe_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let p = Path::new(relative);
    if p.as_os_str().is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("Use a path relative to the configured directory".into());
    }
    let path = root.join(p).canonicalize().map_err(|e| format!("{relative}: {e}"))?;
    if !path.starts_with(root) {
        return Err("Path is outside the configured directory".into());
    }
    Ok(path)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)
        .map_err(|e| format!("{}: {e}. Choose a new output name.", path.display()))?;
    file.write_all(bytes).map_err(|e| e.to_string())
}

fn encode_png(image: RgbaImage) -> Result<Vec<u8>, String> {
    let mut buffer = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image).write_to(&mut buffer, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(buffer.into_inner())
}

fn decode_png(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory_with_format(bytes, ImageFormat::Png).map(|p| p.to_rgba8()).map_err(|e| e.to_string())
}

impl Catalog {
    fn open(file: &Path) -> Result<Self, String> {
        let file = file.canonicalize().map_err(|e| format!("{}: {e}", file.display()))?;
        let root = file.parent().ok_or("Catalog must have a parent directory")?.to_owned();
        let data: Value = serde_json::from_slice(&fs::read(&file).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if data["game"] != "smrpg" || data["version"] != 1 {
            return Err("Expected a Super Mario RPG catalog, version 1".into());
        }
        let mut assets = Vec::new();
        let mut ids = HashSet::new();
        for item in data["assets"].as_array().ok_or("Catalog has no assets array")? {
            let id = short_id(string(item, "id")?)?.to_owned();
            let kind = string(item, "kind")?;
            let map = item["map"].as_str().unwrap_or("color");
            if !ids.insert(id.clone()) || !KINDS.contains(&kind) {
                return Err(format!("{id}: duplicate ID or unknown asset category"));
            }
            let path = safe_path(&root, string(item, "file")?)?;
            let extension = if kind == "Texture" { "png" } else { "glb" };
            if !path.is_file() || path.extension().and_then(|x| x.to_str()) != Some(extension) {
                return Err(format!("{id}: expected a local {extension} file"));
            }
            assets.push(Asset { id, name: string(item, "name")?.into(), kind: kind.into(), path, map: map.into() });
        }
        if assets.is_empty() {
            return Err("Catalog is empty".into());
        }
        let pbrify = (|| Some([
            std::env::var_os("GAW_PBRIFY_PYTHON").map(PathBuf::from)?,
            std::env::var_os("GAW_PBRIFY_RUNNER").map(PathBuf::from)?,
            std::env::var_os("GAW_PBRIFY_MODEL").map(PathBuf::from)?,
        ]))().filter(|paths| paths.iter().all(|p| p.is_absolute() && p.is_file()));
        Ok(Self { root, assets, pbrify })
    }

    fn get(&self, id: &str) -> Result<&Asset, String> {
        self.assets.iter().find(|a| a.id == id).ok_or_else(|| format!("Unknown asset {id}"))
    }

    fn edit_dir(&self, asset: &Asset) -> Result<PathBuf, String> {
        let mut parent = self.root.clone();
        for child in ["variants", asset.id.as_str()] {
            let directory = parent.join(child);
            match fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
            parent = safe_path(&parent, child)?;
            if !parent.is_dir() {
                return Err("Variant path must be a directory".into());
            }
        }
        Ok(parent)
    }

    fn variant_path(&self, asset: &Asset, variant: &str) -> Result<PathBuf, String> {
        short_id(variant)?;
        if variant == "stock" {
            return Ok(asset.path.clone());
        }
        let extension = asset.path.extension().and_then(|x| x.to_str()).unwrap_or("");
        safe_path(&self.root, &format!("variants/{}/{variant}.{extension}", asset.id))
    }

    fn variants(&self, asset: &Asset) -> Vec<String> {
        let mut names = vec!["stock".to_owned()];
        let folder = format!("variants/{}", asset.id);
        if let Ok(dir) = safe_path(&self.root, &folder) {
            if let Ok(items) = fs::read_dir(dir) {
                let mut others: Vec<_> = items.flatten().filter_map(|entry| {
                    let path = entry.path();
                    let name = path.file_stem()?.to_str()?;
                    (path.extension() == asset.path.extension() && short_id(name).is_ok() && name != "stock")
                        .then(|| name.to_owned())
                }).collect();
                others.sort();
                names.extend(others);
            }
        }
        names
    }

    fn select(&self, asset: &Asset, variant: &str) -> Result<Value, String> {
        let path = self.variant_path(asset, variant)?;
        let event = json!({"asset":asset.id,"variant":variant,"time":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()});
        let record = self.root.join("view-selection.jsonl");
        if record.exists() {
            safe_path(&self.root, "view-selection.jsonl")?;
        }
        let mut output = OpenOptions::new().create(true).append(true).open(&record).map_err(|e| e.to_string())?;
        let mut line = serde_json::to_vec(&event).map_err(|e| e.to_string())?;
        line.push(b'\n');
        output.write_all(&line).map_err(|e| e.to_string())?;
        Ok(json!({"asset":asset.id,"variant":variant,"file":path}))
    }

    fn paint_selection(&self, asset: &Asset, variant: &str, image_index: usize) -> Result<(Vec<u8>, Option<Model>), String> {
        let path = self.variant_path(asset, variant)?;
        if asset.kind == "Texture" {
            if image_index != 0 {
                return Err("A standalone texture has image index 0".into());
            }
            return Ok((fs::read(path).map_err(|e| e.to_string())?, None));
        }
        let model = Model::open(&path)?;
        let entry = model.images.get(image_index).ok_or("Model image index does not exist")?;
        Ok((entry.bytes.clone(), Some(model)))
    }

    fn save_paint(&self, asset: &Asset, model: Option<Model>, index: usize, png: Vec<u8>, variant: &str) -> Result<Value, String> {
        short_id(variant)?;
        if variant == "stock" {
            return Err("Give the edited texture a new variant name".into());
        }
        let extension = asset.path.extension().and_then(|x| x.to_str()).unwrap_or("");
        let path = self.edit_dir(asset)?.join(format!("{variant}.{extension}"));
        let size = decode_png(&png)?.dimensions();
        if let Some(model) = model {
            let image = model.images.get(index).ok_or("Model image index does not exist")?;
            let changed = swap::swap(&model, &image.name, &png)?;
            swap::verify(&model, &changed.bytes, index, &png)?;
            write_new(&path, &changed.bytes)?;
        } else {
            write_new(&path, &png)?;
        }
        Ok(json!({"asset":asset.id,"variant":variant,"image":index,"width":size.0,"height":size.1,"file":path}))
    }

    fn retexture(&self, asset: &Asset, from: &str, index: usize, replacement: &Path, variant: &str) -> Result<Value, String> {
        let (old, model) = self.paint_selection(asset, from, index)?;
        let png = fs::read(replacement).map_err(|e| format!("{}: {e}",replacement.display()))?;
        let (w,h) = decode_png(&old)?.dimensions();
        let (rw,rh) = decode_png(&png)?.dimensions();
        if u64::from(w) * u64::from(rh) != u64::from(h) * u64::from(rw) {
            return Err(format!("Texture must keep the {w} Ã— {h} aspect ratio"));
        }
        self.save_paint(asset, model, index, png, variant)
    }

    fn upscale(&self, asset: &Asset, from: &str, index: usize, longest: u32, model_name: &str, variant: &str) -> Result<Value, String> {
        let (old, model) = self.paint_selection(asset, from, index)?;
        let orig = decode_png(&old)?;
        let (w,h) = orig.dimensions();
        if !(w.max(h)..=4096).contains(&longest) || longest == w.max(h) {
            return Err("Choose a resolution above the input and at most 4096 pixels on its longest side".into());
        }
        let width = ((u64::from(w)*u64::from(longest)+u64::from(w.max(h))/2)/u64::from(w.max(h))).max(1) as u32;
        let height = ((u64::from(h)*u64::from(longest)+u64::from(w.max(h))/2)/u64::from(w.max(h))).max(1) as u32;
        let png = match model_name {
            "lanczos" => encode_png(image::imageops::resize(&orig,width,height,FilterType::Lanczos3))?,
            "pbrify-v4" if asset.map != "color" => return Err("Use channel-wise Lanczos for normal, mask, and lighting maps".into()),
            "pbrify-v4" => self.ai_upscale(asset,&old,width,height)?,
            _ => return Err("Choose pbrify-v4 or lanczos".into()),
        };
        self.save_paint(asset, model, index, png, variant)
    }

    fn ai_upscale(&self, asset: &Asset, png: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
        let [python, runner, weights] = self.pbrify.as_ref().ok_or("PBRify V4 is not configured for this GAW process")?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
        let job = self.edit_dir(asset)?.join(format!("pbrify-{}-{stamp}", std::process::id()));
        fs::create_dir(&job).map_err(|e|e.to_string())?;
        let input = job.join("input.png");
        let output = job.join("output.png");
        let log = job.join("run.log");
        write_new(&input,png)?;
        let log_file = OpenOptions::new().write(true).create_new(true).open(&log).map_err(|e|e.to_string())?;
        let mut command = Command::new(python);
        command.arg(runner).arg(weights).arg(&input).arg(&output).arg(width.to_string()).arg(height.to_string())
            .stdout(log_file.try_clone().map_err(|e|e.to_string())?).stderr(log_file);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08004000);
        }
        let mut child = command.spawn().map_err(|e| format!("Start PBRify: {e}"))?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(|e|e.to_string())? {
                if !status.success() {
                    return Err(format!("PBRify failed. See {}",log.display()));
                }
                break;
            }
            if start.elapsed() >= Duration::from_secs(540) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("PBRify did not finish within nine minutes".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let result=fs::read(output).map_err(|e|e.to_string())?;
        if decode_png(&result)?.dimensions() != (width,height) {
            return Err("PBRify returned an unexpected image size".into());
        }
        Ok(result)
    }
}

fn render_model(model: &Model, textures: &[Option<wb_core::Texture>], cam: render::Camera, w: usize, h: usize) -> Result<RgbaImage,String> {
    let options=render::Options { cam,w,h,background:theme::VIEW_BG,filter:render::Filter::Smooth,positions:None };
    RgbaImage::from_raw(w as u32,h as u32,render::render(model,textures,&options,&|_,_|None).rgba).ok_or("Invalid render buffer".into())
}

fn snapshot(path: &Path, size: u32, yaw: f32, pitch: f32) -> Result<Vec<u8>,String> {
    if path.extension().and_then(|x|x.to_str()) == Some("png") {
        return fs::read(path).map_err(|e|e.to_string());
    }
    let model=Model::open(path)?;
    let mut cam=render::Camera::frame(&model);
    cam.yaw=yaw.to_radians();
    cam.pitch=pitch.to_radians();
    encode_png(render_model(&model,&image_textures(&model),cam,size as usize,size as usize)?)
}

mod ui;
mod protocol;
mod paint;

pub fn run(args: &Args) -> Result<(), String> {
    if args.flag("--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let path=Path::new(args.opt("--catalog").ok_or("Use --catalog FILE")?);
    let catalog=Arc::new(Catalog::open(path)?);
    if args.flag("--mcp") {
        return protocol::serve(&catalog);
    }
    let id=args.opt("--asset").unwrap_or(&catalog.assets[0].id);
    let asset=catalog.get(id)?;
    let variant=args.opt("--variant").unwrap_or("stock");
    let path=catalog.variant_path(asset,variant)?;
    if let Some(filename)=args.opt("--screenshot") {
        let (yaw, pitch) = if asset.kind == "Environment" { (35.0, 33.0) } else { (-20.0, 10.0) };
        return write_new(Path::new(filename),&snapshot(&path,1024,yaw,pitch)?);
    }
    ui::run(Arc::clone(&catalog),asset.id.clone(),variant.to_owned())
}
