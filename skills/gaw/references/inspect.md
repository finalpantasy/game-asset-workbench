# Inspect, compare, swap

Commands: `compare`, `report`, `uv`, `swap`, `roundtrip`, `render`, and the window (`gaw view`). Flags: `gaw help`.

A scripted `gaw view --screenshot` exits with an error if the model fails to load, capture times out, the window closes early, or the image cannot be saved. Check the exit code before using the capture.

## Fit head landmarks in Blender

`tools/face_fit.py` adds named Empty controls to a head mesh. It fits the existing surface around those controls and stores the displacement in the relative shape key **GAW Face Fit**. Set the key to zero to see the starting shape, or use its slider to compare intermediate fits. Fit in the rest pose with other shape keys set to zero so the visible face matches the reported coordinates.

Paint a vertex group on the head mesh. Give every movable landmark full weight, taper the mask at its edge, and leave separate surfaces such as teeth and hair outside the mask so they remain fixed when the face moves. Use vertex indices before modifiers. If the basis mesh changes, set up the controls again. An example `face.json` for nose and lip vertices at 122 and 455 follows.

```json
{
  "vertex_group": "Face",
  "radius": 0.12,
  "landmarks": {"nose": 122, "lip_corner": 455},
  "pins": {"neck": 889}
}
```

Run these commands from the repository root with Blender on PATH. Change `Head` to the object name and choose new output filenames.

```sh
blender -b --disable-autoexec --python-exit-code 1 --python tools/face_fit.py -- setup Source.blend Controls.blend --object Head --config face.json
blender -b --disable-autoexec --python-exit-code 1 --python tools/face_fit.py -- fit Edited.blend Fitted.blend --object Head
```

Move the Empty objects in `Controls.blend`. Save as `Edited.blend`. For a preview in Blender, open `tools/face_fit.py` in the Text Editor and choose **Run Script**, then select the mesh or one of its controls and run **Update Face Fit** from the Object menu or F3 search. Rerun it after a move. For a scripted edit, add `--targets positions.json` to set mesh-local coordinates such as `{"nose":[0,0.043,0.21]}`.

A larger support radius blends a move across more of the editable region. Named pins stay fixed, as do vertices outside the mask. The command gives the requested and measured positions in the shape key. Capture front, profile, and three-quarter clay views to catch changes between landmarks, especially around the eyelids and mouth. Check deformation and game export separately.

## compare: what did the candidate change?

`gaw compare stock.glb cand.glb` prints per texture (changed pixels, bounding box, top parts, untouched parts), per mesh, skeleton and clips. Add `--json` to parse it.

- GAW pairs named meshes by exact name and occurrence order, unnamed meshes by file index, and primitives by their index within each paired mesh. The JSON fields `a_source` and `b_source` give the original mesh and primitive indices on each side.
- `geometry_triangles_a` and `geometry_triangles_b` count faces affected by position, UV or connectivity edits. If the vertex count changes or a primitive exists in only one file, the count covers that whole primitive on each available side. The Compare window also highlights triangles that sample changed paint.
- If the two textures have different sizes, the smaller is scaled up and almost every pixel shows as changed. Read that as "different sizes", not "everything repainted". Compare same-size files, or use `judge`.
- "different shape" on a mesh means the vertex count differs (a new layout splits vertices at new seams). Moved and new-UV counts are only computed when counts match, so "moved 0 uv 0" next to "different shape" is not proof nothing moved. Triangle counts and the skeleton are the comparable numbers.
- "unassigned" in the part list means texels outside any kit part, including unused sheet area.
- `--tol N` ignores per-channel changes up to N (use for lossy re-encodes).
- Compare against the stock that matches the candidate's mesh set. A candidate built from a file with extra overlay meshes (FF9 daggers) reads "only in B" against plain stock. Use the overlay stock as A.

GAW matches clips and nodes by name, pairs duplicate names in file order and uses the file index for unnamed entries. Channels match by node and property or by animation pointer, so reordering channels or moving their accessors preserves the match.

Use `clip_diffs` to find the clip and channel indices on each side, then run `gaw clips MODEL.glb --clip-index N --json` to inspect that clip. The `changes` field lists edits to timing, interpolation and decoded values, including morph weights and cubic tangents. For matching key layouts, `first_value_change` gives the zero-based key and component, the old and new values, and the part of the key that changed. Changing a target removes one channel and adds another. Check `issues` for unreadable keys.

