---
name: gaw
description: Use when working on a 3D game asset (character GLB, UVs, textures, hair, straps) with the Game Asset Workbench program `gaw`, or when the user says "Mark & fix request", "Look at workbench request", "compare against stock", "judge", "sewing pattern UVs", "ship textures", "blink boxes", or names any gaw command. Also for heightfield terrain (erosion, procedural-tell checks, sections, hillshade plans) and for measuring haze and light in landscape captures.
---

# gaw: Game Asset Workbench

`gaw` is a Rust command-line tool and window for remastering game models and textures. It reads GLBs, never overwrites an input, and checks every output. Final Fantasy IX (Memoria) is the first supported game: see `references/ff9.md`.

**`gaw help` is the source of truth for flags.** This skill says which command to use and in what order. It does not list flags. Before running a command, read its block: `gaw help` and find `gaw <command>`. Running a command with no required arguments prints its usage error.

Run it as `gaw` if it is on PATH, otherwise `target/release/gaw.exe` inside the workbench build (`cargo build --release`). If `local/notes.md` exists it names this machine's copy.

## Which command

| You need to | Command | Details |
|---|---|---|
| Make a spell, aura, trail, or impact burst | Particle Workshop and MCP | [VFX authoring](../gaw-vfx/SKILL.md) |
| Align front and side character artwork and measure sections | `character-references` | `references/character-references.md` |
| Color-match and composite a masked repaint into a scene PNG | `scene-patch` | `references/scene-patch.md` |
| Assemble a rig and editable layers around calibrated references | `character-scene` | `references/character-references.md` |
| Replay localized bind-pose brushes or exchange a desktop shape edit | `sculpt` | `references/mark-and-fix.md#shape-recipes` |
| Draw or replay masked paint and clone strokes on a texture atlas | `textures paint` | `references/texture-paint.md` |
| Build a mesh-specific atlas mask and see which material uses block texels | `textures uv-mask` | `references/texture-paint.md#make-a-mask-from-a-glb` |
| Locate collapsed or stretched UVs and trace an atlas pixel to the surface | `gaw lens uv` | `references/texture-review.md#find-bad-uvs` |
| Render registered color, depth, UV, position, and ID passes from a GLB | `gaw shot` | `references/texture-review.md#capture-a-view` |
| Check detail, noise, and shimmer across matched camera distances | `gaw distance review` | `references/texture-review.md#review-the-texture-at-distance` |
| Locate body crossings with face, hair, and armor at rest and during an action | `character-layer-check` | `references/character-references.md` |
| Use a separate character project and inspect its resolved paths | `project --project DIR --json` | `references/project.md` |
| Find a field by actor or backdrop and identify its stock models | `ffix search`, `ffix field` | `references/ff9.md` |
| Find a stock FFIX model, its reference sheet and metadata by game ID or GEO key | `ffix model` | `references/ff9.md` |
| Review a candidate against stock or fail a build on selected changes | `compare A.glb B.glb` | `references/inspect.md` |
| Rotate three models together or swipe between two open sources | `view --page compare` | `references/inspect.md` (Compare layouts) |
| Check two export folders for changed, missing or unreadable GLBs | `compare-tree` | `references/inspect.md` |
| Identify models by sight or find the GLB behind a thumbnail | `contact-sheet` | `references/inspect.md` |
| Inventory a folder of GLBs before choosing which models to inspect | `inventory` | `references/inspect.md` |
| Inspect animation keys or save a model with one selected clip | `clips` | `references/inspect.md` |
| Sample a clip into PNG tiles for a 2D animation | `sprite-sheet` | `references/inspect.md` |
| Load one or more sprite sheets into a Godot AnimatedSprite2D | `sprite-frames` | `references/inspect.md` |
| Count triangles, dead triangles, unused texels | `report` | `references/inspect.md` |
| See UV islands, shared texels, what paint touches | `uv --part NAME` | `references/inspect.md` |
| Find which meshes use a texture or extract the original image for painting | `textures` | `references/inspect.md` |
| Check a painted PNG against the full-sheet Mark & Fix mask before swapping it into a model | `textures check` | `references/inspect.md` |
| Put new paint into a file, nothing else changes | `swap` | `references/inspect.md` |
| Read what the user marked in the window | `requests show latest --json` | `references/mark-and-fix.md` |
| Check an edit left locked places alone | `requests locks latest cand.glb` | `references/mark-and-fix.md` |
| Draw a candidate from saved close-up views | `views render` | `references/mark-and-fix.md` |
| Turn "it looks messy" into places to fix (jagged edges, discoloration, seam stripes, direction breaks, dark gutters, smear, flat plastic, specks, stipple, hard layer cuts, hard flush card edges, fine wood-grain stripes) | `defects cand.glb --part NAME --ref stock.glb` | `references/defects.md` |
| Pass or fail a candidate against stock on the defect numbers and the user's marked places (hair spec in `references/`; `deform-gate.json` is the skinned-model spec, reading `deform-check` with `"check": "deform"`; `new-model-gate-head.json` and `-torso.json` judge a new painted model by its own paint with `"baseline": "self"` and `"cut_regions": "skip"`) | `gate --spec GATE.json cand.glb` | `references/defects.md` (gate section) |
| Look at the same close-up of every marked place for stock and each candidate, side by side (orbit or `gaw hair` turntable cameras, optional defect boxes) | `closelook --marks M.json --reference stock.glb --candidates A.glb B.glb` | `references/defects.md` (close-look section) |
| Check winding, competing strand directions, and hair from under the chin, behind the ears, inside the bangs, or above the part | `defects --oblique-macros`, `closelook --oblique-macros` | `references/defects.md` |
| Lay out UVs so nothing shares a texel | `pattern` (built in), `relayout` (Blender) | `references/layout.md` |
| Paint on rendered pictures, bake to the atlas | `bake` | `references/layout.md` |
| Align a repainted silhouette and reject skin or clothing colors before baking hair | `bake --local-warp --palette-guard` | `references/layout.md` |
| Score a candidate against stock by eye-like difference | `judge` | `references/judge.md` |
| Retexture or rebuild hair cards | `hair`, `judge --strands` | `references/hair-strap.md` |
| Measure stock alpha-cut hair as locks (numbers), then rebuild it as smooth 3D strands in Blender, score it against stock, paint it, and skin it onto the model as a game-ready GLB | `locks MODEL.glb --out-dir D`, then `tools/lockkit` build, score, paint, assemble, review; or cut stock's cards to their alpha outline (`cut_cards.py`, `finish_cards.py`, `grade_cap.py` for the painted crown, current best) | `references/hair-strap.md` (locks section) |
| Fix a belt strap or thin lines in paint | `strap-*`, `line-repaint`, `boundary-check`, `paint-fix`, `shells` | `references/hair-strap.md` |
| Paint fine hair strands (traced along stock's paint flow, color kept) into an upscaled hair sheet, stitched across UV seams | `tools/texkit/strand_paint.py` | `references/hair-strap.md` (cut-u, cut-v) |
| Turn measured locks into pointed hair cards with one reusable 4K strand atlas | `tools/lockkit/build_locks.py --mode cards` | `references/hair-strap.md` |
| Measure how much of the stock hair surface a card build reaches before grafting | `hair-fit` | `references/hair-strap.md` |
| Paint the cards, scalp and tail with one strand field and close a small forehead gap | `tools/texkit/strand_paint.py --cross-mesh` | `references/hair-strap.md` |
| Measure replacement coverage and locate stray geometry against a locks measurement | `hair-fit` | `references/hair-strap.md` |
| Swap hair or a named mesh between GLBs and rebind it to the base rig | `graft` | `references/weights.md` |
| Make 4096 sheets from stock-size paint (local Real-ESRGAN, cutouts padded, alpha kept), then `swap` them in | `tools/texkit/upscale_sheets.py` | `references/ship.md` (texkit section) |
| View a Lightning Returns capture GLB (one node per draw, texture hash per material) in switchable texture sets, or save it offscreen per set | `lrview MODEL.glb --set stock=DIR --set hd=DIR [--screenshot out_{set}.png]` | `references/lr.md` |
| Write textures the game loads fast | `ship` | `references/ship.md` |
| Make an edited mesh load in the game as a custom model (FBX for Memoria) | `fbx cand.glb --out NEW --readback` | `references/fbx.md` |
| Give a new mesh its skin weights from stock: a bare mesh with no armature (`--adopt-skeleton` copies stock's 27 bones in), or one already on the stock skeleton (new Zidane, remeshed copy, tailless model) | `weights new.glb --from stock.glb --out OUT.glb [--adopt-skeleton] [--radial 0.25 --soften 0 --repair 40]` (a body that is not stock's: also `--polish` on weights from Blender) | `references/weights.md` |
| Check a skinned model through every clip before export: candy-wrapper twists, volume loss at joints, arm through torso, bad weights | `deform-check cand.glb --ref stock.glb --out-dir NEW` | `references/weights.md` (deform-check section) |
| Fit named facial landmarks on an existing head mesh and keep pins and masked areas fixed | `tools/face_fit.py` (Blender) | `references/inspect.md` (Fit head landmarks in Blender) |
| Check a music loop or prioritize renders for an orchestra listening review | `tools/audio_review.py` | `../../docs/audio-review.md` |
| Edit stems, mix, master, and compare bounces | `tools/audio_mix.py` | `../../docs/audio-mix.md` |
| Profile music bandwidth and verify timing after restoration | `tools/audio_remaster.py` | `../../docs/audio-review.md` |
| Count pinched skin and folded (inside-out) triangles in every clip, stock and candidate side by side, with the worst triangles by mesh and joint; rigkit-based | `deform STOCK.glb CAND.glb [--json] [--render-dir NEW]` | `references/weights.md` (deform section) |
| Erode a heightfield (droplets, then talus) with a mask that keeps placed features unchanged; get deposition and flow maps | `gaw terrain erode IN.hf.json --out-dir NEW [--mask M]` | `references/terrain.md` |
| Gate a heightfield for procedural tells (periodic bumps, long straight ridges or gullies, an even beach or shallows band, relief made at one size) | `gaw terrain artifacts IN.hf.json --out-dir NEW` | `references/terrain.md` |
| Measure haze and the warm-light, cool-shadow split in a landscape frame or photo, against a reference image | `gaw terrain look CAPTURE --out-dir NEW --reference REF` | `references/terrain.md` |
| Check a landform along a line (crown, swale, valley, grade) or draw a hillshade plan with contours and overlays | `gaw terrain section`, `gaw terrain shade` (also `synth`, `convert`) | `references/terrain.md` |
| Browse and retexture a local Super Mario RPG catalog or operate it from an AI client | `smrpg` | `references/smrpg.md` |

## Core loops

**Edit loop.** `report` and `uv` on the input, then `requests show latest --json` for the user's marks. Edit. `compare stock cand` (did only the intended parts change?). `judge --golden-dir ... cand` (does it still look like the original?). `views render cand` (look at the saved close-ups yourself). `requests locks latest cand` (did locked places stay put?). Stop at the first red check and fix that before going on.

**Layout loop.** `pattern` (or `relayout`) writes a new folder and runs its own checks. Read `checks.json`. Then `judge` the new GLB against goldens. Then paint on the sheets or `bake` pictures onto them, then `judge` again.

**Ship loop.** `ship` the final sheets, read `ship-report.json`, test in a private game copy.

## Never

- Never write to a game folder, an input file, or the user's only copy. Outputs go to a new folder; `--out-dir` must be new or empty.
- Never call a result good from a pass line alone. Open the review sheets or renders and look. A green check that cannot catch the problem is not evidence.
- Never run a game, window or Blender job in the foreground without a time limit. Run long jobs in the background and tell the user what is running.
- Never move or repack a texture box the game reads at fixed texels (FF9 blink boxes) without `--keep-stock` or `--keep-blink`.
- Never commit or publish model files, game textures or screenshots of game assets unless the user asked.
- Never kill a process you did not start. A running `gaw.exe` may belong to another chat.

## When gaw surprises you

If a command fails, lies, needs a flag this skill does not mention, or you lose time to something not written here, append one line to `skills/gaw/local/feedback.md` (create the file if it is missing): `date | command | what happened | the fix`. Then continue the task. `MAINTAINING.md` explains how those lines become skill edits or code fixes.

## If present

- `local/notes.md`: this machine's paths, test runtime and game-test rules.
- `local/feedback.md`: past surprises, newest last. Skim it before a long run.
