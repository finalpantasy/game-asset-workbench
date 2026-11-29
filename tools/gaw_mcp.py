"""Serve Game Asset Workbench tools over MCP stdio for one local project."""

import argparse
import json
import math
import os
import re
import shutil
import signal
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path


SCRIPTS = Path(__file__).resolve().parent
VERSIONS = {"2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"}
WRITES = {"new_file", "new_dir", "height_output"}
FILE_KINDS = {"file", "dir", "heightfield", "height_map", *WRITES}
VIEW_SIDECARS = ("guide.png", "ids.png", "depth.png", "view.json")


@dataclass(frozen=True)
class Field:
    name: str
    kind: str
    flag: str = ""
    optional: bool = False

    def schema(self):
        if self.kind in {"views", "strings", "files"}:
            return {"type": "array", "items": {"type": "string"}, "minItems": 1}
        if self.kind == "named_files":
            return {"type": "object", "additionalProperties": {"type": "string"}, "minProperties": 1,
                    "description": "Names mapped to project-relative files"}
        kind = {"bool": "boolean", "int": "integer", "number": "number"}.get(self.kind, "string")
        schema = {"type": kind}
        if self.kind == "int":
            schema["minimum"] = 0
        if self.kind in FILE_KINDS:
            schema["description"] = "Path relative to the server's project folder"
        return schema


@dataclass(frozen=True)
class Tool:
    description: str
    backend: str
    command: tuple
    fields: tuple
    statuses: tuple = (0,)
    json_output: bool = True
    report_file: str | None = None
    read_only: bool | None = None

    def describe(self, name):
        return {
            "name": name,
            "description": self.description,
            "inputSchema": {
                "type": "object", "additionalProperties": False,
                "properties": {item.name: item.schema() for item in self.fields},
                "required": [item.name for item in self.fields if not item.optional],
            },
            "annotations": {
                "readOnlyHint": self.read_only if self.read_only is not None else all(item.kind not in WRITES for item in self.fields),
                "destructiveHint": False,
            },
        }


LOOP = (
    Field("start", "int", "--start", True), Field("end", "int", "--end", True),
    Field("tags", "bool", "--tags", True), Field("end_inclusive", "bool", "--end-inclusive", True),
    Field("preview", "new_file", "--preview", True),
)
CLIP = (
    Field("clip", "text", "--clip", True), Field("clip_index", "int", "--clip-index", True),
)


def options(kind, *names):
    return tuple(Field(name.replace("-", "_"), kind, "--" + name, True) for name in names)


HEIGHT_OPTIONS = (*options("number", "min", "max", "cell", "sea"), *options("text", "origin"))
TERRAIN_FOLDER = (Field("heightfield", "heightfield"), Field("output", "new_dir", "--out-dir"))
BAKE_FOLDER = (Field("model", "file"), Field("output", "new_dir", "--out-dir"))
BAKE_VIEWS = (Field("views", "views", "--view", True), *options("int", "size"),
              *options("number", "fill", "time"), *options("text", "clip"), *options("bool", "ortho"))
BAKE_PAINT = (Field("view_dir", "dir", "--view-dir"), Field("paints", "named_files", "--paint"),
              *options("number", "reg-scale-tol", "reg-rot-tol", "reg-min-ncc"))
BAKE_PARTS = (Field("mask_meshes", "strings", "--mask-mesh", True), *options("text", "mask-part"))
BAKE_MASK = (Field("masks", "named_files", "--mask-png", True), *BAKE_PARTS)

BAKE_WARP = (Field("paint_masks", "named_files", "--paint-mask", True),
             *options("bool", "local-warp"), *options("number", "warp-max"))

