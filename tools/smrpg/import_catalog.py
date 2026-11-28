"""Build a local GAW catalog from an owned Super Mario RPG Switch extraction."""
from __future__ import annotations

import argparse
from collections import Counter
import csv
import json
import os
from pathlib import Path
import re
import struct
import subprocess

import numpy as np
from PIL import Image
import UnityPy
from UnityPy.helpers.MeshHelper import MeshHandler


ASSETS = "d_assets_"
MARIO = "cg_data-character-p0001_mario.bundle"
STATUE = "cg_data-common-kagu-statue.bundle"
TORCH = "cg_data-common-fire-candle.bundle"
KEEP = "map-d-d01-in.bundle"
ROOM = "d_scenes_/scenes/d01f1a.bundle"
DEPENDENCIES = (MARIO, STATUE, TORCH, KEEP, "map-d-d01.bundle",
                "map-d-d01-walk.bundle", "map-d-d01-out.bundle", "cg_data-common-system-door.bundle")


def rows(path):
    with path.open(encoding="utf-8-sig", newline="") as f:
        return list(csv.DictReader(f, delimiter="\t"))


def local_matrix(t):
    s = t.m_LocalScale
    q = t.m_LocalRotation
    p = t.m_LocalPosition
    x, y, z, w = q.x, q.y, q.z, q.w
    rot = np.asarray([
        [1 - 2 * (y*y + z*z), 2 * (x*y - w*z), 2 * (x*z + w*y)],
        [2 * (x*y + w*z), 1 - 2 * (x*x + z*z), 2 * (y*z - w*x)],
        [2 * (x*z - w*y), 2 * (y*z + w*x), 1 - 2 * (x*x + y*y)],
    ])
    matrix = np.eye(4)
    matrix[:3, :3] = rot * [s.x, s.y, s.z]
    matrix[:3, 3] = p.x, p.y, p.z
    return matrix


class Scene:
    def __init__(self, file):
        self.objects = file.objects
        self.transforms = {}
        self.parents = {}
        self.filters = {}
        self.renderers = []
        for obj in file.objects.values():
            kind = obj.type.name
            if kind == "Transform":
                t = obj.read()
                self.transforms[obj.path_id] = t
                self.parents[t.m_GameObject.path_id] = obj.path_id
            elif kind == "MeshFilter":
                mf = obj.read()
                self.filters[mf.m_GameObject.path_id] = mf.m_Mesh
            elif kind in ("MeshRenderer", "SkinnedMeshRenderer"):
                renderer = obj.read()
                if renderer.m_Enabled:
                    self.renderers.append(renderer)
        self.matrices = {}

    def world(self, id):
        if not id or id not in self.transforms:
            return np.eye(4)
        if id not in self.matrices:
            t = self.transforms[id]
            self.matrices[id] = self.world(t.m_Father.path_id) @ local_matrix(t)
        return self.matrices[id]

    def renderer_rows(self):
        for renderer in self.renderers:
            go = renderer.m_GameObject.deref().read()
            mesh = getattr(renderer, "m_Mesh", None) or self.filters.get(renderer.m_GameObject.path_id)
            if not go.m_IsActive or not mesh or not mesh.path_id:
                continue
            yield go.m_Name, renderer, mesh, self.parents.get(renderer.m_GameObject.path_id, 0)


def resolve(pointer):
    if not pointer or not pointer.path_id:
        return None
    try:
        return pointer.deref()
    except (KeyError, FileNotFoundError, ValueError):
        return None


def material_color(pointer, cab_paths, lookup):
    obj = resolve(pointer)
    if obj is None:
        return None
    material = obj.read()
    textures = []
    for name, value in material.m_SavedProperties.m_TexEnvs:
        target = resolve(value.m_Texture)
        if target is None:
            continue
        sample = target.read()
        bundle = cab_paths.get(target.assets_file.name.lower())
        if bundle is None:
            continue
        row = lookup.get((bundle, sample.m_Name))
        if row is None or row["colorspace"] != "1":
            continue
        if map_role(row["name"], row["colorspace"]) != "color":
            continue
        priority = 0 if name == "_BaseMap" else 1 if name in ("_MainTex", "Texture2D_380DA1A9", "Texture2D_72456657") else 2
        textures.append((priority, int(row["id"])))
    return min(textures)[1] if textures else None


def map_role(name, space):
    name = name.lower()
    if re.search(r"nml|normal|_norm(?:_|$)", name):
        return "normal"
    if re.search(r"lightmap|shadowmask", name):
        return "lighting"
    if re.search(r"mask|_mass|_occ|_spc|_metal|_rough", name):
        return "data"
    if space != "1":
        return "data"
    return "color"


