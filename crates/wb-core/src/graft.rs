//! Replace one skinned part while keeping the base's scene, rig and unrelated buffer ranges.
use crate::{
    anim::transform,
    blink,
    bvh::Bvh,
    geom,
    glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON},
    scene::SceneInstances,
    weights::{blend3, top4},
    Model,
};
use serde_json::{json, Value};
use std::collections::HashMap;

pub struct Part {
    pub mesh: usize,
    /// Indices in the selected mesh's only primitive. None selects the whole mesh.
    pub triangles: Option<Vec<usize>>,
}

impl Part {
    fn faces(&self, model: &Model) -> Result<Vec<usize>, String> {
        if model.glb.list("meshes").len() != model.meshes.len() {
            return Err(
                "graft requires one primitive per mesh in the base or weight reference".into(),
            );
        }
        let mesh = model
            .meshes
            .get(self.mesh)
            .ok_or("part mesh out of range")?;
        let mut faces = self
            .triangles
            .clone()
            .unwrap_or_else(|| (0..mesh.tris.len()).collect());
        faces.sort_unstable();
        faces.dedup();
        if faces.is_empty() || faces.iter().any(|&i| i >= mesh.tris.len()) {
            return Err("part has no faces or contains an out-of-range face".into());
        }
        Ok(faces)
    }
}

struct Writer<'a> {
    json: Value,
    bin: Vec<u8>,
    source: &'a Glb,
    copied: HashMap<(&'static str, usize), usize>,
}

fn index(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| "missing or invalid glTF index".into())
}

