use serde::Serialize;
use serde_json::Value;

pub(super) struct Usage<'a> {
    pub image_sources: Vec<Vec<Source>>,
    pub textures: Vec<Texture<'a>>,
    pub materials: Vec<Material<'a>>,
}

#[derive(Serialize)]
pub(super) struct Source {
    texture_index: usize,
    via: &'static str,
}

#[derive(Serialize)]
pub(super) struct Texture<'a> {
    index: usize,
    name: Option<&'a str>,
    material_slots: Vec<Slot>,
}

#[derive(Serialize)]
struct Slot {
    material_index: usize,
    slot: String,
    tex_coord: u64,
}

#[derive(Serialize)]
pub(super) struct Material<'a> {
    index: usize,
    name: Option<&'a str>,
    primitives: Vec<Primitive<'a>>,
}

#[derive(Serialize)]
struct Primitive<'a> {
    mesh_index: usize,
    mesh_name: Option<&'a str>,
    primitive_index: usize,
    variants: Vec<Variant<'a>>,
}

#[derive(Serialize)]
struct Variant<'a> {
    index: usize,
    name: Option<&'a str>,
}

pub(super) struct Binding<'a> {
    pub mesh: usize,
    pub primitive: usize,
    pub mesh_name: Option<&'a str>,
    pub material: usize,
    pub texture: usize,
    pub slot: &'a str,
    pub tex_coord: u64,
}

fn array<'a>(value: Option<&'a Value>, path: &str) -> Result<&'a [Value], String> {
    match value {
        None => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("{path} must be an array")),
    }
}

fn index(value: &Value, count: usize, path: &str) -> Result<usize, String> {
    let n = value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("{path} needs a nonnegative index"))?;
    if n >= count {
        return Err(format!(
            "{path} refers to index {n}, but the array has {count} entries"
        ));
    }
    Ok(n)
}

fn add_slot(
    textures: &mut [Texture],
    material: usize,
    path: &str,
    info: &Value,
) -> Result<(), String> {
    let label = format!("materials[{material}].{path}");
    let texture = index(&info["index"], textures.len(), &format!("{label}.index"))?;
    let uv = info["extensions"]["KHR_texture_transform"]
        .get("texCoord")
        .or_else(|| info.get("texCoord"));
    let uv = match uv {
        None => 0,
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("{label} requires a nonnegative texCoord"))?,
    };
    textures[texture].material_slots.push(Slot {
        material_index: material,
        slot: path.to_owned(),
        tex_coord: uv,
    });
    Ok(())
}