class Glb:
    def __init__(self):
        self.data = bytearray()
        self.doc = {"asset": {"version": "2.0", "generator": "GAW Super Mario RPG catalog"},
                    "scene": 0, "scenes": [{"nodes": []}], "nodes": [], "meshes": [],
                    "images": [], "textures": [], "materials": [], "bufferViews": [],
                    "accessors": [], "buffers": [{"byteLength": 0}]}
        self.images = {}

    def view(self, data, target=None):
        self.data.extend(b"\0" * (-len(self.data) % 4))
        record = {"buffer": 0, "byteOffset": len(self.data), "byteLength": len(data)}
        if target:
            record["target"] = target
        self.data.extend(data)
        self.doc["bufferViews"].append(record)
        return len(self.doc["bufferViews"]) - 1

    def accessor(self, array, kind, component, target, bounds=False):
        record = {"bufferView": self.view(array.tobytes(), target), "componentType": component,
                  "count": len(array), "type": kind}
        if bounds:
            record["min"] = array.min(axis=0).tolist()
            record["max"] = array.max(axis=0).tolist()
        self.doc["accessors"].append(record)
        return len(self.doc["accessors"]) - 1

    def material(self, asset, stock):
        if asset not in self.images:
            index = len(self.doc["materials"])
            self.images[asset] = index
            material = {"name": f"Texture {asset}", "doubleSided": True,
                        "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}
            if asset is not None:
                image_index = len(self.doc["images"])
                file = stock/f"{asset:05d}_m0.png"
                self.doc["images"].append({"name": f"texture-{asset}", "mimeType": "image/png",
                                          "bufferView": self.view(file.read_bytes())})
                self.doc["textures"].append({"source": image_index})
                material["pbrMetallicRoughness"]["baseColorTexture"] = {"index": image_index}
                with Image.open(file) as check:
                    if check.convert("RGBA").getchannel("A").getextrema()[0] < 250:
                        material.update(alphaMode="MASK", alphaCutoff=0.5)
            self.doc["materials"].append(material)
        return self.images[asset]

    def add(self, name, positions, uv, triangles, material_ids, stock):
        pos = self.accessor(positions, "VEC3", 5126, 34962, True)
        tex = self.accessor(uv, "VEC2", 5126, 34962)
        primitives = []
        for ids, material in zip(triangles, material_ids):
            if not len(ids):
                continue
            idx = self.accessor(ids.reshape(-1), "SCALAR", 5125, 34963)
            primitives.append({"attributes": {"POSITION": pos, "TEXCOORD_0": tex},
                               "indices": idx, "material": self.material(material, stock)})
        if primitives:
            index = len(self.doc["nodes"])
            self.doc["nodes"].append({"name": name, "mesh": index})
            self.doc["meshes"].append({"name": name, "primitives": primitives})
            self.doc["scenes"][0]["nodes"].append(index)

    def write(self, output):
        if not self.doc["meshes"]:
            raise ValueError(f"No renderable meshes for {output.name}")
        self.data.extend(b"\0" * (-len(self.data) % 4))
        self.doc["buffers"][0]["byteLength"] = len(self.data)
        text = json.dumps(self.doc, separators=(",", ":"), ensure_ascii=True).encode()
        text += b" " * (-len(text) % 4)
        with output.open("xb") as f:
            f.write(struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(self.data)))
            f.write(struct.pack("<I4s", len(text), b"JSON"))
            f.write(text)
            f.write(struct.pack("<I4s", len(self.data), b"BIN\0"))
            f.write(self.data)


def load_assets(aa, extra):
    env = UnityPy.Environment()
    cab_paths, files = {}, {}
    for rel in dict.fromkeys([f"{ASSETS}/{item}" for item in DEPENDENCIES] + [ROOM] + extra):
        relative=Path(rel)
        if relative.is_absolute() or ".." in relative.parts:
            raise ValueError(f"Bundle path must be inside the Addressables root: {rel}")
        bundle = env.load_file(str(aa/rel))
        versions = [file for file in bundle.files.values() if hasattr(file, "objects")]
        for file in versions:
            cab_paths[file.name.lower()] = rel
        files[rel] = max(versions, key=lambda file: len(file.objects))
    return env, files, cab_paths