impl Writer<'_> {
    fn append(&mut self, key: &str, value: Value) -> Result<usize, String> {
        if self.json.get(key).is_none() {
            self.json[key] = json!([]);
        }
        let items = self.json[key]
            .as_array_mut()
            .ok_or_else(|| format!("{key} must be an array"))?;
        let i = items.len();
        items.push(value);
        Ok(i)
    }

    fn view(&mut self, mut value: Value, bytes: &[u8]) -> Result<usize, String> {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        value["buffer"] = json!(0);
        value["byteOffset"] = json!(self.bin.len());
        value["byteLength"] = json!(bytes.len());
        self.bin.extend_from_slice(bytes);
        self.append("bufferViews", value)
    }

    fn accessor(&mut self, value: Value, bytes: &[u8], target: u32) -> Result<usize, String> {
        let view = self.view(json!({ "target": target }), bytes)?;
        let mut value = value;
        value["bufferView"] = json!(view);
        self.append("accessors", value)
    }

    fn copy(&mut self, key: &'static str, old: usize) -> Result<usize, String> {
        if let Some(&i) = self.copied.get(&(key, old)) {
            return Ok(i);
        }
        let mut item = self
            .source
            .list(key)
            .get(old)
            .ok_or_else(|| format!("donor {key}[{old}] missing"))?
            .clone();
        let new = match key {
            "bufferViews" => {
                if item.get("extensions").is_some() {
                    return Err(
                        "compressed donor buffer views need to be exported uncompressed".into(),
                    );
                }
                self.view(item, self.source.view_bytes(old)?)?
            }
            "accessors" => {
                if let Some(view) = item.get_mut("bufferView") {
                    *view = json!(self.copy("bufferViews", index(view)?)?);
                }
                if let Some(sparse) = item.get_mut("sparse") {
                    for k in ["indices", "values"] {
                        let view = &mut sparse[k]["bufferView"];
                        *view = json!(self.copy("bufferViews", index(view)?)?);
                    }
                }
                self.append(key, item)?
            }
            "images" => {
                let name = item["name"]
                    .as_str()
                    .unwrap_or("hair")
                    .trim_end_matches(".png")
                    .to_owned();
                item["name"] = json!(self.free_image_name(&name));
                let view = self.copy("bufferViews", index(&item["bufferView"])?)?;
                item["bufferView"] = json!(view);
                self.append(key, item)?
            }
            "textures" => {
                if item.get("extensions").is_some() {
                    return Err("donor texture must use an embedded core glTF image".into());
                }
                item["source"] = json!(self.copy("images", index(&item["source"])?)?);
                if let Some(sampler) = item.get_mut("sampler") {
                    *sampler = json!(self.copy("samplers", index(sampler)?)?);
                }
                self.append(key, item)?
            }
            "materials" => {
                self.material(&mut item)?;
                self.append(key, item)?
            }
            "samplers" => self.append(key, item)?,
            _ => unreachable!(),
        };
        self.copied.insert((key, old), new);
        Ok(new)
    }

    fn free_image_name(&self, name: &str) -> String {
        let used = |name: &str| {
            self.json["images"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|i| i["name"].as_str().map(|n| n.trim_end_matches(".png")) == Some(name))
        };
        if !used(name) {
            return name.to_owned();
        }
        (1..)
            .map(|i| format!("{name}_graft{i}"))
            .find(|n| !used(n))
            .unwrap()
    }

    fn material(&mut self, value: &mut Value) -> Result<(), String> {
        let Some(object) = value.as_object_mut() else {
            return Ok(());
        };
        for (key, v) in object.iter_mut() {
            if key.ends_with("Texture") && v.get("index").is_some() {
                v["index"] = json!(self.copy("textures", index(&v["index"])?)?);
            }
            if key == "extensions" {
                for name in v.as_object().into_iter().flat_map(|e| e.keys()) {
                    if !(name.starts_with("KHR_materials_") || name == "KHR_texture_transform") {
                        return Err(format!("unsupported donor material extension {name}"));
                    }
                    for list in ["extensionsUsed", "extensionsRequired"] {
                        if list == "extensionsRequired"
                            && !self
                                .source
                                .list(list)
                                .iter()
                                .any(|x| x.as_str() == Some(name))
                        {
                            continue;
                        }
                        if !self.json[list]
                            .as_array()
                            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(name)))
                        {
                            self.append(list, json!(name))?;
                        }
                    }
                }
            }
            if key != "extras" && (v.is_object()) {
                self.material(v)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, base: &Glb) -> Result<Vec<u8>, String> {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        self.json["buffers"][0]["byteLength"] = json!(self.bin.len());
        let mut header = serde_json::to_vec(&self.json).map_err(|e| e.to_string())?;
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut chunks = vec![
            Chunk {
                kind: CHUNK_JSON,
                data: header,
            },
            Chunk {
                kind: CHUNK_BIN,
                data: self.bin,
            },
        ];
        chunks.extend(
            base.chunks
                .iter()
                .skip(1)
                .filter(|c| c.kind != CHUNK_BIN)
                .map(|c| Chunk {
                    kind: c.kind,
                    data: c.data.clone(),
                }),
        );
        Ok(Glb {
            version: base.version,
            chunks,
            json: Value::Null,
        }
        .to_bytes())
    }
}

fn uv_hits_blink(uv: [[f32; 2]; 3]) -> bool {
    // Clip the triangle against the three real texture-animation rectangles. A bounding box
    // alone would reject unobstructed triangles near the corner of an eye box.
    blink::zidane_uv_boxes().into_iter().any(|b| {
        let mut poly = uv.map(|p| p.map(f64::from)).to_vec();
        for (axis, bound, sign) in [(0, b[0], 1.), (0, b[2], -1.), (1, b[1], 1.), (1, b[3], -1.)] {
            let mut out = Vec::new();
            for (&a, &c) in poly.iter().zip(poly.iter().cycle().skip(1)) {
                let (d, e) = ((a[axis] - bound) * sign, (c[axis] - bound) * sign);
                if d >= 0. {
                    out.push(a);
                }
                if (d >= 0.) != (e >= 0.) {
                    out.push(std::array::from_fn(|k| a[k] + (c[k] - a[k]) * d / (d - e)));
                }
            }
            poly = out;
        }
        poly.len() >= 3
            && poly
                .iter()
                .zip(poly.iter().cycle().skip(1))
                .map(|(p, q)| p[0] * q[1] - p[1] * q[0])
                .sum::<f64>()
                .abs()
                > 1e-10
    })
}