### Compare material assignments

Read `material` on each mesh row for the source material indices and changed settings or texture slots. GAW follows references through the material, texture and sampler tables. It matches variant assignments by name and named images by name and occurrence. Unnamed images use their file index.

Use `--fail-on materials` to check assigned materials, including texture sources, UV sets, transforms and sampler settings. Use `textures` to check the image pixels and dimensions. A dangling reference or ambiguous variant assignment makes the material row unverified.

### Compare skin weights

The `weights` field on each mesh row gives the first changed vertex, the number of changed vertices and the largest weight difference when vertex counts match. GAW compares by vertex index, sums repeated influences and applies a tolerance of 0.000001 to the normalized weight for each joint.

A joint is matched by name, with duplicate names paired in file order and unnamed joints matched by node index. If the mesh has no assigned skin, GAW compares slot numbers. Unreadable weights or conflicting joint palettes produce an unverified result.

### Compare rigs

Use `--fail-on rig` to check skin assignments, skeleton roots, nearest parent joints, world rest transforms and inverse bind matrices. The `rig` report shows changes by skin, joint and bound node. Matrix comparisons use a tolerance of 0.00001 for translation distance and rotation or scale entries.

GAW pairs named skins and nodes by name and occurrence. Unnamed entries use their file index. The separate `joints` check compares the ordered joint list of the first skin.

### Compare scene placement

Use `--fail-on scene` to detect added or removed mesh nodes, changed mesh bindings, and world transforms in the default scene. GAW uses the first scene if no default is set and all nodes if the file has no scene table. Named nodes and meshes pair by name and occurrence. Unnamed entries pair by index.

The `scene` report gives source node and mesh indices and both world translations. Translation distance and linear matrix entries use a tolerance of 0.00001. For `EXT_mesh_gpu_instancing`, the report uses `instance` for the zero-based row in the instance accessors. Reordering the rows can appear as a placement edit.

### Check asset changes in a build

Run `gaw compare stock.glb candidate.glb --fail-on materials,meshes,scene,weights,joints,rig,clips --json` to check the model and animation after a texture edit. Choose comma-separated sections from the table, or use `all`.

| Section | Comparison |
|---|---|
| `textures` | Decoded pixels and image sizes. `--tol` still applies to pixel values. |
| `materials` | Assigned glTF material settings and variant bindings on each primitive. |
| `meshes` | Vertex positions, primary UVs and indexed triangles. |
| `scene` | Mesh instances, bindings and world transforms in the active scene. |
| `weights` | Per-vertex joint influences, normalized across all authored weight sets. |
| `joints` | Joint names in the first skin, in order. |
| `rig` | Skin definitions, joint parentage, rest and inverse bind matrices, and bindings. |
| `clips` | Clip presence, targets, interpolation, key times and key values. |

| Exit code | Result |
|---|---|
| 0 | Selected checks passed. |
| 1 | Input error or incomplete check, such as an unreadable texture or clip. |
| 2 | Detected a change in a selected section. |

An incomplete check takes precedence over a detected change. Completed JSON reports include `check` with the status, exit code and per-section details.

## Compare two export folders

Run `gaw compare-tree stock-exports candidate-exports --json` to pair GLBs by exact relative path. The report lists one-sided files, scan errors and per-file checks. The scan skips links below each root, and `--flat` limits it to the top folder.

Use `--fail-on all` to exit 2 on any reported change or one-sided file. A comma-separated section list filters which changes affect the exit code, while every matched pair still reports all sections. Exit 1 takes precedence when any scan or file check is incomplete.

## Make a contact sheet

Run `gaw contact-sheet exports --out-dir review` with a new output folder. A page holds up to 16 numbered models. To locate a GLB, match the thumbnail number to `models[].id` in `manifest.json` and join its `path` to the manifest's `root`. Each entry gives a page filename and two pixel rectangles (x, y, width, height from the top left).

Use `--yaw 90` for a side view, `--flat` for one folder or `--json` for machine-readable output. Failed previews keep their slots and error messages, and a preview or scan failure gives exit code 1. The command uses Python 3 with Pillow 10.1 or newer.