def posed_positions(scene, renderer, mesh, handler, positions, transform):
    bones = getattr(renderer, "m_Bones", None)
    binds = mesh.m_BindPose or []
    if not bones or len(bones) != len(binds) or not handler.m_BoneWeights:
        return positions @ transform[:3, :3].T + transform[:3, 3]
    operators = []
    for pointer, bind in zip(bones, binds):
        inverse = np.asarray([[getattr(bind, f"e{r}{c}") for c in range(4)] for r in range(4)])
        operators.append(scene.world(pointer.path_id) @ inverse if pointer.path_id else transform)
    weights = np.asarray(handler.m_BoneWeights, dtype=np.float64)
    indices = np.asarray(handler.m_BoneIndices, dtype=np.intp)
    if np.any((weights > 0) & ((indices < 0) | (indices >= len(bones)))):
        raise ValueError(f"{mesh.m_Name}: invalid bone weights")
    indices = np.where(weights > 0, indices, 0)
    positions_h = np.column_stack((positions, np.ones(len(positions))))
    by_bone = np.einsum("nkrc,nc->nkr", np.asarray(operators)[indices], positions_h)
    weight_sum = weights.sum(axis=1, keepdims=True)
    result = np.einsum("nkr,nk->nr", by_bone, weights)[:, :3]
    result /= np.maximum(weight_sum, 1e-12)
    empty = weight_sum[:, 0] <= 1e-12
    result[empty] = positions[empty] @ transform[:3, :3].T + transform[:3, 3]
    return result


def geometry(profile, scene, rows, cab_paths, lookup):
    result, skips = [], Counter()
    for name, renderer, mesh, transform in rows:
        source = resolve(mesh)
        if source is None:
            skips["missing external mesh"] += 1
            continue
        obj = source.read()
        h = MeshHandler(obj)
        h.process()
        positions = np.asarray(h.m_Vertices, dtype=np.float64)
        if not len(positions) or h.m_UV0 is None:
            skips["mesh without UVs"] += 1
            continue
        uv = np.asarray(h.m_UV0, dtype="<f4")[:, :2].copy()
        positions = posed_positions(scene, renderer, obj, h, positions, scene.world(transform))
        positions[:, 0] *= -1
        positions = positions.astype("<f4")
        faces = h.get_triangles()
        mats = [material_color(ptr, cab_paths, lookup) for ptr in renderer.m_Materials]
        if not any(item is not None for item in mats):
            skips["material without a resolved base color"] += 1
            continue
        valid = min(len(mats), len(faces))
        triangles = [np.asarray(faces[i], dtype="<u4")[:, [0, 2, 1]].copy()
                     if faces[i] else np.zeros((0,3),dtype="<u4") for i in range(valid)]
        if any(len(x) and x.max() >= len(positions) for x in triangles):
            raise ValueError(f"{name}: index out of bounds")
        result.append((name, positions, uv, triangles, mats[:valid]))
    return result, dict(skips)


def prepare_models(files, cabs, index, extra):
    profiles = (
        ("mario", "Mario", "Character", f"{ASSETS}/{MARIO}"),
        ("hammer-statue", "Hammer statue", "Item", f"{ASSETS}/{STATUE}"),
        ("wall-torch", "Wall torch", "Item", f"{ASSETS}/{TORCH}"),
        ("bowsers-keep-opening", "Bowser's Keep opening room", "Environment", ROOM),
    )
    models = []
    profiles += tuple((record["id"], record["name"], record["kind"], record["bundle"]) for record in extra)
    selectors = {record["id"]: record for record in extra}
    for id, name, kind, bundle in profiles:
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}",id) or kind not in ("Character","Item","Environment"):
            raise ValueError(f"Invalid model profile: {id} / {kind}")
        scene = Scene(files[bundle])
        mesh_rows = list(scene.renderer_rows())
        if id in selectors:
            selector=selectors[id]
            pattern=re.compile(selector.get("renderer_regex", "."))
            mesh_rows=[row for row in mesh_rows if pattern.search(row[0])]
            if selector.get("first_only"):
                mesh_rows=mesh_rows[:1]
        elif id == "mario":
            mesh_rows = [row for row in mesh_rows if row[0] == "mario_new3" and any(
                ptr.deref().read().m_Name == "p0001_base" for ptr in row[1].m_Materials
            )][:1]
        elif id == "hammer-statue":
            names = ("000_0252_statue_ddi", "001_0252_statue")
            mesh_rows = [next(row for row in mesh_rows if row[0] == n) for n in names]
        elif id == "wall-torch":
            names = ("000_0003_candle_01", "001_0003_candle_02", "002_0003_candle_03")
            mesh_rows = [row for row in mesh_rows if row[0] in names]
        else:
            mesh_rows = [row for row in mesh_rows if not re.search(r"^(VL|z_|default_wall)", row[0])]
        data, skips = geometry(id, scene, mesh_rows, cabs, index)
        if not data:
            raise ValueError(f"No exportable geometry for {id}. {skips}")
        models.append((id, name, kind, data, skips))
        print(id, len(data), skips, flush=True)
    return models


