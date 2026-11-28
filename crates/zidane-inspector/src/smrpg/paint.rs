use super::{decode_png, encode_png, safe_path, short_id, string, write_new, Asset, Catalog};
use crate::patternjob;
use image::imageops::FilterType;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn guide_size(w: u32, h: u32, limit: u32) -> Result<(u32, u32), String> {
    let (mut a, mut b) = (w, h);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let (w, h) = (w / a, h / a);
    let scale = limit / w.max(h);
    if scale == 0 {
        return Err("Increase the guide size to preserve the source aspect ratio".into());
    }
    Ok((w * scale, h * scale))
}

impl Catalog {
    fn paint_kit(&self, asset: &Asset, kit: &str, create: bool) -> Result<PathBuf, String> {
        short_id(kit)?;
        let mut parent = self.root.clone();
        for (level, child) in ["paint-kits", asset.id.as_str(), kit]
            .into_iter()
            .enumerate()
        {
            if create {
                match fs::create_dir(parent.join(child)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && level < 2 => {}
                    Err(e) => return Err(format!("Create paint kit directory {child}: {e}")),
                }
            }
            parent = safe_path(&parent, child)?;
        }
        Ok(parent)
    }

    pub(super) fn prepare_paint(
        &self,
        asset: &Asset,
        from: &str,
        image: usize,
        kit: &str,
        size: u32,
        material: &str,
        fresh_uv: bool,
    ) -> Result<Value, String> {
        if !(128..=4096).contains(&size) || kit == "stock" {
            return Err("Use a new kit name and a resolution from 128 to 4096".into());
        }
        let (source, model) = self.paint_selection(asset, from, image)?;
        if fresh_uv {
            let model = model.as_ref().ok_or("Fresh UVs need a model")?;
            // The pattern tool transfers color. Material maps on UV0 must be rebaked too.
            for m in model.glb.list("materials") {
                if ["normalTexture", "occlusionTexture", "emissiveTexture"]
                    .iter()
                    .any(|key| m.get(key).is_some())
                    || m["pbrMetallicRoughness"]
                        .get("metallicRoughnessTexture")
                        .is_some()
                    || m.get("extensions").is_some()
                {
                    return Err("Use the original layout for this kit. Fresh UVs require rebaking its material maps.".into());
                }
            }
        }
        let (folder, reference, variant, image) = if fresh_uv {
            let model = model.as_ref().unwrap();
            let image_name = &model.images[image].name;
            let input = self.variant_path(asset, from)?;
            let folder = self.paint_kit(asset, kit, true)?;
            let extra = patternjob::Extra {
                guide_size: Some(size as usize),
                ..Default::default()
            };
            let (file, checks) = patternjob::run_with(
                &input,
                &folder,
                size as usize,
                Vec::new(),
                &extra,
                Box::new(|_| {}),
            )?;
            if !checks.passed() {
                return Err(format!(
                    "UV layout failed validation. See {}",
                    folder.join("checks.json").display()
                ));
            }
            let rebuilt = wb_core::Model::open(&file)?;
            let index = rebuilt
                .images
                .iter()
                .position(|i| &i.name == image_name)
                .ok_or("The selected image is missing from the new layout")?;
            let variant_path = self.edit_dir(asset)?.join(format!("{kit}.glb"));
            write_new(&variant_path, &fs::read(file).map_err(|e| e.to_string())?)?;
            (folder, rebuilt.images[index].bytes.clone(), kit, index)
        } else {
            let png = decode_png(&source)?;
            let (w, h) = png.dimensions();
            let (w, h) = guide_size(w, h, size)?;
            let resized = image::imageops::resize(&png, w, h, FilterType::Lanczos3);
            let reference = encode_png(resized)?;
            let folder = self.paint_kit(asset, kit, true)?;
            (folder, reference, from, image)
        };
        let (width, height) = decode_png(&reference)?.dimensions();
        let guide = folder.join("reference.png");
        write_new(&guide, &reference)?;
        let manifest = json!({
            "asset": asset.id, "variant": variant, "kit": kit, "image": image, "material": material,
            "width": width, "height": height, "reference": guide, "fresh_uv": fresh_uv,
            "instructions": "Paint or run image-to-image from reference.png. Keep the full canvas, UV island placement, and alpha. Import as a new variant."
        });
        write_new(
            &folder.join("paint-kit.json"),
            &serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
        )?;
        Ok(manifest)
    }

    pub(super) fn apply_paint(
        &self,
        asset: &Asset,
        kit: &str,
        replacement: &Path,
        output: &str,
    ) -> Result<Value, String> {
        let folder = self.paint_kit(asset, kit, false)?;
        let manifest = safe_path(&folder, "paint-kit.json")?;
        let data: Value = serde_json::from_slice(&fs::read(manifest).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if data["asset"] != asset.id || data["kit"] != kit {
            return Err("Paint kit belongs to another asset or kit".into());
        }
        let index = data["image"]
            .as_u64()
            .ok_or("Paint kit is missing an image index")? as usize;
        let (source, model) = self.paint_selection(asset, string(&data, "variant")?, index)?;
        let png = fs::read(replacement).map_err(|e| e.to_string())?;
        let replacement = decode_png(&png)?;
        let reference = decode_png(
            &fs::read(safe_path(&folder, "reference.png")?).map_err(|e| e.to_string())?,
        )?;
        if replacement.dimensions() != reference.dimensions() {
            return Err(format!(
                "Paint must match the guide's {} × {} canvas",
                reference.width(),
                reference.height()
            ));
        }
        let source_size = decode_png(&source)?.dimensions();
        if u64::from(source_size.0) * u64::from(reference.height())
            != u64::from(source_size.1) * u64::from(reference.width())
        {
            return Err("The guide's aspect ratio does not match the source texture".into());
        }
        let mut registered = replacement;
        for (pixel, old) in registered.pixels_mut().zip(reference.pixels()) {
            pixel[3] = old[3];
        }
        self.save_paint(asset, model, index, encode_png(registered)?, output)
    }
}