## Inventory a folder

Run `gaw inventory exports` to scan a folder tree, or add `--flat` for the top folder. The scan skips links below its root. Triangle counts include lists, strips and fans before scene instancing.

Use `--json` for relative paths, mesh and resource counts, and clip names. If a file or directory fails, the command exits 1 and includes both the readable models and the errors in its JSON. Inventory reads the GLB container and glTF metadata. For decoded geometry and texture measurements, run `gaw report` on a selected file.

## Inspect an animation

Run `gaw clips Zidane-idle.glb` for clip names, indices and playback durations. Add `--clip walk` to inspect the target node, property, interpolation and key count of each channel, or select by index if two clips share a name.

The JSON report gives the first and last key times in seconds, with playback duration measured from zero to the last key. Variation counts include changes in local key values and nonzero cubic tangents between keys. A child with constant keys can still follow a moving parent.

Use `gaw render prop.glb --clip-index 0 --time 0.25 --out pose.png` to preview node transforms and morph target positions. GAW uses mesh default weights, node overrides, and animated weights. For a skinned mesh, it applies morph positions before skinning. Dense and sparse position deltas work in `render`, `sprite-sheet`, Inspect, and Compare.

GAW fills a sparse accessor from its base buffer view or from zeros, then applies the replacement rows. `compare` checks the decoded values, so equivalent dense and sparse files match. A zero-based accessor can expand to at most 256 MiB of decoded values.

For a rigid GLB, `render` and `sprite-sheet` draw the default scene, or the first scene if the file leaves the default unspecified. Mesh instances keep their node transforms and inherit animation from parent nodes.

Rigid previews in `render`, `sprite-sheet`, Inspect and Compare draw `EXT_mesh_gpu_instancing` translation, rotation and scale. Custom instance attributes are outside the placement check and preview.

## Export one animation as a GLB

Run `gaw clips hero.glb --clip walk --out hero-walk.glb` to save a copy with a single animation and the source model. The export keeps the binary buffer intact, including data that only the removed clips used. If the GLB references external buffers or images, save the copy beside the source so those paths still resolve.

Use a new output path and select one clip by name or index. The selected animation becomes clip 0 in the copy. Add `--json` to get the path and both clip indices in `output`.

## Export a sprite sheet

Run `gaw sprite-sheet Zidane-idle.glb --clip walk --frames 8 --columns 4 --size 128 --out walk.png --json` for a transparent, two-row walk cycle. GAW holds one camera across the sampled poses and widens the view if the motion would leave the frame. For one transparent pose, add `--model-only --transparent` to `gaw render`.

Play the tiles from left to right, top to bottom, holding each for `frame_duration_seconds` before looping back to frame zero. Both rectangles use x, y, width and height in pixels from the top left. Measure `rect` from the sheet and `visible_bounds` from the tile. An empty frame has null visible bounds.

### Use the sheet in Godot 4

From your project's art folder, save the sheet and its frame data with `gaw sprite-sheet hero.glb --clip walk --out walk.png --json > walk.json`. Run `gaw sprite-frames walk.json --out hero.tres`, then assign `hero.tres` to the **Sprite Frames** property of an **AnimatedSprite2D** and select **walk**.

For MCP calls, keep the manifest and its referenced PNG inside the selected project folder.

Pass several manifests to include several named animations in the same resource. Each name must be unique. GAW resolves each recorded PNG path relative to its manifest and tries the filename beside the manifest if the recorded path is missing. Keep the PNGs and the resource together in the Godot project when moving or sharing it.

## report, uv

- `report --coverage 4096` lists dead triangles by body region (texture area under 0.01 texel²) and unused texels. Dead triangles are normal in stock; compare counts, do not chase zero.
- `uv file.glb --part NAME` lists UV islands, texels shared by two surfaces, and what painting that part touches. Run it before painting: a part that shares texels with another part changes that other part too. Stock layouts fold limbs and the waist onto themselves, so paint there appears twice.

## Extract a texture

Before painting, run `gaw textures Zidane-idle.glb --usage` to see which mesh primitives use each image, which UV set the material slot reads and whether a named variant selects that material.