def decode_stock(args, target, ids):
    (target/"dump").mkdir(parents=True)
    targets = []
    for id in sorted(ids):
        name=f"{id:05d}_m0.png"
        cached=args.stock_cache/name if args.stock_cache else None
        if cached is not None and cached.is_file():
            os.link(cached,target/"dump"/name)
        else:
            targets.append(id)
    log = target/"decode.log"
    with log.open("xb") as f:
        for start in range(0, len(targets), 45):
            group = targets[start:start+45]
            subprocess.run([str(args.decoder),"dump","--manifest",str(args.manifest),
                "--aa",str(args.aa),"--out",str(target),"--ids",",".join(map(str,group))],
                stdout=f,stderr=subprocess.STDOUT,check=True)
    for id in targets:
        path=target/"dump"/f"{id:05d}_m0.png"
        if not path.is_file():
            raise FileNotFoundError(f"Texture {id} failed to decode. See {log}")
    return target/"dump"


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--aa",type=Path,required=True,help="Switch Addressables root in the owned game extraction")
    p.add_argument("--manifest",type=Path,required=True,help="Texture manifest from the local Recomp survey")
    p.add_argument("--decoder",type=Path,required=True,help="Local Recomp texture_check executable")
    p.add_argument("--scope",type=Path,help="Optional texture manifest subset to add to the catalog")
    p.add_argument("--stock-cache",type=Path,help="Reuse previously decoded PNGs from this exact extraction")
    p.add_argument("--profiles",type=Path,help="JSON array of additional model profiles")
    p.add_argument("--out",type=Path,required=True,help="New catalog folder")
    args=p.parse_args()
    args.out.mkdir(exist_ok=True)
    for path in args.out.iterdir():
        if path.name not in {"models", "inbox"} or not path.is_dir() or any(path.iterdir()):
            raise FileExistsError("Catalog output must be a new or empty directory")
    (args.out/"models").mkdir(exist_ok=True)
    (args.out/"inbox").mkdir(exist_ok=True)
    extra=json.loads(args.profiles.read_text(encoding="utf-8")) if args.profiles else []
    extra_bundles=[name for record in extra for name in (record["bundle"],*record.get("dependencies",[]))]
    env, files, cabs=load_assets(args.aa,extra_bundles)
    manifest=rows(args.manifest)
    by_name={(row["bundle"],row["name"]):row for row in manifest}
    by_id={int(row["id"]):row for row in manifest}
    models=prepare_models(files,cabs,by_name,extra)
    ids={id for _,_,_,data,_ in models for _,_,_,_,mats in data for id in mats if id is not None}
    if args.scope:
        # The core decoder handles standard 2D images. Layered HDR maps stay in the Recomp export.
        ids.update(int(row["id"]) for row in rows(args.scope)
                   if row["image_count"]=="1" and row["unity_fmt"] not in ("24","25"))
    else:
        ids.update(i for i,row in by_id.items() if row["bundle"] in
                   (f"{ASSETS}/{MARIO}",f"{ASSETS}/{STATUE}",f"{ASSETS}/{TORCH}",ROOM)
                   and row["image_count"]=="1" and row["unity_fmt"] not in ("24","25"))
    ids.update(i for i,row in by_id.items() if row["bundle"]==ROOM and row["image_count"]=="1" and row["unity_fmt"] not in ("24","25"))
    source=decode_stock(args,args.out/"stock",ids)
    catalog=[]
    report={}
    for id,name,kind,data,skips in models:
        glb=Glb()
        for item in data:
            glb.add(*item,source)
        file=args.out/"models"/f"{id}.glb"
        glb.write(file)
        catalog.append({"id":id,"name":name,"kind":kind,"file":file.relative_to(args.out).as_posix()})
        report[id]={"meshes":len(data),"triangles":sum(len(tri) for _,_,_,faces,_ in data for tri in faces),"unresolved":skips}
    for id in sorted(ids):
        row=by_id[id]
        file=source/f"{id:05d}_m0.png"
        catalog.append({"id":f"texture-{id}","name":row["name"],"kind":"Texture",
                        "map":map_role(row["name"],row["colorspace"]),"file":file.relative_to(args.out).as_posix()})
    with (args.out/"catalog.json").open("x",encoding="utf-8") as f:
        json.dump({"version":1,"game":"smrpg","assets":catalog},f,indent=2)
    with (args.out/"export-verification.json").open("x",encoding="utf-8") as f:
        json.dump({"models":report,"textures":len(ids)},f,indent=2)
    print(len(models),"models and",len(ids),"textures",flush=True)


if __name__=="__main__":
    main()
