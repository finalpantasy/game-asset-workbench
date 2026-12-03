# Game Asset Workbench (GAW)

**A workspace for creating and remastering game models, textures, effects, and audio. AI assistants use the same tools through MCP and the command line.**

**[Download the Windows x64 preview](https://github.com/finalpantasy/game-asset-workbench/releases)** · [Install on Windows](#install-on-windows) · [AI assistant guide](#using-it-with-an-ai-assistant)

Compare two versions of a model, find every pixel and vertex that changed, unwrap it onto a clean sewing-pattern UV layout, and check an HD retexture before it goes near the game. Every tool runs from the command line and writes plain files and JSON, so an AI assistant can drive it, read the results and fix its own mistakes. People get a native egui/wgpu window for the same tools, including a page for marking what is wrong so the AI knows where to look.

Today it is built and tested on Final Fantasy IX character GLB exports. The GLB, UV, render and texture code has nothing FF9-specific in it, and the goal is every kind of asset in any game: characters, props and scenes.

![Compare: two versions of a character side by side, with the changed pixels marked on the texture](docs/screenshots/compare.png)

*Compare: Finish v29 against Belt v53d at field size. 1,890,745 pixels changed, all of them paint. The panel says which parts of the model hold the changes and which parts are untouched.*

> **Not affiliated with Square Enix.** This repo ships no game data: no models, no textures, no extracted files. You bring your own legally obtained copy of the game. Final Fantasy is a trademark of Square Enix. The screenshots show the tool running on local exports from the author's own copy.

## Install on Windows

Extract the Windows x64 release and open **Game Asset Workbench.exe**. Double-click **Install Game Asset Workbench.cmd** to add it to Start and the desktop. [Windows releases](https://github.com/finalpantasy/game-asset-workbench/releases)

Open separate tabs for songs, textures, models, and scene patches. Drag a tab out of the window to put it beside your other work. Drag it back or choose **Window → Dock workspace**. Press **Ctrl+N** to open another Workbench window. Use `gaw.exe` for the command-line tools.

## What it does

- **Compare**: put an original model and a candidate side by side. Changed triangles turn magenta, dead triangles turn red, and a panel lists changed pixels per texture and per model part. Parts the candidate leaves alone get a green "Untouched" tag.
- **Review candidate**: in Compare, see whether the latest request for A still holds on B, select a saved close-up, check B for animation deformation, or export B with FBX readback. Check FFIX behavior in a private game run.
- **Inspect**: check one file. Click a part and see where it sits on the texture, how many triangles show the same pixels (so you know what a brush stroke will also paint), how dense the pixels are, and which parts mirror, stack or fold onto each other.
- **Safe swap**: drop a painted PNG into a copy of a GLB. The tool proves that only that texture changed (every other byte block, the JSON and every mesh match) and never overwrites a file.
- **Mark & fix**: mark what is wrong on the model or the texture, then either write a request an AI assistant can read (screenshot, masks, marked triangles by part) or make a rough edit yourself with shape and paint brushes and save it as a new file with the checks run for you.
- **Blender character scene** assembles a shared rig and supplied face, hair, or armor layers around aligned reference planes. [Scene setup](skills/gaw/references/character-references.md#assemble-a-blender-scene)
- **Character references** aligns front and side artwork and measures width and depth at marked heights. [Character reference setup](skills/gaw/references/character-references.md)
- **Terrain review** opens a heightfield and shows its hillshade, artifact overlay, and check results. [Terrain tools](skills/gaw/references/terrain.md).
- **Scene Patch** fits and color-matches replacement PNGs, cleans transparent fringes and purple casts, and supports masked Paint and Clone touchups. [Scene Patch workflow](skills/gaw/references/scene-patch.md)
- **Particle Workshop** lets you author sparks, auras, curved ribbons, and shockwaves with editable physics, lifetime curves, C# export, and transparent flipbooks. [VFX authoring skill](skills/gaw-vfx/SKILL.md)
- **FFIX Capture Review** aligns saved takes by native cues and fits an authored particle recipe to a stock cast's tick window. [Capture workflow](skills/gaw-vfx/SKILL.md#review-native-ffix-captures)
- **Texture Paint** draws and replays paint or clone strokes inside an atlas mask. It can build one from a mesh and flag texels shared with other surfaces. [Texture Paint workflow](skills/gaw/references/texture-paint.md)
- **Texture review** locates UV folds, captures unlit GLB views and data passes, and checks detail retention across camera distances. [Texture review workflow](skills/gaw/references/texture-review.md)
- **Sewing-pattern UV layout** (`pattern`): cuts a model into pieces by body part, flattens each piece, stands it upright, pairs left and right pieces side by side and packs them at one texel density. Built in, no Blender needed. Stock folds and stacked mirror copies come apart, so every surface gets its own pixels.
- **Dense UV re-layout** (`relayout`): the older route. It runs a script in Blender 5.2 (headless) and copies the old paint across.
- **Paint projection bake** (`bake`): project a painted picture onto the texture atlas from a chosen camera, with guide, ID and depth images and a leak check.
- **Perceptual judge** (`judge`): compare two renders or two GLBs with LDR-FLIP and SSIM, scored per body part. It can store a set of golden views and check new candidates against them.
- **Face Fit for Blender** moves named head landmarks within a painted mask and saves the result as a shape key. [Set up facial controls](skills/gaw/references/inspect.md#fit-head-landmarks-in-blender).
- **Audio review** measures a music loop seam, writes a listening preview, and ranks renders for an orchestra listening review. [Review audio with PyMusicLooper and FADtk](docs/audio-review.md).
- **Music Workshop** edits and mixes stems, masters to a loudness target and true-peak ceiling, and opens a browser studio for comparing bounces. [Mix and master music](docs/audio-mix.md).
- **Orchestral Audio Studio** syncs rendered stems, edits up to 64 clips, reviews revisions and loop seams, and exchanges projects with other DAWs. Print a stem through an installed VST3, CLAP, or JSFX effect and save its settings for reuse. [Arrange orchestral audio](docs/audio-library.md)
- **Audio remaster review** profiles bandwidth and checks timeline and loop preservation after an offline repair. [Review Apollo and AudioSR trials](docs/audio-review.md#decide-which-sources-to-restore).
- **Hair tool** (`hair`): rebuild hair cards from a flow field with strand-aligned UVs and a strand synthesizer, plus checks across UV seams.
- **Hair remaster tools** build pointed cards that share a reusable 4K atlas, measure coverage against stock, paint strands across cards and scalp, and graft a donor onto the base rig. Review hard-to-see gaps with five oblique macro cameras. [Hair workflows](skills/gaw/references/hair-strap.md#canonical-card-strips)
- **Strap tools** (`shells`, `strap-rebuild`, `strap-sweep`): find loose pieces of a mesh and rebuild a flat belt-strap card as a solid strap.
- **DXT shipping** (`ship`): write sheets as Memoria raw textures (DXT1, DXT5 or RGBA32 with a full mip chain). In progress, see [Limits](#limits-and-what-is-untested).
- **Byte-exact GLB writing**: a file written back from its parsed parts matches the input byte for byte (`roundtrip`).

| | |
|---|---|
| ![Inspect: one model next to its texture with part usage](docs/screenshots/inspect.png) | ![Mark & fix: a marked area on the model and the texture, with a note for the AI](docs/screenshots/mark-and-fix.png) |
| *Inspect: the belt band selected, with Touch and Reuse on. Teal triangles share pixels with the band, and colored texture areas are mirrored, shared or folded.* | *Mark & fix: 66 triangles marked with the soft brush and a note typed. The Marked card counts them by part.* |

![Terrain: a hillshade with elevation and artifact-check results](docs/screenshots/terrain.png)

*Terrain review on a generated island.*

![Scene Patch preview of a color-matched replacement on a wooden plaque](docs/screenshots/scene-patch.png)

*Scene Patch on a generated still life. The replacement adds the engraving while the mask protects the wall and frame.*

Screenshots were captured with `gaw view ... --screenshot` on a hidden desktop.

## Using it with an AI assistant

`skills/gaw/` is a skill for Claude Code and Codex. It tells the assistant which command to use for a job, the order to run them in, and what never to do. Flags come from `gaw help`, so the skill doesn't go stale. To install it, link or copy `skills/gaw` into your skills folder (`~/.claude/skills/gaw` for Claude Code, `~/.agents/skills/gaw` for Codex).

Changing gaw? Update `skills/gaw` in the same change; `skills/gaw/MAINTAINING.md` says how. `cargo test -p zidane-inspector --test skill_coverage` fails when a command in `gaw help` is missing from the skill.

## Build

You need a recent stable Rust toolchain (edition 2021) and a GPU driver that supports wgpu (DirectX 12, Vulkan or Metal). The window has only been run on Windows 11.

```bash
git clone https://github.com/finalpantasy/game-asset-workbench.git
cd game-asset-workbench
cargo build --release
```

The program is `target/release/gaw` (`.exe` on Windows). The first build downloads the libraries (egui, wgpu, image, rfd, spade) and takes a few minutes. A second small program, `zidane-inspector`, is the old name: it runs `gaw` from the same folder with the same arguments. The crate folder is still `crates/zidane-inspector`.

Run `cargo test --release` for the portable suite. Cargo lists private FFIX tests as ignored. To run them, copy [the fixture manifest example](docs/ffix-fixtures.example.json) outside the repository, fill in your local paths, and set `GAW_FFIX_FIXTURES` to the manifest's absolute path. Relative asset paths resolve from the manifest's folder.

Run `cargo test --release --workspace -- --ignored` for all private tests, or `cargo test --release -p wb-core --test relayout -- --ignored` for the Vivi checks. An explicitly requested test fails if a required fixture is missing.

Use the [crate check](tools/prop_portability/README.md) to test a Windows build without game files.

For a redistributable build, run `python tools/build_release.py` with dependencies already cached. It remaps the builder's home and source paths, writes to `target/redistributable` by default, and stops its owned build after ten minutes; rerunning reuses completed dependency artifacts.

## Quick start

```bash
# Open the window on Compare
gaw

# Compare two GLBs in the terminal
gaw compare original.glb candidate.glb

# Open Inspect on one file with a part selected, and save a screenshot of the window
gaw view candidate.glb --part belt-band --touch --reuse --screenshot inspect.png

# Make a sewing-pattern UV layout (no Blender)
gaw pattern character.glb --out-dir NEW_FOLDER --size 4096
```

In Compare, load A and B, then add another GLB in C. Choose **Side by side**, **Swipe**, or **Three-way**. Use the A or B file menu to switch in an open model. [Compare layouts](skills/gaw/references/inspect.md#compare-layouts)

Keys in the window: Space plays or pauses, 1/2/3 pick field, battle or close-up, F/B/S turn the camera, D toggles dead triangles, C toggles changes, T and U toggle Touch and Reuse on Inspect, Ctrl+O opens a file, F1 opens Help.

## Commands

| Command | What it does |
|---|---|
| `view [file.glb]` | The window. With no file it opens Compare, with a file it opens Inspect. Options: `--page inspect\|compare\|swap\|mark\|terrain\|references`, `--a`, `--b`, `--clip`, `--time`, `--size field\|battle\|close`, `--part`, `--touch`, `--reuse`, `--region U0,V0,U1,V1`, `--texture`, `--changes`, `--dead`, `--tol N`, `--advanced`, `--screenshot out.png` |
| `compare a.glb b.glb`, `compare-tree` | Compare textures, materials, meshes, rigs, weights, animation keys, and scene placement, for two files or two folders. Use `--fail-on` to gate selected changes. |
| `inventory`, `contact-sheet` | Catalog GLBs and build labeled thumbnail sheets. |
| `textures`, `clips` | List or extract embedded textures, inspect animation keys, and save a GLB with a selected clip. |
| `textures check BEFORE.png AFTER.png --mask MASK.png` | Check that a paint edit stays inside a Mark & Fix mask and preserves alpha. |
| `sculpt MODEL.glb RECIPE.json --out-dir NEW` | Replay a localized shape edit and verify preserved rigging and asset data. |
| [MCP server](docs/mcp.md) | Use texture baking, terrain, model, audio, and Blender workflows from an MCP client. |
| `sprite-sheet`, `sprite-frames` | Render animation frames to PNG sheets and assemble Godot SpriteFrames resources. |
| `ffix search`, `ffix field`, `ffix model` | Look up scenes and assets in a [local FFIX reference library](skills/gaw/references/ff9.md). |
| `lrview`, `smrpg` | Inspect local Lightning Returns texture sets or browse and paint a Super Mario RPG catalog. `smrpg --mcp` serves the catalog over stdio. |
| `terrain`, `locks` | Analyze and erode heightfields, or measure locks on alpha-cut hair cards. |
| `report [file.glb]` | Triangles, data arrays, joints, clips, dead triangles by body region, `--coverage SIZE` for unused texels |
| `uv [file.glb]` | UV islands with density, the texels two surfaces share, and with `--part` what painting that part touches |
| `swap in.glb --image NAME --png painted.png --out new.glb` | Safe swap with checks. Never overwrites |
| `pattern in.glb --out-dir DIR` | Sewing-pattern UV layout, pattern sheet, part, position and normal maps, `legend.json`, then the checks. Options include `--keep-stock`, `--orient-bones`, `--mirror-pairs`, `--metrics`, `--id-maps`, `--low-stretch` |
| `relayout in.glb --out-dir DIR` | Dense UV re-layout through Blender. `--check done.glb` only runs the checks |
| `bake file.glb --step guide\|register\|bake\|demo` | Paint projection bake onto the atlas |
| `judge REF TEST` | Perceptual check of two PNGs or two GLBs. Also `--make-goldens`, `--golden-dir`, `--strands` |
| `hair file.glb --out-dir DIR` | Hair card retexture and optional geometry rebuild |
| `hair-fit cards.glb --visible MEASURE/visible.bin --out-dir DIR` | Measure replacement coverage and locate missed stock samples |
| `graft base.glb --part hair --from donor.glb --out NEW.glb` | Replace a part, transfer skin weights, and check deformation against the base |
| `shells`, `strap-rebuild`, `strap-sweep` | Loose-piece report, belt-strap rebuild, strap check sheets |
| `ship SHEET.png --out-dir DIR` | Write Memoria raw textures with mips |
| `defects cand.glb --out-dir DIR --ref ref.glb` | Find places to fix: smear, flat patches, specks, jagged edges, seam stripes, direction breaks, hard edges where one hair card lies on another. Writes `defects.json` and one picture sheet per kind |
| `gate --spec gate.json` | Run `defects` on a reference and a candidate, apply per-kind limits and marked places, print PASS or FAIL per rule, exit 1 on a fail |
| `closelook --marks marks.json --reference ref.glb --candidates a.glb ..` | The same close-up for every marked place, reference and candidates side by side, so a look by eye can be repeated |
| `fbx file.glb --out DIR` | Write the FBX that Memoria loads as a custom model, with the `boneNNN` skeleton. `--mod-layout`, `--readback` |
| `weights new.glb --from ref.glb --out OUT.glb` | Copy bone weights from a reference model onto a new mesh. Refuses a skeleton that doesn't match. `--adopt-skeleton` gives a bare mesh the reference skeleton; `--repair` and `--polish` fix stretched joints |
| `deform-check model.glb --ref ref.glb` | Pose the model through every clip and flag stretched or squashed triangles, bad weights and body parts passing through each other, measured against the reference |
| `boundary-check`, `paint-fix`, `line-repaint` | Check and repaint where two pieces meet (belt over shirt, strap edges) |
| `requests [list\|show NAME]` | List and print the requests saved from Mark & fix |
| `requests locks NAME cand.glb` | Check a candidate against the places a request locked. Prints "Locks held", or the places that moved and exits 1 |
| `views [render cand.glb --out-dir DIR]` | List the saved inspection views, or render a candidate from each one, posed like the view |
| `roundtrip --out copy.glb` | Write the file back from its parsed parts and check it matches the input |
| `render --out view.png` | Save the model view and texture without opening a window |

Run `gaw help` for every option. Add `--json` to most commands for machine-readable output.

The [GAW skill index](skills/gaw/SKILL.md) covers command workflows and the Blender, hair, texture, and terrain helpers. Build the SMRPG catalog from your own extracted files; GAW does not ship a catalog or game data.

## How the comparison works

- Textures are matched by image name. Files with the same bytes count as unchanged without a pixel pass. Otherwise a pixel counts as changed when any channel differs by more than the tolerance (default 0). If the sizes differ, the smaller one is scaled up first.
- Meshes are matched by name. When vertex counts match, each vertex is checked for a new position or a new UV.
- A triangle shows as changed when a changed pixel lies inside its texture area or one of its vertices moved or got a new UV.
- A part is untouched when no changed pixel lies in its area of the part map and none of its triangles, on either side, is marked changed.

## Sewing-pattern layout

`pattern` turns a model into a layout a person or an AI can read like a sewing pattern. It is all Rust in `wb-core` (`pattern.rs`, `flatten.rs`, `rebuild.rs`, `font.rs`).

1. **Cut.** Each triangle gets a body part from the bone with the most weight. Pieces are the stock UV islands split where the part changes.
2. **Flatten.** Each piece is unfolded with least-squares conformal maps (LSCM). A closed ring such as a hat, sleeve or boot is cut like a tailor would cut it, into front and back panels and then across, until the flat piece no longer lies on itself.
3. **Straighten.** Each piece turns so the body's up points up the page.
4. **Scale.** One texel density for the whole model, with a higher factor for the head and hands.
5. **Pair.** Left and right pieces of the same part sit side by side.
6. **Pack.** Rows by part, with a name strip above each piece, at the largest scale where every sheet fits.
7. **Paint.** The old paint is copied through each triangle, then bled outward into the gaps.

It writes the new GLB and sheets, plus a labeled pattern sheet with numbered seams and a `legend.json`, and runs checks: same skeleton, clips and triangle counts, no texel on two surfaces, and renders from four sides that match the input.

In the author's runs on Final Fantasy IX characters, Vivi's 67 pieces and 100 seams took 5.3 s at 4096 px, and texels shown on two surfaces went from 623,097 to 0 on the body sheet. Zidane took 8.6 s. Render difference against stock stayed under 2.3 of 255 at the worst of four views.

## Character projects

Select an existing folder with `gaw --project DIR`, or set `GAW_PROJECT`; all commands accept the flag, and child checks inherit the selection. Run `gaw project --project DIR --json` to inspect the resolved paths.

The default reference is `DIR/stock.glb`, with requests, saved views, and edit outputs beneath the same project; create `DIR/exports` before saving a model. An optional `DIR/gaw-project.json` can set `stock`, `parts`, `goldens`, and `game_root` using paths relative to DIR:

```json
{
  "stock": "models/hero.glb",
  "parts": "parts",
  "goldens": "approved",
  "game_root": "../private-game"
}
```

Edit saves refuse existing files and paths outside the project, including directory aliases. Output checks protect the configured game installation and detect FFIX installations by their `FF9.exe` or `x64/FF9.exe`, with `Modding` allowed. The source package includes no game models or part maps.

See [the project reference](skills/gaw/references/project.md) for precedence, output paths, and incomplete visual-check status, and [the layout reference](skills/gaw/references/layout.md) for the Blender requirement and bundled script.

## Limits and what is untested

- Windows 11 only. Other platforms have not been built or run.
- Developed against one game's character exports (Zidane and Vivi). Other FF9 characters and other games are untested, and part names need your own part maps.
- The battle-size view (160 px tall) is an estimate. The field size (237 px) was measured in one game frame.
- A triangle gets the part under its texture centroid, so triangles that cross a part edge go to one side.
- Clicking was checked with `--click-model`, not a real mouse. The window has only run on a hidden desktop.
- Nothing produced here has been loaded back into the game, except a private test of one pattern layout. Safe swap, the pattern layouts, the strap rebuild and the hair rebuild all need a game-side check before anyone calls them done.
- `ship` (Memoria raw textures with DXT1/DXT5) is in progress. The encoder and the decode-back check exist, but the output has not been tested in the game.
- `bake` works on a self-test and on masks. Local warp registration of a painted picture is an open gap.
- `judge --strands` separates hair versions from each other. It does not score absolute hair quality, and its limits are provisional.
- The "Review reel" page on the rail is a placeholder.

## Status and contributing

This is a working tool from an active modding project, published as it is. Issues and pull requests are welcome, especially for running on Linux and macOS and testing other characters. Please keep game data out of pull requests: no GLB, FBX or game PNG files. The `.gitignore` blocks the common ones.

## Layout

- `crates/wb-core`: GLB parsing and byte-exact writing, skinning and clips, mesh checks, comparison, CPU renderer, pattern layout, hair, bake, perceptual metrics.
- `crates/zidane-inspector`: the command line and the egui window (wgpu backend). `app.rs` holds the pages, `viewport.rs` the model views, `doc.rs` file loading, `theme.rs` the look.
- `tools/uv_relayout.py`: the Blender script behind `relayout`.

## License

MIT, see [LICENSE](LICENSE). Final Fantasy IX and its assets belong to Square Enix. This project is not affiliated with or endorsed by Square Enix or the Memoria project.