fn add_sibling(
    writer: &mut Writer<'_>,
    mesh: usize,
    base_node: usize,
    name: &str,
) -> Result<(), String> {
    let base = &writer.json["nodes"][base_node];
    let mut node = json!({ "name": name, "mesh": mesh, "skin": 0 });
    for key in ["matrix", "translation", "rotation", "scale", "extras"] {
        if let Some(value) = base.get(key) {
            node[key] = value.clone();
        }
    }
    if node["extras"].get("ff9_mesh").is_some() {
        node["extras"]["ff9_mesh"] = json!(name);
    }
    let sibling = writer.append("nodes", node)?;
    for n in writer.json["nodes"].as_array_mut().unwrap() {
        if let Some(children) = n.get_mut("children").and_then(Value::as_array_mut) {
            if children
                .iter()
                .any(|c| c.as_u64() == Some(base_node as u64))
            {
                children.push(json!(sibling));
                return Ok(());
            }
        }
    }
    let mut linked = false;
    for scene in writer.json["scenes"].as_array_mut().into_iter().flatten() {
        if let Some(roots) = scene.get_mut("nodes").and_then(Value::as_array_mut) {
            if roots.iter().any(|c| c.as_u64() == Some(base_node as u64)) {
                roots.push(json!(sibling));
                linked = true;
            }
        }
    }
    if !linked && writer.json.get("scenes").is_some() {
        return Err("the base part has no scene parent or root".into());
    }
    Ok(())
}

fn bind_weights(
    mesh: &crate::model::Mesh,
    faces: &[usize],
    positions: &[geom::V3],
    joint_count: usize,
) -> Result<(Vec<u8>, Vec<u8>, &'static str, f32), String> {
    let root = mesh.tris[faces[0]][0] as usize;
    let mut rigid = true;
    for v in faces.iter().flat_map(|&f| mesh.tris[f]) {
        let v = v as usize;
        let ws = mesh.weights[v];
        if ws
            .iter()
            .zip(mesh.joints[v])
            .any(|(&w, j)| !w.is_finite() || w < 0. || (w > 0. && j as usize >= joint_count))
            || (ws.iter().sum::<f32>() - 1.).abs() > 1e-4
        {
            return Err(format!(
                "weight reference vertex {v} has invalid skin weights"
            ));
        }
        rigid &= ws == mesh.weights[root] && mesh.joints[v] == mesh.joints[root];
    }
    let target: Vec<_> = faces
        .iter()
        .map(|&f| mesh.tris[f])
        .filter(|t| {
            geom::len(geom::tri_normal(
                mesh.pos[t[0] as usize],
                mesh.pos[t[1] as usize],
                mesh.pos[t[2] as usize],
            )) > 0.
        })
        .collect();
    if target.is_empty() {
        return Err("the weight reference has no nondegenerate faces".into());
    }
    let corners = |i: usize| target[i].map(|v| mesh.pos[v as usize]);
    let boxes: Vec<_> = (0..target.len())
        .map(|i| geom::bounds(corners(i).iter()))
        .collect();
    let tree = Bvh::build(&boxes);
    let (mut jb, mut wb, mut max_distance) = (Vec::new(), Vec::new(), 0f32);
    for &p in positions {
        let closest = |i| {
            let [a, b, c] = corners(i);
            geom::closest_on_tri(p, a, b, c)
        };
        let (face, d) = tree
            .nearest(p, |i| {
                let delta = geom::sub(p, closest(i as usize).0);
                geom::dot(delta, delta)
            })
            .ok_or("no valid weight source")?;
        max_distance = max_distance.max(d.sqrt());
        let (mut j, w) = if rigid {
            (mesh.joints[root], mesh.weights[root])
        } else {
            let t = target[face as usize].map(|v| v as usize);
            top4(&blend3(
                t.map(|v| mesh.joints[v]),
                t.map(|v| mesh.weights[v]),
                closest(face as usize).1,
                joint_count,
            ))
        };
        for (slot, &weight) in j.iter_mut().zip(&w) {
            if weight == 0. {
                *slot = 0;
            }
        }
        jb.extend(j.into_iter().flat_map(u16::to_le_bytes));
        wb.extend(w.into_iter().flat_map(f32::to_le_bytes));
    }
    Ok((
        jb,
        wb,
        if rigid {
            "uniform base weights"
        } else {
            "base triangle barycentric"
        },
        max_distance,
    ))
}

