# Use GAW from an MCP client

Choose an existing project folder. Use Python 3.12 or later. The Windows download includes the server, GAW, and the helper scripts, so you only need to pass `--gaw` when the executable is elsewhere, as it is when you build from a source checkout.

```sh
python tools/gaw_mcp.py --root path/to/project --gaw path/to/gaw.exe
```

Use absolute launch paths in an MCP client. For example, Codex can register the server with `codex mcp add gaw -- python /path/to/GAW/tools/gaw_mcp.py --root /path/to/project --gaw /path/to/GAW/gaw.exe`.

Use project-relative paths. Sprite sheet PNGs referenced by a SpriteFrames manifest must also be within the project. After painting a copy of a Mark & Fix sheet, call `gaw_texture_mask_check` with the before and after PNGs and the exported mask.

```json
{
  "before": "paint/original.png",
  "after": "paint/painted.png",
  "mask": "requests/my-edit/mask-body.png",
  "require_change": true
}
```

`tools/list` reports the available tools. It includes texture usage, extraction, masked paint review, swapping, GLB comparison, model reports, UVs, sprites, deformation, FFIX reference lookup, audio review, and Blender facial fitting. The SMRPG catalog has its own MCP server. [SMRPG catalog setup](../skills/gaw/references/smrpg.md)

Use `gaw_audio_mix` to build a stereo mix and master from `stems` or a project-relative `session`, with a new `output` folder. The studio page compares the last bounces and saves edits back to a session. `gaw_audio_meter` reports LUFS, loudness range, and true peak for an audio file. [Music Workshop guide](audio-mix.md)

Call `gaw_texture_paint` with project-relative `source`, `mask`, and `recipe` files and a new `output` folder. The report confirms alpha and mask preservation. Use the returned `painted.png` with `gaw_swap_texture` to place it into a copy of a model. [Stroke schema and desktop workflow](../skills/gaw/references/texture-paint.md)