For scripts, add `--json`. Follow `images[].texture_sources[].texture_index` into `textures[]`, then follow each slot's `material_index` into `materials[]` for the primitives. An empty `variants` list marks a default assignment. GAW checks every mesh in the file, core glTF material slots and direct texture slots in Khronos material extensions. Supported image sources include core glTF, Basis Universal, WebP, AVIF and DDS.

Run `gaw textures Zidane-idle.glb --json` to find the image index, name, MIME type, storage and byte length. Use `gaw textures Zidane-idle.glb --extract 0 --out original.png` to copy the original encoded bytes to a new file. Choose the file extension from the MIME type. GAW lists URI-backed images and extracts images stored in the GLB's BIN chunk.

Paint a copy of the PNG and use its index to put it back. Run `gaw swap Zidane-idle.glb --image-index 0 --png painted.png --out edited.glb` to replace image 0. To preview the edit in the Safe swap window, open `gaw view Zidane-idle.glb --page swap --image-index 0 --png painted.png`.

Each texture row in `gaw compare Zidane-idle.glb edited.glb --json` gives the image index in each file and the changed-pixel count. Compare pairs exact names. If several images share a name, it pairs them in the order they appear in each file.

## Check paint against a Mark & Fix mask

Extract the original sheet, paint a full-size copy, and use the exported `mask-SHEET.png` before calling `gaw swap`.

```sh
gaw textures check original.png painted.png --mask mask-SHEET.png --require-change --json
```

Use three static PNGs with matching dimensions. Every nonzero pixel in the decoded 8-bit grayscale mask permits a change there, so even partial brush coverage counts as permission to edit that pixel. GAW compares decoded RGBA samples and retains 16-bit precision when needed. Alpha is protected unless you pass `--allow-alpha`. Use `--require-change` to catch a missing edit.

Exit code 0 passes. Code 2 reports a mask, alpha, or change violation with the measured counts. Invalid inputs return 1. JSON bounds use `[left, top, right_exclusive, bottom_exclusive]` in image coordinates. An empty region has a null box.

Open **Safe swap**. Choose the original GLB, the texture, and the painted PNG, then use **Choose mask**. The result shows pixel counts and coordinates, and the texture view outlines the affected area when the mask or alpha check fails, so you can return to the paint editor before saving. Use **Recheck** after repainting the same PNG on disk. An MCP client can call `gaw_texture_mask_check` for the same report. [GAW MCP setup](../../../docs/mcp.md)

![Safe swap shows 32 pixels outside the mask and outlines them on the crate texture](../../../docs/screenshots/safe-swap-mask.png)

## swap: new paint, nothing else

`gaw swap in.glb --image NAME --png painted.png --out new.glb` replaces one texture and verifies every other byte block, the JSON and every mesh are identical. The PNG must have the same shape as the texture it replaces; any size works. It never overwrites and refuses an output outside the workspace folder. Read the "changed pixels by part" list: paint landing on parts you did not mean to touch is the usual failure, and it comes from shared texels (see `uv`).

## roundtrip, render

- `roundtrip --out copy.glb` checks byte equality on a temporary copy and saves it under a new name. An existing output path gives exit code 1. Use it to prove the tool reads a new kind of file safely.
- `render --out view.png --part NAME --clip walk --time 0.5` saves a model-plus-texture picture without a window. Add `--model-only` for the square model view.

## The window

`gaw` (no arguments) opens Compare. `gaw view --page compare|inspect|swap|mark ...` opens a page with files and part preselected. `--screenshot out.png` saves the window and exits. Windows are for people and for screenshots on a hidden desktop. When a command can answer, use the command.

`roundtrip --out NEW.glb` now refuses existing outputs, including names created between validation and the write. It also applies installed-game destination protection. Use a new file name.

### Compare layouts

Open a GLB in each source you want to view. **Side by side** shows A and B. **Three-way** shows A, B, and C. **Swipe** uses one viewport for A and B. Drag the center divider to compare both models at the same angle.

Use the A or B file menu to swap in an open source. Close-up mode lets you scroll to zoom. The **A/B details** panel and the **Changes** overlay use the current A/B pair.

```sh
gaw view --page compare --a stock.glb --b alternate.glb --c remodel.glb --compare-layout three-way
```

Set `--compare-layout swipe` to open the divider. A third GLB opens Three-way by default.
undefined
