//! Compare materials on matched primitives without relying on authored table indices.
use crate::{
    clip_diff::{identities, Identity},
    diff::PrimitiveSource,
    glb::Glb,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const TEXTURE_SOURCE_EXTENSIONS: [&str; 4] = [
    "KHR_texture_basisu",
    "EXT_texture_webp",
    "EXT_texture_avif",
    "MSFT_texture_dds",
];
const VARIANTS: &str = "KHR_materials_variants";

pub struct MaterialDiff {
    pub status: &'static str,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub changes: Vec<String>,
    pub issues: Vec<String>,
}

impl MaterialDiff {
    pub fn description(&self) -> String {
        self.changes.join(", ")
    }
}

type Properties = BTreeMap<String, Value>;

struct Material {
    index: usize,
    properties: Properties,
}

#[derive(Default)]
struct Assignments {
    base: Option<Material>,
    variants: BTreeMap<String, Material>,
}

pub(crate) struct Context<'a> {
    glb: &'a Glb,
    images: Vec<Identity<'a>>,
}

impl<'a> Context<'a> {
    pub(crate) fn new(glb: &'a Glb) -> Self {
        Self {
            glb,
            images: identities(glb.list("images")),
        }
    }

    fn read(&self, source: Option<PrimitiveSource>) -> Result<Assignments, String> {
        let Some(source) = source else {
            return Ok(Assignments::default());
        };
        let primitive = &self.glb.list("meshes")[source.mesh]["primitives"][source.primitive];
        let base = primitive
            .get("material")
            .map(|id| self.material(id))
            .transpose()?;
        let mut result = Assignments {
            base,
            ..Default::default()
        };
        if let Some(variant) = primitive["extensions"].get(VARIANTS) {
            let mappings = variant["mappings"]
                .as_array()
                .ok_or("variant mappings must be an array")?;
            let variants = self.glb.json["extensions"][VARIANTS]["variants"]
                .as_array()
                .ok_or("material variant definitions must be an array")?;
            for (i, mapping) in mappings.iter().enumerate() {
                let material = self
                    .material(&mapping["material"])
                    .map_err(|error| format!("variant mapping {i}: {error}"))?;
                let indices = mapping["variants"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("variant mapping {i} has no indices"))?;
                for id in indices {
                    let index = checked_index(id, variants.len(), "variant")?;
                    let name = variants[index]["name"]
                        .as_str()
                        .ok_or_else(|| format!("variant {index} needs a name"))?;
                    if result.variants.contains_key(name) {
                        return Err(format!(
                            "multiple material assignments for variant {name:?}"
                        ));
                    }
                    result.variants.insert(
                        name.to_owned(),
                        Material {
                            index: material.index,
                            properties: material.properties.clone(),
                        },
                    );
                }
            }
        }
        Ok(result)
    }

    fn material(&self, value: &Value) -> Result<Material, String> {
        let materials = self.glb.list("materials");
        let index = checked_index(value, materials.len(), "material")?;
        let m = &materials[index];
        if !m.is_object() {
            return Err(format!("material {index} must be an object"));
        }
        let pbr = &m["pbrMetallicRoughness"];
        if m.get("pbrMetallicRoughness")
            .is_some_and(|value| !value.is_object())
        {
            return Err(format!(
                "material {index}.pbrMetallicRoughness must be an object"
            ));
        }
        let mut properties = Properties::new();
        if let Some(name) = m.get("name") {
            properties.insert("name".into(), name.clone());
        }
        for (path, value, default) in [
            (
                "pbrMetallicRoughness.baseColorFactor",
                &pbr["baseColorFactor"],
                json!([1, 1, 1, 1]),
            ),
            (
                "pbrMetallicRoughness.metallicFactor",
                &pbr["metallicFactor"],
                json!(1),
            ),
            (
                "pbrMetallicRoughness.roughnessFactor",
                &pbr["roughnessFactor"],
                json!(1),
            ),
            ("normalTexture", &m["normalTexture"], Value::Null),
            ("occlusionTexture", &m["occlusionTexture"], Value::Null),
            ("emissiveTexture", &m["emissiveTexture"], Value::Null),
            (
                "pbrMetallicRoughness.baseColorTexture",
                &pbr["baseColorTexture"],
                Value::Null,
            ),
            (
                "pbrMetallicRoughness.metallicRoughnessTexture",
                &pbr["metallicRoughnessTexture"],
                Value::Null,
            ),
            ("emissiveFactor", &m["emissiveFactor"], json!([0, 0, 0])),
            ("alphaMode", &m["alphaMode"], json!("OPAQUE")),
            ("alphaCutoff", &m["alphaCutoff"], json!(0.5)),
            ("doubleSided", &m["doubleSided"], json!(false)),
        ] {
            if value.is_null() {
                if !default.is_null() {
                    properties.insert(path.into(), default);
                }
            } else {
                self.add_property(&mut properties, path, value)
                    .map_err(|error| format!("material {index}.{path}: {error}"))?;
            }
        }
        if let Some(extensions) = m.get("extensions") {
            for (extension, value) in extensions
                .as_object()
                .ok_or("material extensions must be an object")?
            {
                let path = format!("extensions.{extension}");
                let fields = value
                    .as_object()
                    .ok_or_else(|| format!("{path} must be an object"))?;
                properties.insert(path.clone(), json!({}));
                for (field, value) in fields {
                    let key = format!("{path}.{field}");
                    if extension.starts_with("KHR_materials_") {
                        self.add_property(&mut properties, &key, value)
                            .map_err(|error| format!("material {index}.{key}: {error}"))?;
                    } else {
                        properties.insert(key, value.clone());
                    }
                }
            }
        }
        Ok(Material { index, properties })
    }