TOOLS = {
    "gaw_locks": Tool("Measure visible locks on a stock hair mesh.", "gaw", ("locks",), (
        Field("model", "file"), Field("output", "new_dir", "--out-dir"),
        Field("parts", "dir", "--parts", True), *options("text", "mesh", "sheet"),
    ), report_file="locks.json"),
    "gaw_lockkit_cards": Tool("Build pointed hair cards with one reusable 4K atlas.", "cards", ("--mode", "cards"), (
        Field("locks", "file"), Field("output", "new_dir"),
        Field("atlas", "file", "--atlas", True), *options("number", "max-width"),
    ), report_file="build.json"),
    "gaw_hair_fit": Tool("Locate gaps and stray triangles against a visible hair measurement.", "gaw", ("hair-fit",), (
        Field("model", "file"), Field("visible", "file", "--visible"),
        Field("output", "new_dir", "--out-dir"), *options("text", "mesh"),
        *options("number", "reach", "min-cover"), *options("int", "sample-step"),
    ), (0, 1), report_file="hair-fit.json"),
    "gaw_cut_cards": Tool("Cut stock card geometry to the measured alpha contour.", "cut_cards", (), (
        Field("stock", "file"), Field("measure_dir", "dir"), Field("output", "new_dir"),
    ), report_file="cut.json"),
    "gaw_grade_cap": Tool("Grade the scalp and export a mask for shared strand painting.", "grade_cap", (), (
        Field("model", "file"), Field("stock_sheet", "file"), Field("hd_sheet", "file"),
        Field("cut_dir", "dir"), Field("output", "new_dir"), *options("bool", "strand-mask"),
    ), report_file="scalp-cap.json"),
    "gaw_strand_paint": Tool("Share a 3D strand field across cards and scalp, with optional hairline sealing.", "strands", (), (
        Field("model", "file", "--cross-mesh"), Field("locks", "file", "--locks"),
        Field("cap_mask", "file", "--cap-mask"), Field("output", "new_file", "--out"),
        *options("text", "card-mesh", "cap-mesh"), *options("number", "strength", "seal-max-gap"),
        *options("bool", "seal-hairline"),
    ), report_file=".strands.json"),
    "gaw_graft": Tool("Graft a donor mesh onto a base rig and run compare and deform-check.", "gaw", ("graft",), (
        Field("model", "file"), Field("source", "file", "--from"), Field("part", "text", "--part"),
        Field("output", "new_file", "--out"), Field("locks", "file", "--locks", True),
        Field("stock", "file", "--stock", True), Field("stock_locks", "file", "--stock-locks", True),
        Field("parts", "dir", "--parts", True), *options("text", "base-mesh", "from-mesh"), *options("int", "steps"),
    ), (0, 1), report_file="graft.json"),
    "gaw_defects": Tool("Locate visual defects and render optional oblique hair macros.", "gaw", ("defects",), (
        Field("model", "file"), Field("output", "new_dir", "--out-dir"), Field("ref", "file", "--ref", True),
        Field("parts", "dir", "--parts", True),
        *options("text", "part", "kinds"), *options("bool", "oblique-macros"),
    ), report_file="defects.json"),
    "gaw_closelook": Tool("Draw shared crops or five oblique hair angles on a reference and candidates.", "gaw", ("closelook",), (
        Field("reference", "file", "--reference"), Field("candidates", "files", "--candidates"),
        Field("output", "new_dir", "--out-dir"), Field("marks", "file", "--marks", True),
        *options("text", "part", "camera", "labels"), *options("bool", "oblique-macros"), *options("int", "cell"),
    ), json_output=False),
    "gaw_gate": Tool("Score a candidate against a local GAW gate specification.", "gaw", ("gate",), (
        Field("model", "file"), Field("spec", "file", "--spec"), Field("output", "new_dir", "--out-dir"),
    ), (0, 1), report_file="gate-report.json"),
    "gaw_vfx_particles": Tool("Build seeded particle layers from a recipe or preset. Includes an HTML editor, a C# sampler, and optional Unity mesh source and textures.",
                              "vfx", (), (
        Field("preset", "text", "--preset", True), Field("recipe", "file", "--recipe", True),
        Field("output", "new_dir", "--out-dir"), *options("number", "time", "preview-bloom"),
        *options("text", "emitter", "preview-renderer", "csharp-id"),
        Field("preview_stage", "file", "--preview-stage", True),
        *options("bool", "unity-mesh"),
    ), report_file="vfx-report.json"),
    "gaw_vfx_flipbook": Tool("Bake transparent particle sprite sheets with frame timing and a shared pivot. Views: xy, zy, xz, or 3q (three-quarter).",
                             "flipbook", (), (
        Field("preset", "text", "--preset", True), Field("recipe", "file", "--recipe", True),
        Field("output", "new_dir", "--out-dir"), *options("int", "fps", "size", "columns"),
        *options("text", "view"),
    ), report_file="flipbook.json"),
    "gaw_vfx_capture_review": Tool("Compare native FFIX captures or fit a particle recipe to a stock cue window.",
                                   "capture", (), (
        Field("stock", "dir", "--stock"), Field("candidate", "dir", "--candidate", True),
        Field("output", "new_dir", "--out-dir"), *options("text", "cue"), *options("bool", "encode-video"),
        Field("recipe", "file", "--recipe", True), *options("text", "fit-start", "fit-end", "csharp-id"),
    ), report_file="capture-review.json"),
    "gaw_scene_patch": Tool("Fit and color-match a masked PNG replacement, replay paint or clone touchups, and map residual purple drift.",
                            "gaw", ("scene-patch",), (
        Field("source", "file"), Field("patch", "file"), Field("mask", "file", "--mask"),
        Field("output", "new_dir", "--out-dir"), *options("number", "strength", "purple-strength"),
        *options("text", "at", "fit", "source-sample", "patch-sample"),
        *options("int", "defringe"), Field("strokes", "file", "--strokes", True),
    ), report_file="scene-patch.json"),
    "gaw_texture_mask_check": Tool("Check a painted PNG against its Mark & Fix mask.", "gaw",
                                   ("textures", "check", "--json"), (
        Field("before", "file"), Field("after", "file"), Field("mask", "file", "--mask"),
        Field("allow_alpha", "bool", "--allow-alpha", True),
        Field("require_change", "bool", "--require-change", True),
    ), (0, 2)),
    "gaw_texture_paint": Tool("Replay paint and clone strokes inside a grayscale atlas mask and verify protected pixels.",
                              "gaw", ("textures", "paint"), (
        Field("source", "file"), Field("recipe", "file"), Field("mask", "file", "--mask"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="texture-paint.json"),
    "gaw_texture_uv_mask": Tool("Export a base-color atlas, paintable UV mask, and overlay of texels locked by other material uses.",
                               "gaw", ("textures", "uv-mask"), (
        Field("model", "file"), Field("image_index", "int", "--image-index"),
        Field("mesh_index", "int", "--mesh-index"), *options("int", "primitive-index"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="uv-mask.json"),
    "gaw_texture_usage": Tool("List textures and the GLB material slots using them.", "gaw",
                              ("textures", "--usage", "--json"), (Field("model", "file"),)),
    "gaw_extract_texture": Tool("Extract one embedded texture to a new file.", "gaw",
                                ("textures", "--json"), (
        Field("model", "file"), Field("image_index", "int", "--extract"), Field("output", "new_file", "--out"),
    )),
    "gaw_swap_texture": Tool("Replace one texture and save a verified new GLB.", "gaw", ("swap", "--json"), (
        Field("model", "file"), Field("image_index", "int", "--image-index"),
        Field("png", "file", "--png"), Field("output", "new_file", "--out"),
    )),
    "gaw_compare": Tool("Compare the textures, geometry, rig, weights, and clips in two GLBs.", "gaw",
                        ("compare", "--json"), (
        Field("before", "file"), Field("after", "file"),
        Field("tolerance", "int", "--tol", True), Field("fail_on", "text", "--fail-on", True),
    ), (0, 2)),
    "gaw_compare_tree": Tool("Compare the GLBs in two project folders.", "gaw",
                             ("compare-tree", "--json"), (
        Field("before", "dir"), Field("after", "dir"),
        Field("fail_on", "text", "--fail-on", True),
    ), (0, 2)),
    "gaw_inventory": Tool("List GLBs and basic asset information under a project folder.", "gaw",
                          ("inventory", "--json"), (Field("folder", "dir"),)),
    "gaw_report": Tool("Inspect the geometry and texture metadata of a GLB.", "gaw",
                       ("report", "--json"), (Field("model", "file"),)),
    "gaw_uv": Tool("Inspect a GLB's UV layout and optional named part.", "gaw", ("uv", "--json"), (
        Field("model", "file"), Field("part", "text", "--part", True),
    )),
    "gaw_clips": Tool("List animation clips and keyframes in a GLB.", "gaw", ("clips", "--json"), (
        Field("model", "file"), *CLIP,
    )),
    "gaw_sprite_sheet": Tool("Render a clip into a new sprite sheet. Supply a clip name or index.", "gaw",
                             ("sprite-sheet", "--json"), (
        Field("model", "file"), *CLIP, Field("output", "new_file", "--out"),
        Field("frames", "int", "--frames", True), Field("columns", "int", "--columns", True),
        Field("size", "int", "--size", True),
    )),
    "gaw_sprite_frames": Tool("Build a Godot SpriteFrames resource from a sprite-sheet manifest.", "gaw",
                               ("sprite-frames", "--json", "--project-only"), (
        Field("manifest", "file"), Field("output", "new_file", "--out"),
    )),
    "gaw_render": Tool("Save a still image of a GLB without opening the viewer.", "gaw", ("render",), (
        Field("model", "file"), Field("output", "new_file", "--out"),
        Field("yaw", "number", "--yaw", True), Field("size", "int", "--size", True),
        Field("model_only", "bool", "--model-only", True), *CLIP,
    ), json_output=False),
    "gaw_sculpt": Tool("Replay a localized shape recipe on a GLB and verify non-shape data.", "gaw", ("sculpt",), (
        Field("model", "file"), Field("recipe", "file"), Field("output", "new_dir", "--out-dir"),
        *options("text", "review-clip"), *options("int", "review-samples"),
    ), report_file="shape-report.json"),
    "gaw_request": Tool("Read a saved Mark & Fix request JSON.", "gaw", ("requests", "show", "--json"), (
        Field("request", "file"),
    )),
    "gaw_ffix_search": Tool("Find fields in a local FFIX reference library.", "gaw",
                            ("ffix", "search", "--json"), (
        Field("query", "text", optional=True),
        Field("actor", "text", "--actor", True), Field("limit", "int", "--limit", True),
    )),
    "gaw_ffix_field": Tool("Inspect a field in a local FFIX reference library.", "gaw",
                           ("ffix", "field", "--json"), (
        Field("id", "text"),
    )),
    "gaw_ffix_model": Tool("Find a model and its reference sheet in a local FFIX library.", "gaw",
                            ("ffix", "model", "--json"), (
        Field("key", "text"),
        Field("kind", "text", "--kind", True),
    )),
    "gaw_deform": Tool("Measure animation-induced mesh folds and pinches in two GLBs.", "gaw",
                       ("deform", "--json"), (
        Field("before", "file"), Field("after", "file"),
        Field("clips", "text", "--clips", True), Field("steps", "int", "--steps", True),
    )),
    "gaw_character_references": Tool("Align front and side PNGs from landmarks and measure character proportions.", "gaw",
                                    ("character-references",), (
        Field("front", "file"), Field("side", "file"), Field("landmarks", "file", "--landmarks"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="reference-report.json"),
    "gaw_character_scene": Tool("Assemble a rigged body, calibrated references, and compatible character layers in Blender.", "gaw",
                               ("character-scene",), (
        Field("references", "dir", "--references"), Field("body", "file", "--body"),
        Field("output", "new_dir", "--out-dir"),
        *(Field(role, "file", "--" + role, True) for role in ("face", "hair", "armor")),
        *options("text", "face-bone", "hair-bone", "armor-bone"),
    ), report_file="character-scene.json"),
    "gaw_character_layer_check": Tool("Locate intersections of the body with face, hair and armor at rest and during a Blender action.",
                                     "gaw", ("character-layer-check",), (
        Field("scene", "file"), Field("output", "new_dir", "--out-dir"),
        *options("text", "clip"), *options("int", "samples"),
    ), report_file="layer-check.json"),
    "gaw_weights": Tool("Transfer skin weights or adopt the reference rig. Writes weighted.glb and weights.json.", "gaw",
                        ("weights",), (
        Field("model", "file"), Field("reference", "file", "--from"), Field("output", "new_dir", "--out"),
        *options("bool", "adopt-skeleton", "use-battle-meshes", "keep-cuts", "polish"),
        *options("text", "bones", "zero-bones", "repair-mode"),
        *options("int", "rings", "repair", "repair-reach"),
        *options("number", "smooth", "max-dist", "fit-tol", "radial", "soften", "joint-blend",
                 "repair-smooth", "repair-sharpen", "repair-pull", "repair-anchor"),
    ), report_file="weights.json"),
    "gaw_deform_check": Tool("Pose a skinned GLB through its clips and report deformation and weight faults.", "gaw",
                             ("deform-check",), (
        Field("model", "file"), Field("output", "new_dir", "--out-dir"),
        Field("reference", "file", "--ref", True), *options("text", "clips"),
        *options("int", "steps", "top", "size"), *options("bool", "all-meshes"),
    ), (0, 1), report_file="deform.json"),
    "gaw_fbx": Tool("Export a Memoria-compatible FBX and compare its readback against the source GLB.", "gaw",
                    ("fbx", "--readback"), (
        Field("model", "file"), Field("output", "new_dir", "--out"),
        *options("int", "geo-id"), *options("number", "scale"),
        *options("bool", "mod-layout", "keep-overlays"),
    ), (0, 1), report_file="readback/readback.json"),
    "gaw_pattern": Tool("Write a sewing-pattern UV layout into a new project folder.", "gaw",
                        ("pattern", "--json"), (
        Field("model", "file"), Field("output", "new_dir", "--out-dir"),
        Field("size", "int", "--size", True),
    ), report_file="checks.json"),
    "gaw_terrain_synth": Tool("Generate a test heightfield. Kinds include island, noise, cone, bumps, trench, and ring.",
                             "gaw", ("terrain", "synth"), (
        Field("kind", "text", "--kind"), Field("output", "new_dir", "--out-dir"),
        *options("int", "nx", "nz", "seed"), *options("number", "cell", "sea"),
        *options("text", "origin"),
    ), json_output=False),
    "gaw_terrain_shade": Tool("Draw a north-up hillshade and optional mask or overlay.", "gaw", ("terrain", "shade"), (
        Field("heightfield", "heightfield"), Field("output", "new_file", "--out"),
        Field("mask", "height_map", "--mask", True), Field("overlay", "height_map", "--overlay", True),
        *HEIGHT_OPTIONS, *options("text", "overlay-mode", "scale"), *options("int", "major"),
        *options("number", "contour", "azimuth", "altitude", "zfactor"),
    ), json_output=False),
    "gaw_terrain_erode": Tool("Erode a heightfield and report whether zero-mask cells stayed fixed.",
                              "gaw", ("terrain", "erode"), (
        *TERRAIN_FOLDER, Field("mask", "height_map", "--mask", True), *HEIGHT_OPTIONS,
        *options("int", "seed", "droplets", "life", "radius", "thermal-iters"),
        *options("number", "inertia", "capacity", "min-slope", "erode", "deposit", "evaporate",
                 "gravity", "talus", "thermal-rate"), *options("bool", "png16"),
    ), report_file="erode-report.json"),
    "gaw_terrain_artifacts": Tool("Check repeated, straight, and unnaturally even terrain features.",
                                  "gaw", ("terrain", "artifacts"), (
        *TERRAIN_FOLDER, *HEIGHT_OPTIONS, *options("int", "window", "min-lag"),
        *options("number", "periodic-max", "line-min", "line-quantile", "line-smooth", "line-gap",
                 "beach-h", "shallow-d", "segment", "coast-cv-min", "coast-even-share", "coast-max"),
    ), (0, 1), report_file="artifacts-report.json"),
    "gaw_terrain_section": Tool("Measure a profile along a polyline of world X,Z pairs separated by semicolons.",
                                "gaw", ("terrain", "section"), (
        *TERRAIN_FOLDER, Field("line", "text", "--line"), *HEIGHT_OPTIONS,
        *options("number", "cross-step", "half-width", "step", "tol"),
    ), report_file="section.json"),
    "gaw_terrain_convert": Tool("Convert between a heightfield pair and a 16-bit height PNG.",
                                "gaw", ("terrain", "convert"), (
        Field("heightfield", "heightfield"), Field("output", "height_output", "--out"), *HEIGHT_OPTIONS,
    ), json_output=False),
    "gaw_bake_guide": Tool("Export paint guides and sidecars for preset views or custom name=yaw,pitch views.",
                           "gaw", ("bake", "--step", "guide"), (*BAKE_FOLDER, *BAKE_VIEWS), json_output=False),
    "gaw_bake_register": Tool("Align painted pictures with saved guide views and report their transforms.",
                              "gaw", ("bake", "--step", "register"), (*BAKE_FOLDER, *BAKE_PAINT, *BAKE_PARTS, *BAKE_WARP, *options("bool", "no-register")), json_output=False),
    "gaw_bake_paint": Tool("Project registered paint onto the GLB atlas and verify the resulting texture edit.",
                           "gaw", ("bake", "--step", "bake"), (
        *BAKE_FOLDER, *BAKE_PAINT, *BAKE_MASK, *BAKE_WARP, *options("int", "pad", "seam-radius"),
        *options("number", "gate", "grazing-deg", "grazing-full-deg", "sharp-power", "palette-tol"),
        *options("bool", "palette-guard", "flow-seams"),
        *options("bool", "no-register", "no-seam", "allow-shared", "leak-check"),
    ), report_file="bake-report.json"),
    "gaw_bake_demo": Tool("Run GAW's controlled texture-bake demonstration on a model.",
                          "gaw", ("bake", "--step", "demo"), (
        *BAKE_FOLDER, *BAKE_VIEWS, *BAKE_PARTS, *options("number", "gate"), *options("int", "pad"),
    ), report_file="bake-report.json"),
    "gaw_bake_roundtrip": Tool("Bake stock views onto a pattern layout and measure the reconstruction.",
                               "gaw", ("bake", "--step", "roundtrip"), (
        *BAKE_FOLDER, Field("pattern", "file", "--pattern"),
        *options("int", "size", "up"), *options("number", "fill", "sharp-power"),
    ), report_file="roundtrip-report.json"),
    "gaw_audio_loop": Tool("Check or discover music loop points and optionally write a seam preview.", "audio",
                           ("loop",), (
        Field("audio", "file"), *LOOP, Field("candidates", "int", "--candidates", True),
    )),
    "gaw_audio_rank": Tool("Rank renders for listening review using local orchestra references.", "audio",
                           ("rank",), (Field("reference", "dir"), Field("renders", "dir"))),
    "gaw_audio_profile": Tool("Profile the source codec and bandwidth for a restoration trial.", "remaster",
                              ("profile",), (
        Field("audio", "file"), Field("known_clean", "bool", "--known-clean", True),
    )),
    "gaw_audio_restore_check": Tool("Compare restoration timing and map the original loop.", "remaster",
                                    ("compare",), (
        Field("source", "file"), Field("candidate", "file"), *LOOP,
    ), (0, 2)),
    "gaw_audio_mix": Tool("Edit and mix stems and bounce a measured stereo master. Supply a session or project-relative stems.",
                          "mix", ("render",), (
        Field("session", "file", "--session", True), Field("stems", "strings", "--stem", True),
        Field("export_stems", "bool", "--export-stems", True),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="mix-report.json"),
    "gaw_audio_mix_compare": Tool("Render and level-match two saved mixes for a blind A/B review at the same timeline position.",
                                  "mix", ("compare",), (
        Field("approved", "file", "--approved"), Field("candidate", "file", "--candidate"),
        *options("int", "start", "end"), Field("output", "new_dir", "--out-dir"),
    ), report_file="compare-report.json"),
    "gaw_audio_mix_verify_stems": Tool("Measure whether aligned WAV stems reconstruct a reference mix and write the audible residual.",
                                       "mix", ("verify-stems",), (
        Field("reference", "file", "--reference"), Field("stems", "strings", "--stem"), Field("output", "new_dir", "--out-dir"),
    ), (0, 2), report_file="stem-verification.json"),
    "gaw_audio_cue_import_ffix": Tool("Turn recorded FFIX battle cues into sample-indexed cast, charge, impact, and tail markers.",
                                      "cue", ("import-ffix",), (
        Field("capture", "dir", "--capture"), Field("output", "new_file", "--output"),
        *options("int", "sample-rate"), *options("text", "cast", "charge", "impact", "tail"),
    )),
    "gaw_audio_cue_plan": Tool("Inspect the exact start and selected take for each layer of a cue.",
                               "cue", ("plan",), (
        Field("recipe", "file", "--recipe"), Field("timing", "file", "--timing"), *options("int", "seed"),
    )),
    "gaw_audio_cue_render": Tool("Render a layered cue. Reuse the verified cached bundle when the selected audio and timing match.",
                                 "cue", ("render",), (
        Field("recipe", "file", "--recipe"), Field("timing", "file", "--timing"), Field("cache", "dir", "--cache"),
        *options("int", "seed"), Field("picture", "bool", "--picture", True),
    ), read_only=False),
    "gaw_audio_cue_export_events": Tool("Print selected, edited WAV layers and their event-relative sample offsets.",
                                       "cue", ("export-events",), (
        Field("recipe", "file", "--recipe"), Field("timing", "file", "--timing"), *options("int", "seed"),
        Field("output", "new_dir", "--out-dir"),
    ), read_only=False),
    "gaw_audio_attack_review": Tool("Measure attacks near intended cue points and propose a reversible edit for linked microphones.",
                                    "attack", (), (
        Field("session", "file", "--session"), Field("targets", "file", "--targets"),
        Field("output", "new_file", "--output", True),
    ), read_only=False),
    "gaw_audio_mix_review": Tool("Find low-mid hotspots, contributing clips, and audible tails beyond the loop end.",
                                 "mix-review", (), (
        Field("session", "file", "--session"), *options("int", "start", "end"), *options("number", "threshold-db"),
    )),
    "gaw_audio_library_place_stems": Tool("Plan sample-aligned placements from recorded stem origins, including pickups.",
                                           "library", ("place-stems",), (
        Field("catalog", "file", "--catalog"), Field("assets", "strings", "--asset"), *options("int", "sample-rate"),
    )),
    "gaw_audio_dawproject_export": Tool("Pack an editable DAWproject arrangement with embedded WAVs and GAW session settings.",
                                        "dawproject", ("export",), (
        Field("session", "file", "--session"), Field("output", "new_file", "--output"),
    )),
    "gaw_audio_dawproject_import": Tool("Open a portable DAWproject audio arrangement as a new GAW session.",
                                        "dawproject", ("import",), (
        Field("project", "file", "--project"), Field("output", "new_dir", "--out-dir"),
        Field("reference", "file", "--reference", True),
        *options("int", "sample-rate"),
    )),
    "gaw_audio_reaper_export": Tool("Make an editable REAPER project, downloadable media bundle, and DAWproject reference.",
                                    "reaper", ("export",), (
        Field("session", "file", "--session"), Field("output", "new_dir", "--out-dir"),
    )),
    "gaw_audio_reaper_import": Tool("Import a REAPER audio arrangement as a new GAW session using local project media.",
                                    "reaper", ("import",), (
        Field("project", "file", "--project"), Field("output", "new_dir", "--out-dir"),
        Field("reference", "file", "--reference", True), *options("int", "sample-rate"),
    )),
    "gaw_audio_aaf_export": Tool("Export an AAF with the audible clips and embedded 24-bit audio for Ardour or Logic Pro.",
                                  "aaf", (), (
        Field("session", "file", "--session"), Field("output", "new_file", "--output"),
    )),
    "gaw_audio_jsfx_list": Tool("Find effects in the configured JSFX folder, including REAPER's extensionless files.",
                               "jsfx", ("list",), options("text", "query")),
    "gaw_audio_jsfx_inspect": Tool("Inspect JSFX controls in the configured effects folder.", "jsfx", ("inspect",), (
        Field("effect", "text", "--effect"),
    )),
    "gaw_audio_jsfx_render": Tool("Print a JSFX recipe to a new WAV with latency compensation.", "jsfx", ("render",), (
        Field("source", "file", "--source"), Field("recipe", "file", "--recipe"), *options("int", "sample-rate"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="effect-report.json"),
    "gaw_audio_jsfx_apply": Tool("Print a JSFX effect onto one stem in a new session revision.", "jsfx", ("apply",), (
        Field("session", "file", "--session"), Field("track", "int", "--track"), Field("recipe", "file", "--recipe"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="effect-report.json"),
    "gaw_audio_plugin_list": Tool("Find installed VST3 and CLAP bundles.", "native-fx", ("list",), options("text", "query")),
    "gaw_audio_plugin_inspect": Tool("List effects in an installed bundle or inspect a selected effect's controls.",
                                    "native-fx", ("inspect",), (
        Field("bundle", "text", "--bundle"), *options("text", "effect-id"),
    )),
    "gaw_audio_plugin_apply": Tool("Print a VST3 or CLAP effect onto a stem in a new session revision.",
                                  "native-fx", ("apply",), (
        Field("session", "file", "--session"), Field("track", "int", "--track"), Field("recipe", "file", "--recipe"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="effect-report.json"),
    "gaw_audio_cue_compare": Tool("Render and compare two cue versions on the same timing and take-selection seed.",
                                  "cue", ("compare",), (
        Field("approved", "file", "--approved"), Field("candidate", "file", "--candidate"),
        Field("timing", "file", "--timing"), Field("cache", "dir", "--cache"), *options("int", "seed"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="compare-report.json"),
    "gaw_audio_meter": Tool("Measure integrated loudness, loudness range, and true peak.", "mix", ("measure",), (
        Field("audio", "file"),
    )),
    "gaw_audio_session_inspect": Tool("Read a saved session, normalized clip settings, and available source lengths.", "session", ("inspect",), (
        Field("session", "file", "--session"),
    )),
    "gaw_audio_session_edit": Tool("Write a new session by applying sample-indexed splits, trims, moves, or clip settings.", "session", ("edit",), (
        Field("session", "file", "--session"), Field("edits", "file", "--edits"),
        Field("output", "new_file", "--output"),
    )),
    "gaw_audio_library_add": Tool("Register a project-relative directory of audio exports in the configured registry.", "library", ("add",), (
        Field("id", "text", "--id"), Field("label", "text", "--label"), Field("directory", "dir", "--directory"),
    ), read_only=False),
    "gaw_audio_library_sync": Tool("Sync registered audio libraries, with optional incremental reuse of a prior catalog.", "library", ("sync",), (
        Field("previous", "file", "--previous", True), Field("output", "new_dir", "--out-dir"),
    ), report_file="sync-report.json"),
    "gaw_audio_library_search": Tool("Search local audio by filename, library, stem, or UCS CatID, category, and synonyms.", "library", ("search",), (
        Field("catalog", "file", "--catalog"), *options("text", "query", "library", "category"), *options("int", "limit", "offset"),
    )),
    "gaw_audio_library_ucs_lookup": Tool("Find UCS CatIDs by category, subcategory, or synonym.", "library", ("ucs",), (
        *options("text", "query", "category"), *options("int", "limit", "offset"),
    )),
    "gaw_audio_library_tag_ucs": Tool("Set a UCS CatID on a catalog asset, or pass clear=true to remove its correction.", "library", ("tag-ucs",), (
        Field("catalog", "file", "--catalog"), Field("asset", "text", "--asset"),
        *options("text", "cat-id"), *options("bool", "clear"),
    ), read_only=False),
    "gaw_audio_library_arrange": Tool("Copy registered audio assets into a project and write a Music Workshop session.", "library", ("arrange",), (
        Field("catalog", "file", "--catalog"), Field("layout", "file", "--layout"),
        Field("output", "new_dir", "--out-dir"),
    ), report_file="import-report.json"),
    "gaw_audio_library_review_stems": Tool("Compare a saved session's source copies to current exports and return IDs for safe replacements.",
                                           "library", ("review-stems",), (
        Field("catalog", "file", "--catalog"), Field("session", "file", "--session"),
    )),
    "gaw_audio_library_revise_stems": Tool("Apply selected stem approvals from a fresh review to a new session, preserving source trims and loop timing.",
                                           "library", ("revise-stems",), (
        Field("catalog", "file", "--catalog"), Field("session", "file", "--session"),
        Field("approvals", "strings", "--approval"), Field("output", "new_dir", "--out-dir"),
    ), report_file="import-report.json"),
    "gaw_audio_library_compare_stems": Tool("Render a level-matched A/B review of selected stem replacements before saving a new take.",
                                            "library", ("compare-stems",), (
        Field("catalog", "file", "--catalog"), Field("session", "file", "--session"),
        Field("approvals", "strings", "--approval"), *options("int", "start", "end"), Field("output", "new_dir", "--out-dir"),
    ), report_file="compare-report.json"),
    "gaw_face_fit_setup": Tool("Create editable facial controls in a new Blender file.", "blender", ("setup",), (
        Field("scene", "file"), Field("output", "new_file"), Field("object", "text", "--object"),
        Field("config", "file", "--config"),
    )),
    "gaw_face_fit": Tool("Fit Blender landmark controls and save a new scene with the shape key.", "blender", ("fit",), (
        Field("scene", "file"), Field("output", "new_file"), Field("object", "text", "--object"),
        Field("targets", "file", "--targets", True),
    )),
}


def executable(name):
    path = shutil.which(name)
    if path is None:
        raise ValueError(f"Executable not found: {name}")
    return str(Path(path).resolve())


def relative_path(value, kind, root):
    if not isinstance(value, str) or not value:
        raise ValueError("Pass a nonempty project-relative path")
    path = Path(value)
    if path.anchor or ".." in path.parts:
        raise ValueError("Use paths inside the project folder")
    local = root / path
    resolved = local.resolve()
    if not resolved.is_relative_to(root):
        raise ValueError("Path resolves outside the project folder")
    if kind == "dir" and not resolved.is_dir():
        raise ValueError("Directory does not exist")
    if kind in {"file", "heightfield", "height_map"} and not resolved.is_file():
        raise ValueError("File does not exist")
    if kind in WRITES and (local.is_symlink() or resolved.exists() or not resolved.parent.is_dir()):
        raise ValueError("Output must be a new path in an existing project directory")
    if kind in WRITES:
        for ancestor in resolved.parents:
            if ((ancestor / "FF9.exe").is_file() or (ancestor / "x64/FF9.exe").is_file()) and not resolved.is_relative_to(ancestor / "Modding"):
                raise ValueError("Output belongs outside the installed game or under Modding")
    return str(resolved)


def height_paths(path):
    for suffix in (".hf.json", ".f32"):
        if path.name.endswith(suffix):
            base = path.name.removesuffix(suffix)
            return path.with_name(base + ".hf.json"), path.with_name(base + ".f32")
    raise ValueError("Use a .hf.json, .f32, or PNG heightfield")


def height_path(value, kind, root):
    path = Path(relative_path(value, kind, root))
    if path.suffix.lower() == ".png":
        return str(path)
    header, samples = height_paths(path)
    if kind == "height_output":
        if path != header:
            raise ValueError("Choose a new .hf.json or .png output")
        relative_path(samples.relative_to(root).as_posix(), "new_file", root)
    else:
        relative_path(samples.relative_to(root).as_posix(), "file", root)
        if kind == "heightfield" or header.exists() or header.is_symlink():
            relative_path(header.relative_to(root).as_posix(), "file", root)
    return str(path)


def file_component(name):
    device = name.split(".", 1)[0].rstrip().upper() if isinstance(name, str) else ""
    if (not isinstance(name, str) or not name or name in {".", ".."} or name.startswith("-")
            or name.endswith((".", " "))
            or any(character in '/\\:<>"|?*=' or ord(character) < 32 for character in name)
            or device in {"CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"}
            or re.fullmatch(r"(?:COM|LPT)[1-9¹²³]", device)):
        raise ValueError(f"Unsafe artifact name: {name!r}")
    return name


def view_value(value):
    if not isinstance(value, str):
        raise ValueError("Views must be names or name=yaw,pitch")
    name, delimiter, angles = value.partition("=")
    file_component(name)
    if delimiter:
        try:
            yaw, pitch = map(float, angles.split(","))
            if not math.isfinite(yaw) or not math.isfinite(pitch):
                raise ValueError
        except ValueError:
            raise ValueError("Custom views require finite yaw and pitch in name=yaw,pitch") from None
    return value


def repeated_values(item, value, root):
    if item.kind == "named_files":
        if not isinstance(value, dict) or not value:
            raise ValueError(f"{item.name} requires a name-to-file object")
        if len({name.casefold() for name in value}) != len(value):
            raise ValueError("Artifact names must be distinct")
        return [f"{file_component(name)}={relative_path(path, 'file', root)}"
                for name, path in value.items()]
    if not isinstance(value, list) or not value:
        raise ValueError(f"{item.name} requires a nonempty list")
    if item.kind == "views":
        views = [view_value(view) for view in value]
        if len({view.partition("=")[0].casefold() for view in views}) != len(views):
            raise ValueError("View names must be distinct")
        return views
    if any(not isinstance(text, str) or not text or text.startswith("--") for text in value):
        raise ValueError(f"{item.name} requires text values")
    return value


def argv_values(tool, args, root):
    permitted = {item.name for item in tool.fields}
    if not isinstance(args, dict) or args.keys() - permitted:
        raise ValueError("Pass only arguments listed for this tool")
    argv, outputs = [], {}
    for item in tool.fields:
        if item.name not in args:
            if item.optional:
                continue
            raise ValueError(f"Missing required argument: {item.name}")
        value = args[item.name]
        if item.kind == "files":
            if not isinstance(value, list) or not value:
                raise ValueError(f"{item.name} requires a nonempty list of project files")
            argv.extend([item.flag, *(relative_path(file, "file", root) for file in value)])
            continue
        if item.kind in {"named_files", "strings", "views"}:
            for entry in repeated_values(item, value, root):
                argv.extend([item.flag, entry])
            continue
        if item.kind == "bool":
            if type(value) is not bool:
                raise ValueError(f"{item.name} must be boolean")
            if value:
                argv.append(item.flag)
            continue
        if item.kind in FILE_KINDS:
            if item.kind in {"heightfield", "height_map", "height_output"}:
                value = height_path(value, item.kind, root)
            else:
                value = relative_path(value, item.kind, root)
            if item.kind in WRITES:
                outputs[item.name] = value
        elif item.kind == "int":
            if type(value) is not int or value < 0:
                raise ValueError(f"{item.name} must be a nonnegative integer")
        elif item.kind == "number":
            if type(value) not in (int, float) or not -sys.float_info.max <= value <= sys.float_info.max:
                raise ValueError(f"{item.name} must be a finite number")
        elif not isinstance(value, str) or not value or value.startswith("--") or (not item.flag and value.startswith("-")):
            raise ValueError(f"{item.name} must be text")
        if item.flag:
            argv.append(item.flag)
        argv.append(str(value))
    return argv, outputs


def run(argv, root):
    interrupt = {"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS} if os.name == "nt" else {"start_new_session": True}
    with subprocess.Popen(argv, cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, encoding="utf-8", errors="replace", **interrupt) as child:
        try:
            stdout, stderr = child.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            if os.name == "nt":
                subprocess.run(["taskkill", "/PID", str(child.pid), "/T", "/F"], capture_output=True)
            else:
                os.killpg(child.pid, signal.SIGKILL)
            child.kill()
            child.communicate()
            raise ValueError("The tool exceeded its ten-minute execution limit") from None
        return child.returncode, stdout, stderr


def output_report(stdout, mode, json_output):
    if not json_output:
        return stdout.strip()
    text = stdout.strip()
    if mode == "blender":
        for line in reversed(text.splitlines()):
            if line.startswith("{"):
                text = line
                break
    try:
        return json.loads(text)
    except ValueError as exc:
        raise ValueError("The tool did not return a JSON report") from exc


def bake_inputs(tool, arguments, argv, backend, root):
    if "paints" in arguments:
        guide = Path(arguments["view_dir"])
        for name in arguments["paints"]:
            for suffix in VIEW_SIDECARS:
                relative_path((guide / f"{name}-{suffix}").as_posix(), "file", root)
    if tool.report_file is not None:
        model = argv[0] if "pattern" not in arguments else argv[argv.index("--pattern") + 1]
        status, stdout, stderr = run([*backend, "textures", model, "--json"], root)
        if status != 0:
            raise ValueError((stderr.strip() or "Could not inspect bake texture names")[-2200:])
        for image in output_report(stdout, "gaw", True)["images"]:
            file_component(image["name"].removesuffix(".png"))


def report_path(tool, name, output):
    if tool.report_file is None:
        return None
    if name == "gaw_graft":
        return output.with_name(output.name + ".graft") / tool.report_file
    if name == "gaw_strand_paint":
        return output.with_suffix(tool.report_file)
    return output / tool.report_file


def call_report(tool, name, stdout, output, arguments):
    path = report_path(tool, name, output)
    if path is not None:
        data = json.loads(path.read_text(encoding="utf-8"))
        if name == "gaw_locks":
            return {k: v for k, v in data.items() if k not in {"locks", "hair_tris"}}
        if name in {"gaw_lockkit_cards", "gaw_defects"}:
            return {k: v for k, v in data.items() if k not in {"strips", "defects"}}
        return data
    if name == "gaw_bake_register":
        return {"views": {view: json.loads((output / f"{view}-registration.json").read_text(encoding="utf-8"))
                          for view in arguments["paints"]}}
    return output_report(stdout, tool.backend, tool.json_output)


def call(name, arguments, config):
    tool = TOOLS.get(name) if isinstance(name, str) else None
    if tool is None:
        raise ValueError(f"Unknown tool: {name}")
    argv, outputs = argv_values(tool, arguments, config.root)
    if name in {"gaw_graft", "gaw_strand_paint"}:
        expected = report_path(tool, name, Path(outputs["output"]))
        sibling = expected.parent if name == "gaw_graft" else expected
        relative_path(sibling.relative_to(config.root).as_posix(),
                      "new_dir" if name == "gaw_graft" else "new_file", config.root)
    if name == "gaw_cut_cards":
        relative_path((Path(arguments["measure_dir"]) / "locks.json").as_posix(), "file", config.root)
    if name == "gaw_grade_cap":
        relative_path((Path(arguments["cut_dir"]) / "cut.json").as_posix(), "file", config.root)
        folder = Path(outputs["output"])
        folder.mkdir()
        argv[4] = str(folder / "scalp.png")
    if name == "gaw_gate":
        spec_path = Path(relative_path(arguments["spec"], "file", config.root))
        spec = json.loads(spec_path.read_text(encoding="utf-8"))
        reference = spec.get("reference")
        if not isinstance(reference, str) or not reference:
            raise ValueError("The gate spec needs a reference GLB")
        ref = (config.root / reference).resolve().relative_to(config.root)
        relative_path(ref.as_posix(), "file", config.root)
        if isinstance(spec.get("marks_file"), str):
            marks = (spec_path.parent / spec["marks_file"]).resolve().relative_to(config.root)
            relative_path(marks.as_posix(), "file", config.root)
    if name == "gaw_request":
        request_file = Path(argv[0])
        if request_file.name != "request.json":
            raise ValueError("Select the exported request.json")
        argv[0] = str(request_file.parent)
    if name == "gaw_weights":
        output = Path(outputs["output"])
        argv[argv.index("--out") + 1] = str(output / "weighted.glb")
        argv.extend(["--report", str(output / "weights.json")])
    if tool.backend == "gaw":
        backend = [executable(config.gaw), "--project", str(config.root)]
        if tool.command[0] == "ffix":
            if config.ffix_library is None:
                raise ValueError("Set --ffix-library when starting the server")
            argv.extend(["--library", str(config.ffix_library)])
        if tool.command[0] == "bake":
            bake_inputs(tool, arguments, argv, backend, config.root)
        if name == "gaw_character_scene":
            folder = Path(arguments["references"])
            for filename in ("reference-report.json", "aligned-front.png", "aligned-side.png"):
                relative_path((folder / filename).as_posix(), "file", config.root)
        if name in {"gaw_character_scene", "gaw_character_layer_check"}:
            if config.blender != "blender" or shutil.which(config.blender):
                argv.extend(["--blender", executable(config.blender)])
    elif tool.backend == "blender":
        backend = [executable(config.blender), "-b", "--disable-autoexec", "--python-exit-code", "1",
                   "--python", str(SCRIPTS / "face_fit.py"), "--"]
    else:
        script = {
            "audio": "audio_review.py", "remaster": "audio_remaster.py", "mix": "audio_mix.py",
            "library": "audio_library.py", "session": "audio_session.py", "cue": "audio_cues.py",
            "cards": "lockkit/build_locks.py", "cut_cards": "lockkit/cut_cards.py",
            "grade_cap": "lockkit/grade_cap.py",
            "strands": "texkit/strand_paint.py",
            "attack": "audio_attack.py", "mix-review": "audio_mix_review.py", "dawproject": "audio_dawproject.py",
            "jsfx": "audio_jsfx.py", "native-fx": "audio_native_effects.py",
            "reaper": "audio_reaper.py", "aaf": "audio_aaf.py",
            "vfx": "vfx_particles.py", "flipbook": "vfx_flipbook.py", "capture": "vfx_capture_review.py",
        }[tool.backend]
        backend = [sys.executable, "-B", "-X", "utf8", str(SCRIPTS / script)]
        if tool.backend in {"attack", "mix-review", "dawproject", "jsfx", "native-fx", "reaper", "aaf"} or (tool.backend in {"mix", "session", "cue"} and tool.command[0] != "measure"):
            argv.extend(["--project-root", str(config.root)])
        if tool.backend == "reaper":
            for key in ("projectconverter_lib", "projectconverter_java"):
                if value := getattr(config, key, None):
                    argv.extend(["--" + key.replace("_", "-"), str(value)])
        if tool.backend == "jsfx":
            for key in ("jsfx_host", "jsfx_effects"):
                if value := getattr(config, key, None):
                    argv.extend(["--" + key.replace("_", "-"), str(value)])
        if tool.backend == "library" and tool.command[0] not in {"ucs", "place-stems"}:
            subcommand = tool.command[0]
            registry = config.audio_library_config
            if registry is None and subcommand != "search":
                raise ValueError("Set --audio-library-config to a trusted registry when starting the server")
            if registry is not None and (subcommand != "search" or registry.is_file()):
                argv.extend(["--config", str(registry)])
            if subcommand in {"arrange", "review-stems", "revise-stems", "compare-stems"}:
                argv.extend(["--project-root", str(config.root)])
        if name == "gaw_audio_loop":
            argv.extend(["--pymusiclooper", config.pymusiclooper])
        if name == "gaw_audio_rank":
            for folder in argv[:2]:
                if any(not path.resolve().is_relative_to(config.root) for path in Path(folder).iterdir()):
                    raise ValueError("An audio folder contains a path outside the project")
            argv.extend(["--fadtk", config.fadtk])
    if tool.command[:1] == ("bake",):
        # The native bake parser expects the model before any flags.
        command = ["bake", argv[0], *tool.command[1:], *argv[1:]]
    else:
        command = [*tool.command, *argv]
    status, out, err = run([*backend, *command], config.root)
    if status not in tool.statuses:
        raise ValueError((err.strip() or out.strip() or f"Tool exited with code {status}")[-2200:])
    output = Path(outputs["output"]) if "output" in outputs else None
    if status == 1 and tool.report_file and not report_path(tool, name, output).is_file():
        raise ValueError((err.strip() or out.strip() or "The check did not finish")[-2200:])
    report = call_report(tool, name, out, output, arguments)
    if status == 1 and name in {"gaw_terrain_artifacts", "gaw_deform_check", "gaw_hair_fit", "gaw_gate"}:
        if report.get("pass") is not False:
            raise ValueError((err.strip() or "The check did not finish")[-2200:])
        if name == "gaw_terrain_artifacts" and not (output / "artifacts-overlay.png").is_file():
            raise ValueError((err.strip() or "Terrain analysis did not finish")[-2200:])
    if name == "gaw_fbx" and report.get("passed") is not (status == 0):
        raise ValueError((err.strip() or "FBX readback did not return a verdict")[-2200:])
    result = {"exit_code": status, "report": report}
    if tool.report_file == "bake-report.json":
        result["verification"] = json.loads((output / "FINAL-VERIFICATION.json").read_text(encoding="utf-8"))
    if outputs:
        result["outputs"] = outputs
    if output is not None and output.is_dir():
        result["artifacts"] = [path.relative_to(config.root).as_posix()
                               for path in sorted(output.rglob("*")) if path.is_file()]
    elif name == "gaw_graft":
        reports = report_path(tool, name, output).parent
        result["artifacts"] = [path.relative_to(config.root).as_posix()
                               for path in [output, *sorted(reports.rglob("*"))] if path.is_file()]
    elif name == "gaw_strand_paint":
        path = report_path(tool, name, output)
        result["artifacts"] = [output.relative_to(config.root).as_posix(), path.relative_to(config.root).as_posix()]
    elif name == "gaw_terrain_convert" and output.suffix.lower() != ".png":
        result["outputs"]["samples"] = str(height_paths(output)[1])
    return {"content": [{"type": "text", "text": json.dumps(result, allow_nan=False)}],
            "structuredContent": result}


def reply(method, params, config):
    if method == "initialize":
        version = params.get("protocolVersion")
        return {"protocolVersion": version if version in VERSIONS else "2025-11-25",
                "capabilities": {"tools": {}}, "serverInfo": {"name": "gaw", "version": "0.1.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": [tool.describe(name) for name, tool in TOOLS.items()]}
    if method == "tools/call":
        try:
            return call(params.get("name"), params.get("arguments", {}), config)
        except (ValueError, OSError, RuntimeError) as exc:
            return {"isError": True, "content": [{"type": "text", "text": str(exc)}]}
    raise LookupError("Method not found")


def parse_number(token):
    number = float(token)
    if not math.isfinite(number):
        raise ValueError("Non-finite JSON number")
    return number


def rpc_error(code, message, ident=None):
    return {"jsonrpc": "2.0", "id": ident, "error": {"code": code, "message": message}}


def handle_line(line, config):
    try:
        request = json.loads(line.decode("utf-8"), parse_float=parse_number, parse_constant=parse_number)
    except (ValueError, RecursionError):
        return rpc_error(-32700, "Parse error")
    if (not isinstance(request, dict) or request.get("jsonrpc") != "2.0"
            or not isinstance(request.get("method"), str)):
        return rpc_error(-32600, "Invalid request")
    if "id" not in request:
        return None
    ident = request["id"]
    if type(ident) not in (str, int):
        return rpc_error(-32600, "Invalid request")
    method, params = request["method"], request.get("params", {})
    if not isinstance(params, dict):
        return rpc_error(-32602, "Params must be an object", ident)
    if method == "initialize" and "protocolVersion" in params and not isinstance(params["protocolVersion"], str):
        return rpc_error(-32602, "protocolVersion must be a string", ident)
    try:
        result = reply(method, params, config)
    except LookupError:
        return rpc_error(-32601, "Method not found", ident)
    return {"jsonrpc": "2.0", "id": ident, "result": result}


def serve(config):
    for line in sys.stdin.buffer:
        if line.strip():
            response = handle_line(line, config)
            if response is not None:
                print(json.dumps(response, allow_nan=False), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    packaged = SCRIPTS.parent / ("gaw.exe" if os.name == "nt" else "gaw")
    parser.add_argument("--gaw", default=str(packaged) if packaged.is_file() else "gaw")
    parser.add_argument("--ffix-library", type=Path, help="Trusted FFIX reference library with its query helper")
    parser.add_argument("--audio-library-config", type=Path, help="Trusted local audio library registry")
    parser.add_argument("--jsfx-host", type=Path, help="Path to the GAW JSFX host")
    parser.add_argument("--jsfx-effects", type=Path, help="Local JSFX effects folder")
    parser.add_argument("--projectconverter-lib", type=Path, help="Trusted local ProjectConverter runtime")
    parser.add_argument("--projectconverter-java", help="Trusted Java 25 executable")
    parser.add_argument("--blender", default="blender")
    parser.add_argument("--pymusiclooper", default="pymusiclooper")
    parser.add_argument("--fadtk", default="fadtk")
    args = parser.parse_args()
    args.root = args.root.resolve()
    if args.audio_library_config is not None:
        args.audio_library_config = args.audio_library_config.resolve()
    for key in ("jsfx_host", "jsfx_effects", "projectconverter_lib"):
        if value := getattr(args, key):
            setattr(args, key, value.resolve())
    if not args.root.is_dir():
        parser.error("--root needs an existing project directory")
    if args.ffix_library is not None:
        args.ffix_library = args.ffix_library.resolve()
        if not (args.ffix_library / "index/query.py").is_file():
            parser.error("--ffix-library must contain index/query.py")
    for parent in (args.root, *args.root.parents):
        if ((parent / "FF9.exe").is_file() or (parent / "x64/FF9.exe").is_file()) and not args.root.is_relative_to(parent / "Modding"):
            parser.error("Choose a project under Modding or outside the installed game")
    serve(args)


if __name__ == "__main__":
    main()