pub(super) fn collect(doc: &Value, image_count: usize) -> Result<Usage<'_>, String> {
    let textures = array(doc.get("textures"), "textures")?;
    let materials = array(doc.get("materials"), "materials")?;
    let meshes = array(doc.get("meshes"), "meshes")?;
    let variants = array(
        doc["extensions"]["KHR_materials_variants"].get("variants"),
        "KHR_materials_variants.variants",
    )?;
    let mut image_sources: Vec<Vec<Source>> = (0..image_count).map(|_| Vec::new()).collect();
    for (ti, texture) in textures.iter().enumerate() {
        if let Some(value) = texture.get("source") {
            let ii = index(value, image_count, &format!("textures[{ti}].source"))?;
            image_sources[ii].push(Source {
                texture_index: ti,
                via: "source",
            });
        }
        for via in wb_core::material_diff::TEXTURE_SOURCE_EXTENSIONS {
            if let Some(extension) = texture["extensions"].get(via) {
                let ii = index(
                    &extension["source"],
                    image_count,
                    &format!("textures[{ti}].extensions.{via}.source"),
                )?;
                image_sources[ii].push(Source {
                    texture_index: ti,
                    via,
                });
            }
        }
    }

    let mut textures: Vec<_> = textures
        .iter()
        .enumerate()
        .map(|(i, t)| Texture {
            index: i,
            name: t["name"].as_str(),
            material_slots: Vec::new(),
        })
        .collect();
    for (mi, material) in materials.iter().enumerate() {
        for name in ["normalTexture", "occlusionTexture", "emissiveTexture"] {
            if let Some(info) = material.get(name) {
                add_slot(&mut textures, mi, name, info)?;
            }
        }
        for name in ["baseColorTexture", "metallicRoughnessTexture"] {
            if let Some(info) = material["pbrMetallicRoughness"].get(name) {
                add_slot(
                    &mut textures,
                    mi,
                    &format!("pbrMetallicRoughness.{name}"),
                    info,
                )?;
            }
        }
        if let Some(extensions) = material["extensions"].as_object() {
            for (extension, fields) in extensions {
                if !extension.starts_with("KHR_materials_") {
                    continue;
                }
                let fields = fields.as_object().ok_or_else(|| {
                    format!("materials[{mi}].extensions.{extension} must be an object")
                })?;
                for (name, info) in fields {
                    if name.ends_with("Texture") {
                        add_slot(
                            &mut textures,
                            mi,
                            &format!("extensions.{extension}.{name}"),
                            info,
                        )?;
                    }
                }
            }
        }
    }

    let mut materials: Vec<_> = materials
        .iter()
        .enumerate()
        .map(|(i, m)| Material {
            index: i,
            name: m["name"].as_str(),
            primitives: Vec::new(),
        })
        .collect();
    for (mesh_index, mesh) in meshes.iter().enumerate() {
        let path = format!("meshes[{mesh_index}].primitives");
        let parts = mesh["primitives"]
            .as_array()
            .ok_or_else(|| format!("{path} must be an array"))?;
        for (pi, primitive) in parts.iter().enumerate() {
            let path = format!("{path}[{pi}]");
            let assignment = |variants| Primitive {
                mesh_index,
                mesh_name: mesh["name"].as_str(),
                primitive_index: pi,
                variants,
            };
            if let Some(value) = primitive.get("material") {
                let mi = index(value, materials.len(), &format!("{path}.material"))?;
                materials[mi].primitives.push(assignment(Vec::new()));
            }
            let Some(extension) = primitive["extensions"].get("KHR_materials_variants") else {
                continue;
            };
            let mappings = extension["mappings"].as_array().ok_or_else(|| {
                format!("{path}.extensions.KHR_materials_variants.mappings must be an array")
            })?;
            for (i, mapping) in mappings.iter().enumerate() {
                let path = format!("{path}.extensions.KHR_materials_variants.mappings[{i}]");
                let mi = index(
                    &mapping["material"],
                    materials.len(),
                    &format!("{path}.material"),
                )?;
                let ids = mapping["variants"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        format!("{path}.variants requires at least one variant index")
                    })?;
                let mut names = Vec::new();
                for id in ids {
                    let vi = index(id, variants.len(), &format!("{path}.variants"))?;
                    names.push(Variant {
                        index: vi,
                        name: variants[vi]["name"].as_str(),
                    });
                }
                materials[mi].primitives.push(assignment(names));
            }
        }
    }
    Ok(Usage {
        image_sources,
        textures,
        materials,
    })
}

impl Usage<'_> {
    pub(super) fn bindings(&self, image: usize) -> Vec<Binding<'_>> {
        let mut bindings = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for source in self.image_sources.get(image).into_iter().flatten() {
            if !seen.insert(source.texture_index) {
                continue;
            }
            for slot in &self.textures[source.texture_index].material_slots {
                for part in &self.materials[slot.material_index].primitives {
                    bindings.push(Binding {
                        mesh: part.mesh_index,
                        primitive: part.primitive_index,
                        mesh_name: part.mesh_name,
                        material: slot.material_index,
                        texture: source.texture_index,
                        slot: &slot.slot,
                        tex_coord: slot.tex_coord,
                    });
                }
            }
        }
        bindings
    }

    pub(super) fn print_image(&self, index: usize) {
        let sources = &self.image_sources[index];
        if sources.is_empty() {
            println!("  No listed texture source references this image.");
        }
        for source in sources {
            let ti = source.texture_index;
            let texture = &self.textures[ti];
            println!(
                "  Texture [{ti}] {} via {}",
                texture.name.unwrap_or("(unnamed)"),
                source.via
            );
            let slots = &texture.material_slots;
            if slots.is_empty() {
                println!("    No listed material slot references this texture.");
            }
            for slot in slots {
                let mi = slot.material_index;
                let mat = &self.materials[mi];
                println!(
                    "    Material [{mi}] {}  {}  TEXCOORD_{}",
                    mat.name.unwrap_or("(unnamed)"),
                    slot.slot,
                    slot.tex_coord
                );
                let parts = &mat.primitives;
                if parts.is_empty() {
                    println!("      No mesh primitive references this material.");
                }
                for part in parts {
                    let variants = &part.variants;
                    let selection = if variants.is_empty() {
                        "default".to_owned()
                    } else {
                        variants
                            .iter()
                            .map(|v| {
                                format!("variant [{}] {}", v.index, v.name.unwrap_or("(unnamed)"))
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    println!(
                        "      Mesh [{}] {}  primitive [{}]  {selection}",
                        part.mesh_index,
                        part.mesh_name.unwrap_or("(unnamed)"),
                        part.primitive_index
                    );
                }
            }
        }
    }
}