pub fn graft(
    base: &Model,
    part: Part,
    donor: &Glb,
    donor_mesh: usize,
    donor_primitive: usize,
    stock: Option<(&Model, Part)>,
) -> Result<(Vec<u8>, Value), String> {
    let removed = part.faces(base)?;
    let base_mesh = &base.meshes[part.mesh];
    let split = removed.len() < base_mesh.tris.len();
    if base.glb.list("skins").len() != 1 || base.joint_names.is_empty() {
        return Err("graft needs a base with one skinned skeleton".into());
    }
    let nodes: Vec<_> = base
        .glb
        .list("nodes")
        .iter()
        .enumerate()
        .filter(|(_, n)| n["mesh"].as_u64() == Some(part.mesh as u64))
        .collect();
    let [(base_node, node)] = nodes.as_slice() else {
        return Err("graft requires one base node for the selected mesh".into());
    };
    if node["skin"].as_u64() != Some(0) || node["extensions"]["EXT_mesh_gpu_instancing"].is_object()
    {
        return Err("the base part must be a skinned, non-instanced mesh".into());
    }
    let bp = &base.glb.list("meshes")[part.mesh]["primitives"][0];
    if bp["attributes"].get("JOINTS_0").is_none() || bp["attributes"].get("WEIGHTS_0").is_none() {
        return Err("the base part has no skin weights".into());
    }
    if bp.get("targets").is_some() || node.get("weights").is_some() {
        return Err("graft cannot replace a base part driven by morph targets".into());
    }
    let is_zidane =
        node["extras"]["ff9_geo"].as_str() == Some("GEO_MAIN_F0_ZDN") || base_mesh.name == "mesh1";
    if is_zidane
        && base.atlas_name(part.mesh) == blink::SHEET
        && removed
            .iter()
            .any(|&i| uv_hits_blink(base_mesh.tris[i].map(|v| base_mesh.uv[v as usize])))
    {
        return Err("selected base triangles use Zidane's blink boxes. Select the dedicated hair mesh or measure only the hair with gaw locks".into());
    }

    let source_mesh = donor
        .list("meshes")
        .get(donor_mesh)
        .ok_or("donor mesh missing")?;
    let source = source_mesh["primitives"]
        .get(donor_primitive)
        .ok_or("donor primitive missing")?;
    if source.get("extensions").is_some()
        || source["mode"].as_u64().unwrap_or(4) != 4
        || source.get("targets").is_some()
    {
        return Err(
            "donor hair must be an uncompressed triangle list with no morph targets".into(),
        );
    }
    let mut attributes = source["attributes"]
        .as_object()
        .ok_or("donor has no attributes")?
        .clone();
    let p = donor.accessor(index(
        attributes.get("POSITION").ok_or("donor has no positions")?,
    )?)?;
    if p.ncomp != 3 || p.count < 3 {
        return Err("donor POSITION must be a nonempty VEC3".into());
    }
    let instances = SceneInstances::read(donor)?;
    let instance: Vec<_> = instances
        .instances
        .iter()
        .filter(|i| i.mesh == donor_mesh)
        .collect();
    let [instance] = instance.as_slice() else {
        return Err("donor hair must appear once in the active GLB scene".into());
    };
    let skinned = donor.list("nodes")[instance.node].get("skin").is_some();
    let matrix = instance.world(&instances.world(None, 0.));
    // The base and skinned donors use bind-space positions. A rigid donor's node transform is
    // baked into those coordinates so exported wigs retain their authoring scale and placement.
    let transform_node =
        !skinned && matrix != crate::anim::from_trs([0.; 3], [0., 0., 0., 1.], [1.; 3]);
    let apply = |i| {
        let point = std::array::from_fn(|k| p.get(i, k) as f32);
        if transform_node {
            transform(&matrix, point)
        } else {
            point
        }
    };
    let pos: Vec<_> = (0..p.count).map(apply).collect();
    if pos.iter().flatten().any(|x| !x.is_finite()) {
        return Err("donor has non-finite positions".into());
    }
    let axes: [geom::V3; 3] = std::array::from_fn(|i| std::array::from_fn(|j| matrix[i * 4 + j]));
    let cofactor = [
        geom::cross(axes[1], axes[2]),
        geom::cross(axes[2], axes[0]),
        geom::cross(axes[0], axes[1]),
    ];
    let det = geom::dot(axes[0], cofactor[0]);
    if transform_node && (!det.is_finite() || det.abs() < 1e-12) {
        return Err("donor transform is singular".into());
    }
    let mut triangles: Vec<u32> = if let Some(i) = source.get("indices") {
        let acc = donor.accessor(index(i)?)?;
        if acc.ncomp != 1
            || acc
                .data
                .iter()
                .any(|v| !v.is_finite() || *v < 0. || v.fract() != 0. || *v >= pos.len() as f64)
        {
            return Err("donor indices must refer to existing vertices".into());
        }
        acc.data.iter().map(|&v| v as u32).collect()
    } else {
        (0..pos.len() as u32).collect()
    };
    if triangles.is_empty() || triangles.len() % 3 != 0 {
        return Err("donor does not contain complete triangles".into());
    }
    if transform_node && det < 0. {
        for t in triangles.chunks_exact_mut(3) {
            t.swap(1, 2);
        }
    }
    let (weight_mesh, weight_faces) = if let Some((model, part)) = stock {
        if model.joint_names != base.joint_names
            || model.rig.as_ref().map(|r| r.inverse_binds())
                != base.rig.as_ref().map(|r| r.inverse_binds())
        {
            return Err("the stock weight reference must have the base's joint order and inverse bind matrices".into());
        }
        (&model.meshes[part.mesh], part.faces(model)?)
    } else {
        (base_mesh, removed.clone())
    };
    let (lo, hi) = geom::bounds(
        removed
            .iter()
            .flat_map(|&i| base_mesh.tris[i])
            .map(|v| &base_mesh.pos[v as usize]),
    );
    let (dl, dh) = geom::bounds(pos.iter());
    if geom::dist(geom::lerp(lo, hi, 0.5), geom::lerp(dl, dh, 0.5)) > 0.75 * geom::dist(lo, hi) {
        return Err("donor is far from the base part in bind space. Align and scale the wig to the base first".into());
    }
    let (joints, weights, weight_method, max_distance) =
        bind_weights(weight_mesh, &weight_faces, &pos, base.joint_names.len())?;
    let mut writer = Writer {
        json: base.glb.json.clone(),
        bin: base.glb.bin().to_vec(),
        source: donor,
        copied: HashMap::new(),
    };
    attributes.retain(|k, _| !(k.starts_with("JOINTS_") || k.starts_with("WEIGHTS_")));
    for (key, value) in &mut attributes {
        let ai = index(value)?;
        let acc = donor.accessor(ai)?;
        if acc.count != pos.len() {
            return Err(format!(
                "donor attribute {key} has a different vertex count"
            ));
        }
        let new = if transform_node && matches!(key.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
            let ncomp = if key == "TANGENT" { 4 } else { 3 };
            if acc.ncomp != ncomp {
                return Err(format!("invalid donor {key}"));
            }
            let data: Vec<u8> = (0..pos.len())
                .flat_map(|i| {
                    let v: geom::V3 = std::array::from_fn(|k| acc.get(i, k) as f32);
                    let v = match key.as_str() {
                        "POSITION" => pos[i],
                        "NORMAL" => geom::norm(geom::scale(
                            std::array::from_fn(|k| (0..3).map(|j| cofactor[j][k] * v[j]).sum()),
                            det.signum(),
                        )),
                        _ => geom::norm(std::array::from_fn(|k| {
                            (0..3).map(|j| axes[j][k] * v[j]).sum()
                        })),
                    };
                    v.into_iter()
                        .chain((ncomp == 4).then(|| acc.get(i, 3) as f32 * det.signum()))
                        .flat_map(f32::to_le_bytes)
                })
                .collect();
            let mut spec = json!({"componentType": 5126, "type": if ncomp == 4 {"VEC4"} else {"VEC3"}, "count": pos.len()});
            if key == "POSITION" {
                spec["min"] = json!(dl);
                spec["max"] = json!(dh);
            }
            writer.accessor(spec, &data, 34962)?
        } else {
            writer.copy("accessors", ai)?
        };
        *value = json!(new);
    }
    attributes.insert(
        "JOINTS_0".into(),
        json!(writer.accessor(
            json!({"componentType": 5123, "type": "VEC4", "count": pos.len()}),
            &joints,
            34962
        )?),
    );
    attributes.insert(
        "WEIGHTS_0".into(),
        json!(writer.accessor(
            json!({"componentType": 5126, "type": "VEC4", "count": pos.len()}),
            &weights,
            34962
        )?),
    );
    let add_indices = |w: &mut Writer<'_>, fs: &[u32]| {
        w.accessor(
            json!({"componentType": 5125, "type": "SCALAR", "count": fs.len()}),
            &fs.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
            34963,
        )
    };
    let mut primitive = json!({"attributes": attributes, "mode": 4, "indices": add_indices(&mut writer, &triangles)?});
    if let Some(material) = source.get("material") {
        primitive["material"] = json!(writer.copy("materials", index(material)?)?);
    }
    if let Some(extra) = source.get("extras") {
        primitive["extras"] = extra.clone();
    }
    let target_mesh = if split {
        let kept: Vec<_> = base_mesh
            .tris
            .iter()
            .enumerate()
            .filter(|(i, _)| removed.binary_search(i).is_err())
            .flat_map(|(_, t)| *t)
            .collect();
        let idx = add_indices(&mut writer, &kept)?;
        writer.json["meshes"][part.mesh]["primitives"][0]["indices"] = json!(idx);
        let s = if base_mesh.name == "mesh1" && !base.meshes.iter().any(|m| m.name == "mesh2") {
            "mesh2"
        } else {
            "hair"
        };
        if base.meshes.iter().any(|m| m.name == s) {
            return Err("a mesh already uses the new hair name".into());
        }
        let i = writer.append("meshes", json!({"name": s, "primitives": [primitive]}))?;
        add_sibling(&mut writer, i, *base_node, s)?;
        i
    } else {
        writer.json["meshes"][part.mesh]["primitives"][0] = primitive;
        part.mesh
    };
    if source_mesh["extras"]["gaw_strand_uv"].as_str() == Some("v") {
        writer.json["meshes"][target_mesh]["extras"]["gaw_strand_uv"] = json!("v");
    } else if let Some(extras) = writer.json["meshes"][target_mesh]["extras"].as_object_mut() {
        extras.remove("gaw_strand_uv");
    }
    let file = writer.finish(&base.glb)?;
    let readback = Model::from_bytes(&file)?;
    let new = &readback.meshes[target_mesh];
    if new.pos != pos
        || !new
            .tris
            .iter()
            .flatten()
            .copied()
            .eq(triangles.iter().copied())
        || readback.glb.json["skins"] != base.glb.json["skins"]
        || readback.glb.json["animations"] != base.glb.json["animations"]
        || readback.glb.bin().get(..base.glb.bin().len()) != Some(base.glb.bin())
    {
        return Err(
            "graft readback changed the requested geometry, base rig, clips or original buffer"
                .into(),
        );
    }
    Ok((
        file,
        json!({
            "replaced_mesh": base_mesh.name, "grafted_mesh": new.name, "embedded_hair_split": split,
            "removed_triangles": removed.len(), "added_triangles": new.tris.len(), "added_vertices": pos.len(),
            "image": new.image.map(|i| &readback.images[i].name), "weights": weight_method, "maximum_source_distance": max_distance,
            "clips_preserved": base.clips.len(), "original_buffer_preserved": true
        }),
    ))
}