    fn add_property(
        &self,
        properties: &mut Properties,
        path: &str,
        value: &Value,
    ) -> Result<(), String> {
        let resolved = if path.ends_with("Texture") {
            self.texture(value, path)?
        } else {
            value.clone()
        };
        properties.insert(path.to_owned(), resolved);
        Ok(())
    }

    fn texture(&self, info: &Value, path: &str) -> Result<Value, String> {
        let textures = self.glb.list("textures");
        let index = checked_index(&info["index"], textures.len(), "texture")?;
        let texture = &textures[index];
        let mut sources = json!({});
        if let Some(source) = texture.get("source") {
            sources["source"] = self.image(source)?;
        }
        for extension in TEXTURE_SOURCE_EXTENSIONS {
            if let Some(record) = texture["extensions"].get(extension) {
                sources[extension] = self.image(&record["source"])?;
            }
        }
        if sources.as_object().is_some_and(|s| s.is_empty()) {
            return Err(format!("texture {index} has no recognized image source"));
        }
        let sampler = if let Some(id) = texture.get("sampler") {
            let samplers = self.glb.list("samplers");
            let index = checked_index(id, samplers.len(), "sampler")?;
            let sampler = &samplers[index];
            if !sampler.is_object() {
                return Err(format!("sampler {index} must be an object"));
            }
            sampler
        } else {
            &Value::Null
        };
        let extension = info["extensions"].get("KHR_texture_transform");
        if extension.is_some_and(|value| !value.is_object()) {
            return Err("KHR_texture_transform must be an object".into());
        }
        let transform = extension.unwrap_or(&Value::Null);
        let texcoord = transform.get("texCoord").or_else(|| info.get("texCoord"));
        let texcoord = texcoord.map_or(Ok(0), |value| {
            value.as_u64().ok_or("texCoord must be nonnegative")
        })?;
        let mut signature = json!({
            "sources": sources,
            "sampler": {
                "wrapS": sampler.get("wrapS").cloned().unwrap_or(json!(10497)),
                "wrapT": sampler.get("wrapT").cloned().unwrap_or(json!(10497)),
                "magFilter": sampler["magFilter"], "minFilter": sampler["minFilter"]
            },
            "texCoord": texcoord,
            "offset": transform.get("offset").cloned().unwrap_or(json!([0,0])),
            "rotation": transform.get("rotation").cloned().unwrap_or(json!(0)),
            "scale": transform.get("scale").cloned().unwrap_or(json!([1,1])),
        });
        if path == "normalTexture" || path.ends_with(".clearcoatNormalTexture") {
            signature["normalScale"] = info.get("scale").cloned().unwrap_or(json!(1));
        }
        if path == "occlusionTexture" {
            signature["strength"] = info.get("strength").cloned().unwrap_or(json!(1));
        }
        Ok(signature)
    }

    fn image(&self, value: &Value) -> Result<Value, String> {
        let index = checked_index(value, self.images.len(), "image")?;
        Ok(match self.images[index] {
            Identity::Named(name, occurrence) => json!({"name":name,"occurrence":occurrence}),
            Identity::Unnamed(index) => json!({"index":index}),
        })
    }
}

fn checked_index(value: &Value, count: usize, label: &str) -> Result<usize, String> {
    let index = value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("{label} needs a nonnegative index"))?;
    if index >= count {
        return Err(format!(
            "{label} index {index} is outside the {count}-entry table"
        ));
    }
    Ok(index)
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|v| equal(value, v)))
        }
        _ => a == b,
    }
}

fn property_changes(
    a: Option<&Material>,
    b: Option<&Material>,
    label: &str,
    out: &mut Vec<String>,
) {
    match (a, b) {
        (Some(a), Some(b)) => {
            let keys: BTreeSet<_> = a.properties.keys().chain(b.properties.keys()).collect();
            for key in keys {
                match (a.properties.get(key), b.properties.get(key)) {
                    (Some(a), Some(b)) if equal(a, b) => (),
                    _ => out.push(format!("{label}{key}")),
                }
            }
        }
        (Some(_), None) => out.push(format!("{label}material removed")),
        (None, Some(_)) => out.push(format!("{label}material added")),
        (None, None) => (),
    }
}

pub(crate) fn compare(
    sides: [&Context; 2],
    primitives: [Option<PrimitiveSource>; 2],
) -> MaterialDiff {
    let mut result = MaterialDiff {
        status: "same",
        a_index: None,
        b_index: None,
        changes: Vec::new(),
        issues: Vec::new(),
    };
    let (a, b) = match (sides[0].read(primitives[0]), sides[1].read(primitives[1])) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            result.status = "unverified";
            for (side, error) in [("A", a.err()), ("B", b.err())] {
                if let Some(error) = error {
                    result.issues.push(format!("{side}: {error}"));
                }
            }
            return result;
        }
    };
    result.a_index = a.base.as_ref().map(|material| material.index);
    result.b_index = b.base.as_ref().map(|material| material.index);
    property_changes(a.base.as_ref(), b.base.as_ref(), "", &mut result.changes);
    let variants: BTreeSet<_> = a.variants.keys().chain(b.variants.keys()).collect();
    for name in variants {
        property_changes(
            a.variants.get(name),
            b.variants.get(name),
            &format!("variant {name:?}: "),
            &mut result.changes,
        );
    }
    if !result.changes.is_empty() {
        result.status = "changed";
    }
    result
}