Call `gaw_texture_uv_mask` with a `model`, `image_index`, raw glTF `mesh_index`, and new `output` folder. Add `primitive_index` to narrow the selection. Pass the exported `atlas.png` and `mask.png` to `gaw_texture_paint`. The report lists the material uses that blocked paint. [UV mask coverage](../skills/gaw/references/texture-paint.md#make-a-mask-from-a-glb)

Set `--blender`, `--pymusiclooper`, or `--fadtk` at launch to use a separate installation. Audio helpers use FFmpeg from PATH. Bandwidth profiling and restoration comparison need NumPy in the server's Python environment. The server returns JSON reports and paths for new outputs, including exit code 2 and the measured finding when a valid check detects a violation. Missing files return a tool error.

To use FFIX lookup, set `--ffix-library` when you start the server. Choose a trusted reference library because GAW runs its Python query helper.

## Character references

Use `gaw_character_references` with front and side PNGs and a landmark file saved from **References**. It returns width and depth by section, view offsets, and aligned PNGs that share one scale and origin. [Landmark format and Blender coordinates](../skills/gaw/references/character-references.md)

Use `gaw_character_scene` with the exported `references` folder and a rigged `body` GLB. It reopens the saved Blender scene and returns the shared rig, editable collections, and width and depth differences. [Layer and binding options](../skills/gaw/references/character-references.md#assemble-a-blender-scene)

Use `gaw_character_layer_check` with a saved Blender `scene` and a new `output` folder. Start without a clip to inspect the rest pose and list action names. Repeat with an exact `clip` and optional `samples` from 2 to 24. The report includes per-layer counts and world coordinates for sampled crossings. [Layer review workflow](../skills/gaw/references/character-references.md#review-character-layers)

## Hair

Run `gaw_locks` on the stock model, then pass its `locks.json` to `gaw_lockkit_cards`. Supply a 4096 × 4096 RGBA PNG as `atlas` to reuse painted strands. With `gaw_hair_fit`, compare the cards against the measured `visible.bin` before you graft them. Set `min_cover` to require a coverage percentage. A failed threshold returns the report, map and exit code 1.

For stock cards, run `gaw_cut_cards` with the measurement folder. Use `gaw_grade_cap` with the cut report, stock color sheet, and HD color sheet to grade the scalp and produce `scalp-mask.png`. Turn on `strand_mask` to include smaller hair islands. Pass this mask, the model, and the original `locks.json` to `gaw_strand_paint`. Set `seal_hairline` to close small forehead gaps.

Use `gaw_graft` to replace a part and run compare and deform-check against the base. Use `gaw_defects` or `gaw_closelook` with `oblique_macros` for views beneath the chin, behind both ears, inside the bangs, and above the part. `gaw_gate` applies rules from a project-local gate spec.

The Python hair helpers use NumPy, Pillow, and SciPy. Install them in the Python environment that starts the server with `python -m pip install numpy pillow scipy`. [Hair workflow](../skills/gaw/references/hair-strap.md#canonical-card-strips)

## Scene Patch

Use `gaw_scene_patch` to review a generated replacement against the original scene. Supply project-relative PNG paths. `at` gives the top-left position, and optional `fit` gives the placed width and height. The grayscale mask can match the source canvas or the placed patch.

```json
{
  "source": "scene.png",
  "patch": "replacement.png",
  "mask": "selection.png",
  "at": "160,84",
  "fit": "240,128",
  "defringe": 3,
  "strength": 0.8,
  "output": "review-01"
}
```

Optional `source_sample` and `patch_sample` are `X,Y,width,height` rectangles in the input images, before fitting. `defringe` cleans nearby partial-alpha RGB within 0 to 64 input pixels. `purple_strength` reduces local purple drift from 0 to 1 and defaults to 0. The export includes a drift map, counts before and after correction, and checks for preserved source alpha and unmasked pixels. The report fields `before_feathered_pixels` and `after_feathered_pixels` count drift at partial mask weight or replacement alpha. [Desktop controls and CLI](../skills/gaw/references/scene-patch.md)

Pass an optional `strokes` path to a Paint and Clone recipe at the full scene size. The tool applies the strokes after the fit and color match, clips them to visible patch coverage, and exports `strokes.json` alongside the final drift map and touchup counts. Load the same recipe on the desktop with **Paint or clone touchups → Open stroke recipe**.

## Particle Workshop

Call `gaw_vfx_particles` with `preset` (`sparks`, `aura`, `burst`, `cast`, or `vortex`) or a project-relative `recipe`, plus a new `output` directory. Optional `time` reports position, size, and opacity for up to 32 active particles at that time in seconds. Set `emitter` to sample a named layer. The bundle contains the editable recipe, baked particle births, a browser editor, a C# sampler, and a report with total and peak active particles. [Authoring workflow and recipe fields](../skills/gaw-vfx/SKILL.md)

The browser timeline saves layer additions, timing edits, and custom size and opacity keys in **Download recipe**. Pass that file as `recipe` to rebuild the edited effect and its C# sampler through MCP. [Timeline and lifetime keys](../skills/gaw-vfx/SKILL.md#edit-layers-and-lifetime-keys)

Set `unity_mesh` to true to export the legacy Unity mesh adapter and four shape textures. Use a distinct `csharp_id` for each effect compiled into the same assembly. The report gives the source filename, texture filenames, namespace, and vertex limit. [Unity mesh export](../skills/gaw-vfx/SKILL.md#export-meshes-for-legacy-unity)

The `vortex` preset layers tapered ribbons, glows, embers, and shockwave rings. Recipes can use `ribbon` and `ring` styles, `vortex` for signed spin around a world-space center, and `envelope` for size and opacity over normalized particle age. [Recipe fields](../skills/gaw-vfx/SKILL.md#recipe)

Optional `preview_renderer` opens the HTML editor in `canvas` (default) or `webgpu`. Set `preview_bloom` from 0 to 2 to choose the initial WebGPU bloom strength. These settings apply to the live preview. [WebGPU preview](../skills/gaw-vfx/SKILL.md#inspect-bloom-in-the-live-preview)

Pass a project-relative `preview_stage` JSON file to reopen the battle stage and its camera. Supplying a stage defaults the editor to WebGPU. Stage depth clips particles behind the stand-in target and fades them into the floor. [Stage fields](../skills/gaw-vfx/SKILL.md#check-particles-against-battle-stage-depth)

An emitter can opt into floor impacts with height, restitution, and friction. The particle data includes the timed flight segments, and the report counts impacts. [Floor controls](../skills/gaw-vfx/SKILL.md#add-floor-contacts)

Call `gaw_vfx_flipbook` with a `preset` or a project-relative `recipe` and a new `output` directory. Optional `fps`, `size`, `columns`, and `view` control the bake. The `view` is `xy`, `zy`, `xz`, or `3q` for three-quarter. Each ordered blend pass exports a transparent PNG and a manifest with a shared pivot and exact frame timing. Pass a manifest to `gaw_sprite_frames` to use it in Godot.

### Orchestral Audio Studio

Set `--audio-library-config` when launching the server. Sync with `gaw_audio_library_sync`, search the resulting catalog with `gaw_audio_library_search`, and prepare a session with `gaw_audio_library_arrange`. Pass the resulting session path to `gaw_audio_mix`. The `gaw_audio_library_add` tool registers project-relative directories. [Audio library setup](audio-library.md)

Filter assets by `category` with `gaw_audio_library_search` or pass a CatID or synonym in `query`. Use `gaw_audio_library_ucs_lookup` to find a code before assigning it with `gaw_audio_library_tag_ucs`. Pass the catalog path, the `asset` ID, and `cat_id` or `clear: true`. Studio and MCP read corrections from the same registry. [UCS tagging](audio-library.md#find-and-tag-sound-effects)

Call `gaw_audio_library_review_stems` to see which clips a new export affects, how long it is, and whether it fits the saved edits. Pass the chosen IDs to `gaw_audio_library_revise_stems` to save a new session. Its import report links to the approved source. [Review revised stems](audio-library.md#review-revised-stems)

Use `gaw_audio_library_compare_stems` to render the selected revisions for a blind listening review before saving a take. Use `gaw_audio_mix_compare` for two saved sessions. Both produce comparison WAVs, a listening page, and a measurement report. Export the cue's audible stems with `export_stems` on `gaw_audio_mix`, or check existing deliveries with `gaw_audio_mix_verify_stems`. [Comparison and delivery workflow](audio-mix.md#compare-and-verify-deliveries)

Use `gaw_audio_cue_import_ffix` for recorded battle timing or supply a sample-indexed timing file. Inspect layer placements and selected variants with `gaw_audio_cue_plan`. Render cue audio and optional recorded picture with `gaw_audio_cue_render`, or compare two recipes against the same timing with `gaw_audio_cue_compare`. The `cache` argument identifies an existing project folder for verified renders. [Cue recipes and timing](audio-mix.md#author-a-game-sound-cue)

Use `gaw_audio_cue_export_events` with a recipe, timing, optional seed, and new output folder to print the selected WAV layers and write their event offsets to `event-cue.json`. [Event export](audio-mix.md#export-event-layers)

Use `gaw_audio_attack_review` with a session and a file of intended attack positions. Set `output` to save the proposed edit recipe when a consistent correction fits the linked mics. Apply it to a new session with `gaw_audio_session_edit`. [Attack review](audio-library.md#review-attack-timing)

`gaw_audio_mix_review` finds low-mid hotspots, the clips that contribute to them, and audible tails across a saved session's loop end. Optional `start` and `end` restrict the spectral scan to that sample range. [Mix review](audio-library.md#review-mix-balance-and-loop-tails)

`gaw_audio_dawproject_export` packages a saved session with its WAVs. For a returned archive, `gaw_audio_dawproject_import` opens the arrangement in a new output folder. An unchanged archive also restores the GAW edits and mastering. [DAWproject exchange](audio-library.md#exchange-an-audio-session-with-another-daw)

`gaw_audio_library_place_stems` converts manifest origins to the session rate. Use the returned `layout` with `gaw_audio_library_arrange`. Check `preroll_samples` and `missing_origin` before applying it to an existing arrangement. [Arrange and bounce](audio-library.md#arrange-and-bounce)

`gaw_audio_reaper_export` creates a new folder with an editable RPP, its WAVs, a ZIP, and a library reference. `gaw_audio_reaper_import` accepts a project-relative RPP and an optional original reference. It writes a new session and reports the source project hash. Configure ProjectConverter when starting MCP. [REAPER setup](audio-library.md#reaper-projects)

Use `gaw_audio_plugin_list` to find installed VST3 and CLAP bundles. Call `gaw_audio_plugin_inspect` with a bundle and an optional effect ID to get the controls and plug-in hash. Pass a Studio effect recipe, saved session, zero-based track index, and new folder to `gaw_audio_plugin_apply`. The output contains a new session and the processed WAV. [Effect settings](audio-library.md#print-a-stem-through-vst3-or-clap)

`gaw_audio_aaf_export` creates an AAF from a saved session. It returns clip positions, omitted muted tracks, and any common gain adjustment. Install pyaaf2 in the Python environment running MCP. [AAF setup](audio-library.md#export-aaf-for-ardour-or-logic-pro)

Pass the original GAW archive as `reference` if another DAW drops the source records. The tool reports the number of restored links. Look in `import-report.json` for each matched source and its transform, including printed processing or stretching. [DAWproject exchange](audio-library.md#exchange-an-audio-session-with-another-daw)

Use `gaw_audio_session_inspect` and `gaw_audio_session_edit` on saved mix files. The edit tool accepts an ordered recipe of splits, trims, moves, removals, and clip settings and writes a new session. It uses the project root without requiring a library registry. [Timeline edit recipe](audio-library.md#cli-and-mcp)

### FFIX Capture Review

Call `gaw_vfx_capture_review` with a project-relative `stock` capture directory, an optional `candidate`, and a new `output` directory. The report includes recorded cues, HP or status transitions, and a local `review.html`. Set `cue` to choose the opening alignment or use the default shared outcome cue. `encode_video` uses FFmpeg to export full videos from the local raw frames. [Native capture workflow](../skills/gaw-vfx/SKILL.md#review-native-ffix-captures)

Pass a project-relative particle `recipe` to fit its playback to the stock cast. Use `fit_start` and `fit_end` to pick the native tick window. They default to `effect_start` and `last_active_frame`. The report gives the playback multiplier and a count for each tick. If the Unity export used `csharp_id`, pass that same value to generate matching C# timing code. [Fit particle timing](../skills/gaw-vfx/SKILL.md#fit-a-particle-recipe-to-stock-timing)

## Rigging and character export

Call `gaw_sculpt` with a project-relative `model`, `recipe`, and new `output` folder. It returns the edited GLB, a replay recipe, and a report covering changed vertices, triangle facing, and preserved asset data. Add `review_clip` and optional `review_samples` to compare before and after edge strain across that animation. The same recipe opens in Mark & Fix. [Brush schema and desktop controls](../skills/gaw/references/mark-and-fix.md#shape-recipes)

1. Run `gaw_weights` with a candidate `model`, a skinned `reference`, and a new `output` folder. Set `adopt_skeleton` for a bare mesh and look for `weighted.glb` and `weights.json` in the output.
2. Use `gaw_deform_check` on the weighted GLB and its reference. A check that finds a problem returns exit code 1, `report.pass` set to false, and the review sheets. In the desktop app, use **Compare → Review candidate → Check deformation**.
3. Export with `gaw_fbx` and look for `report.passed` in the readback. The output includes the FBX, textures, and images comparing the export and source from matched views.

## Terrain

In the desktop window, open **Terrain** to view the hillshade, check results, and artifact overlay for a heightfield. MCP clients can run those operations with the tools below.

Start with `gaw_terrain_shade`. The terrain audit, `gaw_terrain_artifacts`, checks periodic patterns, straight runs, and overly even coastlines, then draws an overlay to show where it found them. A completed audit can return exit code 1 with `report.pass: false`. Invalid inputs return a tool error.

Erosion returns new height and drainage fields. Pass a mask to `gaw_terrain_erode` to hold selected cells in place, then measure slope along the features that matter with `gaw_terrain_section`. For format conversion, `gaw_terrain_convert` reads and writes 16-bit height PNGs and heightfield pairs. Keep each `.hf.json` next to its `.f32` file. Synthetic fields come from `gaw_terrain_synth`.

## Texture baking

Start with `gaw_bake_guide` and choose the views you plan to paint. When a brush export shifts the image, call `gaw_bake_register` to check the alignment. Supply the saved guide directory and a `paints` object that maps view names to painted PNG paths, such as `{"front": "paint/front.png"}`. Use the same view mapping in `gaw_bake_paint` when you project the paint back onto a GLB. An optional `masks` object maps atlas names to mask PNGs.

Read `verification.passed` before promoting a baked model, since GAW can finish writing a GLB even when its final check finds a texture or seam problem. Folder-based tools list generated files as project-relative paths in `artifacts`. Use `gaw_bake_demo` to test paint projection and `gaw_bake_roundtrip` to measure reconstruction on a pattern layout.

Turn on `local_warp` in register or paint to align a shifted silhouette. For a painted view with a busy background or a single painted part, supply `paint_masks` as a mapping from view name to mask PNG. Turn on `palette_guard` in paint to reject colors outside the target's palette during projection. [Paint projection](../skills/gaw/references/layout.md)
