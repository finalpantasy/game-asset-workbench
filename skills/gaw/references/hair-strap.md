# Hair, straps, thin lines

Commands: `hair`, `judge --strands`, `shells`, `strap-rebuild`, `strap-check`, `strap-sweep`, `line-repaint`, `boundary-check`, `paint-fix`. Flags: `gaw help`. Outputs go to new folders or new files.

## hair

The atlas preview uses the full sheet up to 1,024 pixels. Larger sheets use the first mip that fits. Chart outlines follow the preview dimensions.

`gaw hair file.glb --out-dir NEW` retextures hair cards from parameters: a flow field over the cards, strand-aligned UVs, a strand synthesizer, checks and turntable sheets. `--rebuild-model` also rebuilds the card geometry (clean strips along the flow, fold rows, tips trimmed to the stock alpha outline).

- Pick the hair triangles with `--part NAME` (kit part map) or `--mesh NAME`; give the texture with `--sheet`.
- `--look stock|warm` is a palette choice, a taste decision for the user.
- Strand coordinates must come from the stock solve (`--model-param stock`, the default). Re-solving on a finer mesh gave 9 to 22 flow breaks. Leave flow smoothing at its default.
- Read the check lines: flow breaks across joins, Lab color across joins, fringe at every mip level, duplicate faces. Zero breaks and zero fringe is the bar.
- `--rebuild-model` writes the stock-mesh version to `OUT/stock-mesh` as a fallback. Keep it.
- A run without `--rebuild-model` keeps the stock positions but still gives the cards new strand-aligned UVs (more vertices, new chart packing), so it is not texture-only. `--uv stock` also writes `OUT/stock-uv/NAME`: the stock file with only the hair sheet replaced. That bake is resampled into the stock UVs (`--uv-pad` gutter; texels another part shares stay stock). Positions, UVs and indices match stock exactly, so no FBX is needed and blink keeps working. The turntable gets a "stock UVs (texture only)" row. Zidane's stock hair UVs are mirrored: 84% of the hair texels serve both sides of x = 0. The +x side is painted and the -x side shows it mirrored, as in the stock paint. Two blends hide card edges in the stock layout, and both are on by default: `--uv-seam 24` blends paint across every UV edge two hair triangles share (where one card folds back over its neighbor, the two sides were painted apart and the fold read as a cut), and `--uv-cross 0.12` gives a card lying on or passing through another a share of the other's paint near its own open edge. Pass 0 to turn either off. Default version (v8 w0c, 2026-11-17): `gaw hair exports/Zidane-idle-overlays.glb --part hair --keep-blink --look warm --grow-part --uv stock --paint-weight 0.6 --paint-strong 0.95 --paint-strong-deg 40 --ao 0 --highlight 0 --crisp 1.4 --crisp-radius 48 --crisp-fade 32 --lightness 0 --chroma-scale 1.1`. The file is `experiments/zidane-hair-tool-v8/candidate-w0c/`. It passes the hair gate except the mark 2 speck, the one named exception: that box is a card's stair-stepped edge that stock shows too. It loaded in the private runtime (11-17, field walk, battle 1, blink working). Next to stock in the same field view it keeps the lock layout and parting and is a little warmer. In battle it reads more saturated orange, and at 3840 px faint fiber-gap dashes show on the back of the head. The tool's own flag defaults are unchanged, so pass these flags to get it. v7 (the same base flags without the last five) passed the old count-only gate but fails the edge-by-edge rule below with one new cut at orbit_y045 (step 38.9 against stock's 25.1). See `experiments/zidane-hair-tool-v8/REVIEW.md`.

To find which triangles make a cut, `--pick-maps` writes `OUT/pick-VIEW.png` and `pick-VIEW.bin` (480 x 480 little-endian i32, the mesh's triangle index per pixel, -1 elsewhere) for the closelook turntable cameras and stops. Read the triangle indices on both sides of a mark's box, then compare their 3D edges, UV edges and planes: a shared UV edge is a fold, two cards a small distance apart are an overlap. Comb (`--comb`) only helps when the strokes point the wrong way; it does not fix paint that breaks at a card edge.
- `--backfaces drop` saves triangles but only if the game culls back faces. Ask before using it.
- Form comes from a frequency split. The lock layout, crevice darkness and shading come from a guide in the stock UV layout (the stock sheet by default, or `--guide PNG`, such as a painted or `bake` sheet), blurred along the surface and regraded by `--look`. The synthesizer adds only fine strands. `--guide none` brings back the synthesizer-only look, which reads flat. The `form:` line compares low-pass lightness with stock: correlation near 0.9 and a lock contrast ratio near 1 mean the lock design survived. The guide is blurred inside groups of locks joined by welded edges (`hair::guide_groups`), not inside one lock, so a lock that meets another one keeps the same light and dark across the join.
- AO (`--ao`) and a strand highlight (`--highlight`, 0 turns it off) are baked into the texture because FF9's shader is unlit. Both darken a lower layer against the card on top of it, so card edges read as straight dark cuts (the bangs, mark 1). `--ao 0 --highlight 0` removed that cut; the guide still carries stock's lock light and dark. Keep `--view normal` (the default). A fixed front viewer puts a pale, strandless smear on the back of the head.
- Hairline triangles outside the part (Zidane's olive widow's peak) need `--grow-part`, or `--include` with triangle indices. The run prints the triangles it added. Grown triangles become their own lock, so they cannot bend the cards' flow. When they were merged into the front lock, the run had 6 to 23 flow breaks. For paint they still join the cards: with surface strands they take the guide of the locks they weld to. Before v5 they got none and rendered as flat orange wedges at the peak.
- Stair-stepped tips: `--tip-refine` (subdivision near the alpha cut) and `--tip-blur` (smooths the cut line) under `--rebuild-model`.
- Every layer is computed on the 3D surface and baked into each chart, and gutter texels take their color from the triangle across the seam. So the two sides of a seam match by construction. The `seam:` line measures Lab at the seam itself; `--seam-tol` only nudges gutter texels where the sides still differ (a safety net).
- The alpha channel is a signed distance to the cut line (`--sdf-spread`, in texels), so the game's 0.5 cutout stays smooth when magnified and at mips. The `alpha coverage` line should stay nearly flat from mip 0 down.
- One flow field covers all the hair: nearby layered cards of other locks pull toward each other (`--couple`; 0 = per lock), and the `flow over the whole hair` line gives their angle before and after. It also names locks whose flow runs away from their faded tips (`--tip-flip` turns them).
- Combing: `--comb strokes.json` takes guide strokes that a person drew on the surface. The flow follows them where they lie (`--comb-radius`). The `hair` run also writes `OUT/flow.json`, the solved flow, for overlays.
- To find leftover fringe texels, set `GAW_FRINGE_AT=1` before the run. Each one is printed with its level, position and color.

### Close look

Zero breaks and zero fringe do not mean a person will accept the hair. Close up, one screen pixel covers about 7 texels of a 4096 sheet (mip 2 to 3), so detail finer than about 15 texels averages into blur. The `close look` line renders 8 close-up views of ours and stock, compares them, and fails the run (`checks.json` key `close_look`) on any of these:

- **Specks and tiny bits**: small pieces of one lock floating next to the hair (`--look-small`, px). More than stock fails. A stipple of mismatched paint is two locks fighting for depth. Our rebuild caused it by snapping gap vertices onto another lock's card. Gap closing now stops short, tip outline vertices stay put, and `--layer-sep` keeps stacked cards apart.
- **Holes**: see-through spots inside the hair. More than stock fails.
- **Sharpness across strands**: lightness change one pixel across the strand direction. Below `--sharp-target` times stock fails. The upsampled stock layer alone scores about half of stock. The fiber layer (`--strand-gain`, `--strand-width`, `--strand-fine-width`, `--strand-fine`) adds strands 20 to 30 texels wide with crisp edges so they survive the close-up mip.
  `--fiber-space surface` (the default) traces the strands on the 3D surface, so one strand runs on across chart seams and card edges. `--fiber-space chart` draws them per chart, as before v4. With surface strands the defaults are `--strand-gain 6` and `--strand-fine 0.15`: stock's broad lock light and dark (the guide) stays at full strength and the fibers sit quietly on top. Gain 14 and fine 0.5 read as wood grain (fiber share 45.8% of tiles against stock's 10.6%). The quiet fibers fail this sharpness bar and the flat bar below (v5: 1.40 and 0.0448 against stock's 0.0373). The gate's lock-scale rule is the check that matches the eye here.
  `--strand-smooth N` (default 16) diffuses the flow over N rings of neighbors inside a lock before the strands are traced. Neighbors that point more than about 70° away (a parting) are left out. The rebuilt strips bend by 20 to 55° at some welded rows, and a strand traced over such a bend changes angle at a straight line, which reads as a cut. 6 rings left the back-center step; 16 removed it. The cut at mark 7 is not from the strip layout: it showed on the stock mesh too. It came from baked AO and highlight plus flow that drifts from the stock paint.
  Two neighbor fibers can leave a dark gap 1 to 2 texels wide, which renders as a one-pixel line and counts as dots in `gaw defects`. Gaps narrower than 0.4 of a fiber cell are filled. Wider fibers (34 texels), softer fiber edges and weaker fine fibers were all tried against `gaw defects`; each one did worse on specks, flat patches or close-look sharpness.
  With `--uv stock` the run adds a `close look, stock UVs (texture only / stock)` line: the same sharpness measured on the file that ships. The resample into stock UVs loses almost nothing (v7: 1.36 on the tool layout, 1.40 on stock UVs, against stock's 1.92).
  Lightness passes on the bake, all off by default and all inside one chart: `--crisp K` with `--crisp-radius R` stretches detail finer than about 2R texels about a local mean. `--crisp-fade F` eases it in over F texels from chart and alpha edges. `--crisp-inner R0` leaves dot-scale detail alone. `--lock-lift K` stretches the band between `--lock-lift-inner` and `--lock-lift-outer`. `--fine-soften W` (radius `--fine-soften-radius`) blurs one- or two-texel detail first.
  Every lever that adds contrast to the hair also adds layer cuts at card edges, and v7 sits at 13 against a limit of 13.5. Stronger fibers read as wood grain, and a sharper guide (`--guide-radius` 0.5) adds cuts. Only the faded detail stretch held the cut count. The best case, `--crisp 1.4 --crisp-radius 48 --crisp-fade 32`, reached 0.96x stock sharpness and 10.0% lock-scale, but it still failed the speck rule at mark 2. That box is a card's stair-stepped geometric edge over a darker card (triangle 558), not paint, and any extra darkness there trips it. `--contrast` does nothing with surface fibers. See `experiments/zidane-hair-tool-v8/REVIEW.md`.
- **Flat patches**: 7×7 windows with lightness std below 1.6 in pieces of 60 px or more. A larger share than stock fails. This is the plastic look. Bright strands at the top of the sRGB gamut used to clip to one cream tone. Lightness now passes through a soft knee under the brightest in-gamut L, and fibers thin out along their length but never vanish.
- **Layer jumps**: where one lock's edge crosses another, strand direction differs by more than 40°. Counted per 1000 hair pixels; more than `--jump-tolerance` over stock fails. Strand direction comes from the flow, so a flow that drifts from the stock paint shows as diagonal strands meeting vertical ones. `--paint-strong` trusts the paint more where it runs close to the away-from-root direction. A higher value or a wider `--paint-strong-deg` brought back flow breaks at the crown sides (0.7 gave 1 to 26 breaks). With surface strands, 0.85 or more over 90° put dark dots and sawtooth stripes on the back of the head, and 0.8 over 90° put blotches on the bangs. 0.95 within 40° stayed clean.
- **Texture islands and holes**: alpha pieces under `--island-small` texels inside a chart. Any fails. The cutout is cleaned before and after the tip notches (`--alpha-min-area`, `--alpha-min-width`).

`close-look-layers.png` colors each lock in the close-up views (row 1 stock, row 2 ours; back faces darker; gray is another surface). Look at it when specks or jumps fail: a mixed dot pattern of two colors is depth fighting.

The detectors live in `wb_core::hairlook` (`measure` for a render with a layer id per pixel, `alpha_islands` for a sheet with a chart id per texel) and work on any part, not only hair.

Grown widow's-peak triangles have no stock paint to follow. With surface strands they take the guide of the cards they weld to, and the bangs shadow (`--grown-shade`), center crevice (`--crevice`) and root line (`--root-line`) default to 0. With `--fiber-space chart` those default to 20, 26 and 14.

Then run the gate and the close-look sheet from the Modding folder (`references/defects.md`, "The gate"):

    gaw gate --spec skills/gaw/references/zidane-hair-gate.json --out-dir NEW OUT/Zidane-hair.glb
    gaw closelook --camera turntable --marks skills/gaw/references/zidane-hair-marks-turntable.json --reference exports/Zidane-idle.glb --candidates OLD.glb OUT/Zidane-hair.glb --labels stock,old,new --boxes -,-,NEW/candidate --out-dir NEW2

Pass `--ref-run DIR` only when DIR was made by the same `gaw` build: a reference run from before a `defects.rs` change keeps the old counts (`experiments/goldens/calibration/gate-stock` dates from before the 2026-11-16 detector fix). The `card-edge` kind boxes straight card edges at marks 4, 7 and 8; still look at those crops at 2x, since a pass can hide a faint line. Gate counts move by about 3 between candidates that look the same (one gutter texel count off by a few dozen moved direction-break from 5 to 11), so read a result within 3 of a limit as a tie. The closelook turntable cameras fit the hair part's bounds, so crops line up between candidates only when the part keeps its shape.

Layer cuts are judged edge by edge against stock, not by count (rule type `stock-edge`, 2026-11-17). The gate's views use cameras fitted to the reference, so a cut box's pixels in the candidate's picture are the same place in stock's picture. For each box the rule takes the cut's own pixels (the strongest steps in the box, as many as the cut is long) and measures the Lab step across them the way the detector does, in both pictures. A box counts as new when stock steps by 14 or more on under 60% of those pixels (stock has no edge there), or when the candidate steps over 10 Lab harder than stock. The hair spec allows no new box. Card-overlap and silhouette edges that stock shows just as hard no longer count against a candidate, which the old count rule could not tell apart: w0 had 20 cut boxes against a limit of 13.5, and only 2 were new. `--cand-run DIR` rescores an earlier candidate run (its `defects.json` and `views/`) without rendering again, for trying a new rule on old runs. The rule only sees the colour step. The v6 fold at mark 7 shows a step only 1 to 2 Lab over stock's in the 768 px views, and no detector boxes it as a layer cut; no gate rule caught it in v6's run either. Look at the mark 4 and 7 crops at 2x.

Two counts in the gate used to include things that are not cuts on the rebuilt mesh (found on v5, 2026-11-16; the checks session changed `defects.rs` to leave them out, and the gate's reference counts dropped to 8 direction-breaks and 9 layer-cuts). Direction-break counted a front face and its back face as a pair: 79 of v5's 104. Layer-direction-cut fired on welded inner edges where the texture runs on and a strand edge happens to lie along the triangle edge: 87 of v5's 102. Before tuning against those counts, check where the boxes are; `experiments/zidane-hair-tool-v5/REVIEW.md` has the split. The gate renders with the mip picked from triangle area, so a card seen nearly edge-on reads as one flat tone and crisp strands on it can turn into one-pixel lines.

Still crop the sheets at full resolution and look. Passing these checks is necessary, not sufficient.

### Comb and flow files

`strokes.json` (written by the comb tool, read by `hair --comb`):

```json
{"gaw_strokes": 1, "source": "path/to/model.glb",
 "strokes": [{"mesh": 1, "weight": 1.0, "radius": 0.05,
              "points": [{"tri": 812, "bary": [0.2, 0.3, 0.5]}, {"tri": 815, "bary": [0.6, 0.2, 0.2]}],
              "positions": [[0.1, 4.2, -0.5], [0.1, 4.0, -0.5]]}]}
```

- `mesh` is the GLB mesh index. `tri` indexes that mesh's triangles in file order (indices 3k to 3k+2), not the hair tool's own numbering. `bary` sums to 1.
- Points run from root to tip. Each segment between two points sets the strand direction where it lies.
- `weight` (default 1.0) says how strongly the stroke overrides the stock paint. `radius` (model units; default `--comb-radius`) says how far it spreads.
- `positions` holds rest-pose points for readers without the GLB. `hair` ignores it.

`flow.json` (written by `hair` to its output folder, from the stock-mesh pass):

```json
{"gaw_flow": 1, "source": "path/to/model.glb", "mesh": 1, "comb_strokes": 0,
 "triangles": [{"tri": 812, "dir": [0.0, -0.9, 0.3], "region": 4, "coherence": 0.8, "ambiguous": false}],
 "breaks": [{"a": 785, "b": 807, "angle_deg": 79.4}]}
```

`dir` is the unit root-to-tip tangent in model space. `breaks` lists the joins the check calls a flow break.

`gaw judge --strands MODEL.glb [--ref STOCK.glb] [--out-dir D]` measures the direction painted strands run and scores how well they continue across UV seams. It separates bad hair layouts from good ones, but it also flags stock hair, so use it to compare versions, not as a pass/fail gate. Seam maps in `--out-dir`: green continues, red breaks.

## locks (measure, build in Blender, score)

Rebuilds stock card hair as real 3D strands from measured numbers, not from pictures.

1. Measure: `gaw locks MODEL.glb --out-dir D [--mesh 3 --cell 0.003 --cut 0.5 --min-rows 4]`. It reuses the `hair` flow and strand coordinates (u across, v root to tip), rasterizes each chart, keeps cells where stock alpha passes the cut, and traces runs row by row into locks. It writes `locks.json` (head frame, locks with rows: surface points `x` across each run, width, normal) and `visible.bin` (f32 xyz per visible cell). Zidane: 77 locks, 333,323 visible cells, about 0.3 s.
2. Build: `tools/lockkit/run_blender.ps1 tools/lockkit/build_locks.py D/locks.json OUT`. One parametric bpy script; tune the variables at its top. Writes `locks-hd.glb`, `.blend`, `build.json`.
3. Score: `tools/lockkit/run_blender.ps1 tools/lockkit/score_locks.py STOCK.glb D CAND.glb OUT`. Writes `score.json`, a six-view `sheet.png` (rows: stock, candidate on the hairless head, one color per strand) and `sil-front/side/top.png` (gray both, red stock missed, blue candidate extra). Numbers: coverage of stock's visible hair within 0.006 (points inside the new volume count), stray candidate surface far from stock hair, silhouette IoU front/side/top (candidate triangles rasterized exactly), mesh checks.

`run_blender.ps1` waits on `logs/HEAVY.lock`, runs Blender headless at BelowNormal, and kills it by PID after 10 minutes.

How `build_locks.py` makes strands, in order:
1. u-lines: one strand per constant-u line per chart, `SPLIT_W` apart, placed on each row's measured surface points, width clamped to the cutout edge.
2. Fill pass (`FILL`): cutout the u-lines missed (spike tips, slivers) is traced as extra strands that start `FILL_LEAD` rows early, under the mass.
3. Seam joins (`JOIN_*`): a u-line stops at its chart's edge, which is a UV seam, not the end of the hair. Each end joins the nearest start ahead of it that runs the same way, so strands cross charts.
4. End test (`PROBE`): an open end with stock hair continuing past it is a seam end (kept wide, pushed `EXTEND` further); otherwise it is a real tip and tapers to a point. Only real roots get `ROOT_TAPER`.
5. Variety (`VARY_THICK`, `VARY_LIFT`): random per-strand thickness and normal offset, against the ribbed-tube look.

Zidane results (glTF space, build and score about 1 to 2 minutes each). Scores from 11-18 on rasterize the candidate exactly; earlier IoU splatted vertices and read about 0.2 low, so only the rescored E row compares:

| Build | Coverage | IoU front / side / top | Tris | Notes |
|---|---|---|---|---|
| E, u-lines only | 0.816 | 0.918 / 0.923 / 0.964 | 19,700 | sawtooth shelf at chart seams, missed spike tips |
| G, + fill pass | 0.861 | 0.959 / 0.956 / 0.967 | 25,696 | tips filled, pebbles near the ear |
| H, + variety | 0.898 | 0.957 / 0.954 / 0.962 | 25,696 | less corrugated |
| J, + seam joins and end test (default) | 0.898 | 0.954 / 0.954 / 0.962 | 25,330 | shelf gone, strands run continuous; 271 strands |
| K, stricter end test | 0.894 | 0.949 / 0.949 / 0.961 | 24,310 | more pointed ends, part of the shelf back |
| F, E + `FOLLOW 0.75` (old scorer) | 0.857 | | | busier side band; `FOLLOW` stays 0 |

Gotchas:
- Raw glTF space is upright (up +y, front -z). Blender's import shows the model posed, so the scorer strips the armature modifier and parent first.
- `u` and `v` are not model units. Spacing and width must use the measured scale (surface length of a run divided by its u span), or strands come out thin with gaps.
- Splitting a run by its chord makes wings; place splits along the measured surface points `x`.
- Building one tube per traced lock makes ledges where a child splits off a parent. Building strands along constant-u lines per chart avoids that.
- Score silhouettes from triangles, not from vertex splats: long strand faces leave splat holes that read as missed hair.
- The glTF round trip does not keep the per-strand color attribute reliably; the scorer colors each connected piece itself.
- Open on J: some bang ends near the eyes end blunt (the end test reads the hair layer underneath as a continuation), a few elbows where joined strands change direction, lower nape still busy.

### Canonical card strips

The Python card builder uses NumPy and Pillow and reads the same measurements as the Blender builder.

```text
python tools/lockkit/build_locks.py MEASURE/locks.json CARDS --mode cards
gaw graft STOCK.glb --part hair --from CARDS/locks-hd.glb --locks MEASURE/locks.json --out CANDIDATE.glb
```

Each strip follows the measured surface and uses U across the card and V from 0 at the root to 1 at the tip. The builder splits broad locks along their cross-sections at the width set by `--max-width` and joins aligned runs before tapering each strip to a single vertex.

`locks-hd.glb` embeds the 4096 × 4096 RGBA atlas and the build saves the same PNG beside it. Pass `--atlas STRANDS.png` to reuse a sheet with the roots at the top. Review the silhouette in the macro views and find the source locks and tips in `build.json`.

### Check replacement coverage

```text
gaw hair-fit CARDS/locks-hd.glb --visible MEASURE/visible.bin --out-dir FIT
```

The report measures how many visible stock samples are within `--reach` of the replacement triangles in bind space. It gives the largest misses and an area-weighted estimate of replacement geometry outside reach. Use `--min-cover` to gate a build on a coverage percentage and `--mesh` to audit a named part of an assembled GLB. `--sample-step` subsamples the coverage check. The excess-area estimate still uses the full measurement.

The front, right, and top maps show green covered samples, red gaps, and blue candidate probes outside reach. The check measures geometry. Review the alpha-cut silhouette in the macro views.

### Paint, assemble, check (game-ready GLB)

`build_locks.py` also gives every strand its own tile in one `ATLAS` px atlas (`TILE_W` px around, length to scale, packed column first; texel density drops 4% per try until all fit). Each loop's UV runs around the tube and root to tip; caps sit on the side away from the head. It writes `strands.json` (tile, outward side, length, center per strand).

The two scripts below run on system Python with numpy, scipy and Pillow. Do not pass `-I`: scipy sits in the user site-packages.

4. Paint: `python tools/lockkit/paint_locks.py STOCK.glb D BUILD`. Writes `BUILD/locks-hd.png` and `paint.json`. Base color comes from stock's hair texture: it samples stock hair triangles (alpha 0.5 and up), then takes the inverse-distance mean of the 10 nearest along each strand's centerline, smoothed along the strand. A grade pulls hue toward the warm target (`TARGET_HUE` 73, `HUE_KEEP` 0.4) and sets chroma and lightness, with a knee so highlights do not wash out. Then it adds shading around the strand, fibers with dark gaps, a gentle wave, a darker root and a sheen band.
5. Assemble: `python tools/lockkit/assemble_locks.py STOCK.glb D BUILD OUT.glb`. The measured hair triangles leave the head mesh, and the strands become a new mesh `mesh2` with image `98_2`, placed after the head. Every other byte of STOCK stays. Writes `OUT.report.json`.
   - Separate mesh because Memoria reads one material per mesh and wires the blink by mesh index (the head is index 3). Merging the strands into the head would break both.
   - Weights: stock hair is rigid on one joint (Zidane: joint 8, weight 1.0). The script asserts that and gives every strand vertex the same joints and weights.
   - Push-out: strand vertices up to `PUSH_DEPTH` behind the face, ears or neck move `PUSH_GAP` in front of the nearest skin. Zidane: 761 of 18,635 moved, max 0.053, none left behind.
6. Check: `gaw report OUT.glb`, `gaw fbx OUT.glb --out F --mod-layout --keep-overlays --readback`, `gaw deform-check OUT.glb --ref STOCK.glb --out-dir C`. Review sheet: `run_blender.ps1 tools/lockkit/review_locks.py STOCK.glb D OUT.glb sheet.png` (unlit, textured, alpha cut 0.5; top row stock, bottom row new).

Zidane, build L (J geometry plus the atlas), 11-18: head mesh 547 tris, `mesh2` 25,330 tris. `gaw report` lists 2,442 dead triangles in `mesh2`; these are the end caps, which sample one texel by design. FBX read-back matches (0 px differ in 5 views); textures are 98_0, 98_1 and 98_2 (3 MB). Deform check passes: intersection 7.59 against stock's 10.11, weight errors 0. On the review sheet the hair takes the warm color and keeps stock's shape, but lock separation reads weaker than stock's dark grooves, and the bang tips are still blunt. Not tested in game yet.

Close-up review (`review_locks.py ... close`, four 720 px shots) showed L as round tubes ("fingers"), blunt ends and floating chips. Blade builds M to S (11-18) did not fix the look:
- Defaults are now blades (`SPLIT_W` 0.14, `THICK_RATIO` 0.12, `ALT_LIFT` 0.7, `SEAM_TIP_FLOOR` 0, `MIN_LEN` 0.1, `TRI_BUDGET` 40000). To rebuild J or L, pass the old values as `KEY=VALUE` arguments; `build.json` lists every value used. `paint_locks.py` and `assemble_locks.py` take the same `KEY=VALUE` overrides.
- Flat blades show geometry faults that tubes hid. Ring frames now keep the side axis from flipping. `unhook` trims curled ends, `split_jumps` (`JUMP_MAX`) cuts a strand where the u-line jumps to another card layer, and `split_kinks` (`KINK_DEG`) cuts at sharp bends. Blades bending over 45° dropped from 60 to 3.
- Still bad on S: the ear and nape layers render as a clutter of small blades at mixed angles, kink cuts leave a hole in the back, and the paint reads as smooth plastic. Blade paint projects stock's texel at each texel's 3D point (`exact_paint`, 99% exact hits), but upscaled 4x it loses stock's crisp grooves.
- Conclusion: tracing u-lines cannot recover stock's layered cards.

### Cut cards (current best, 11-19)

Instead of new strands, cut each stock hair card to its painted outline. Stock's surface, layer order and UVs carry over; only the alpha-tested cutout becomes real geometry with a smooth edge.

1. `python tools/lockkit/cut_cards.py STOCK.glb D BUILD`: first drops stock's doubled triangles (Zidane: 113 pairs with the same corners and UVs; the material is double-sided anyway). Then, for each hair triangle, it traces the 0.5 contour of stock's alpha (blurred `ALPHA_BLUR` 0.7 texels, `GRID` 2 cells per texel, linear crossings), clips it exactly to the triangle and maps it to 3D through barycentrics. Writes `cut-raw.glb` (Zidane: 1.04M tris, 7 s) and `locks-hd.png`. The texture is stock's, with every texel that is not solid on-hue hair refilled from the nearest one that is: cut-away and fringe texels (alpha under `FRINGE_A` 0.9) and stock's stray pink or green tip texels (more than `HUE_OUT` 35° off the hair hue; Zidane has 9). It is then regraded warm (`paint_locks.grade`), 4x Lanczos with an unsharp mask (`SHARPEN`), alpha solid so the material's cutoff cannot re-cut the edge. `GRADE=0` keeps stock colors. The graded stock-size color is also saved as `locks-hd-512.png`. For a 4096 texture: `UPSCALER=esrgan UPSCALE=8 ESRGAN_GRAIN=1.8 ESRGAN_GRAIN_LEN=10` (texkit, see `ship.md`). Real-ESRGAN alone smooths the strand lines into soft bands; the grain draws them back along the hair's own direction.
2. `run_blender.ps1 tools/lockkit/finish_cards.py BUILD [DEG]`: welds, limit-dissolves the flat interior grids (0.5°, UV delimit), triangulates. Writes `cut-flat.glb` (Zidane: 3,689 tris, 83 s).
3. `python tools/lockkit/cut_cards.py normals BUILD [THICK=0.04] [WIDTH_RATIO=0.6]`: copies normals back from `cut-raw.glb` (nearest raw vertex in position plus UV), gives each card thickness, and writes `locks-hd.glb`. `THICK=0` keeps flat cards.
   - A back sheet sits toward the head ("out" is away from the hair's center, per vertex off stock's normals), with side walls on the outline. The back reuses the front's UVs and normals, so it shades like stock's double-sided cards.
   - Thickness at each point is the smaller of `THICK` and `WIDTH_RATIO` times the lock's local half width. The half width is the largest distance-to-outline within `HW_R` 2 texels (`halfwidth.npy`, written by the cut step). Pointed tips thin out instead of ending in square stubs.
   - Wall UVs step inward from the outline by the wall's own height (along the distance gradient, `dist.npy`). A wall then shows the hair just inside the edge; without that, one edge texel stretches across it as streaks.
   - Polygon cuts thin to 0 (`END_SLOPE` 1, a 45 degree bevel). These are open edges whose midpoint sits `END_DIST` 1.5 texels or more inside the alpha outline, where stock's polygon edge cuts through solid hair rather than following a lock's edge. Zidane has 194 of them out of 1,596 open edges, carrying 85% of the open-edge length. Distance is measured only to cuts on the same card, and cut edges get no wall.
4. Assemble with `PUSH_DEPTH=0` (the geometry is stock's own surface), then check and review as above.
5. Crown cap: `python tools/lockkit/grade_cap.py OUT.glb STOCK_98_0.png HD_98_0.png BUILD CAP.png`, then `gaw swap OUT.glb --image 98_0 --png CAP.png --out NEW.glb`. The head mesh keeps hair painted on its scalp (the crown between the bangs, the band behind the ear), and the cards' grade leaves it olive. This gives those texels the cards' exact move (`cut.json` grade stats). The mask is found on stock-size paint: the head mesh's largest UV island, Lab hue over 62-76 and L under 66-54, regions of 300 texels or more (eyebrows, lash lines and the mouth drop out). Hue alone takes the yellow forehead skin, and lightness alone takes the shaded ear and jaw. Texels outside the mask keep their bytes; `CAP-cap.json` records the counts.

Zidane cut-a: `mesh2` 3,687 tris. FBX read-back 0 px differ; deform check passes (intersection 11.06 against stock's 10.11). `gaw report` lists 597 dead triangles on the head joint: slivers along the cut edge that cover under 0.01 texel², harmless. Close-ups: the stair-step cutout edges are gone and every layer sits where stock's does. Cut-a's color read pale peach: `paint_locks.py`'s default grade lifts the median L from 57 to 66, raises the shadows (5th percentile 30 to 38) and caps highlights near 81 at the knee.

Cut-b, the current default (`CUT_GRADE` in `cut_cards.py`): `TARGET_L` 60, `CONTRAST` 1.1, `KNEE_L` 80, `KNEE_SLOPE` 0.5, `TARGET_CHROMA` 58, `HI_KEEP` 0.7, and the new `HUE_RAMP` 4, which turns hue about 4° warmer-to-yellower per 10 L above the median so shadows run orange-brown and highlights gold. Hair texels on the stock mask: L 29 / 60 / 85 (5th, 50th, 95th percentile) against stock's 30 / 57 / 84; L spread 18.1 against 17.0; chroma 52 against 44; hue 73 against 89. Any `paint_locks.py` grade parameter can be passed to `cut_cards.py` as `KEY=VALUE`. Same geometry as cut-a; FBX read-back 0 px differ.

Cut-s (11-19, "make some improved 4k+ textures"): cut-p geometry with all three sheets at 4096. Body and face sheets (98_0, 98_1): texkit `METHOD=x4x4`, no grain. Hair (98_2): x4x4 plus stroke grain 1.8, length 10. Close-ups: eyes, buckles and edges are crisp with no pixel stairs or stipple; cloth and skin are smoother than stock; hair shows fine strands along its direction instead of cut-p's zigzag; a faint swirl remains at the crown parting. FBX read-back OK, deform check passes. `judge` against stock: mean FLIP over views 0.165 (cut-p 0.078). Every texel changed, and the hair carries most of it. Body texture review: `review_locks.py ... body` (face, chest, belt, boots). Cut-r is the same build with plain Real-ESRGAN hair (rejected: soft bands). Its crown cap kept stock's olive paint (fixed in cut-t). Not tested in game.

Cut-v, the current best (11-19, "Fix the seam"): cut-u with seam stitching in `strand_paint.py` (on by default, `STITCH_D` 28). A UV seam is an edge two hair triangles share on the model while their paint sits more than `SEAM_MIN` 6 px apart on the sheet. Zidane has 91 pairs, several crossing painted bangs. At each pair the smaller side takes the other side's strands continued across the edge. Each texel follows its own flow back to the edge and reads the other side's color there. A stroke noise along the flow decides which strands switch, so the two patterns interleave. Two attempts failed: a half-and-half cross-fade double-exposed into a soft blurred band, and a mirror across the edge turned angled strands into V-shaped zigzags. Without the inside-the-other-triangle check, samples also left a dark arc on the back. Compare shows identical meshes; FBX read-back 0 px. Open: one short faint stretch remains on the three-quarter view; the crown cap and tail have no strands. Not tested in game.

Cut-u (11-19, "make an actual nice new texture with ... really fine hair strands"): cut-t with 98_2 repainted by `python tools/texkit/strand_paint.py STOCK.glb MEASURE_DIR BUILD/locks-hd.png OUT.png`, then `gaw swap --image 98_2`. It draws about 80,000 strands, each one to two pixels wide, at 4096 (100 s, below-normal priority). The flow comes from stock's own paint strokes (a structure tensor taken only well inside the alpha, because stock's colors behind the cutout are junk and bent the flow). It adds the lock outline, so strands run into the tips. The base is the cut-s sheet blurred 6 px along the flow; 14 px smeared the dark lock gaps. Each strand has one lightness; the mean over the hair is zero, so the color stays cut-t's. Lightening moves channels toward 1 instead of multiplying, because multiplied light strands clip red and turn green-yellow. `FLOW_DEBUG=1` writes the flow as ticks on the stock sheet. Close-ups show separate strands on every card where cut-t was smooth; compare shows identical meshes; FBX read-back 0 px. Its seams were fixed in cut-v. The crown cap and tail on 98_0 have no strands yet. Not tested in game.

Cut-t (11-19, "Match crown cap"): cut-s plus `grade_cap.py` on 98_0. It changed 2.4% of the 4096 sheet's texels: the crown, the band behind the ear and the sideburn. Seen from the front, the olive patch between the bangs is now warm gold-brown like the cards, with no orange edge on the forehead skin. Meshes, skeleton, 98_1 and 98_2 are identical to cut-s (`compare`), so cut-s's deform pass holds. FBX read-back 0 px differ in 5 views. Open: the tail (another island of the head mesh) is still stock olive. Not tested in game.

Cut-p (11-19): cut-n plus polygon cuts thinned to 0 (`END_SLOPE` 1). This removed cut-n's square stubs and the light notched block at the front-left bangs, which now end in points like stock's. The side, back and crown views are unchanged. 9,470 tris (walls dropped on the cut edges). FBX read-back 0 px differ; deform check passes (intersection 9.39 against stock's 10.11). `END_SLOPE` 0.5 (cut-q) looked nearly the same. Cut-p has not been run in game yet.

Cut-n (11-19): `THICK` 0.04 with the width cap. Thickness runs 0.008 at the 5th percentile, 0.012 median, 0.04 at the most (about 6 texels). Same 9,840 tris. FBX read-back 0 px differ; deform check passes (intersection 9.08 against stock's 10.11). Dead triangles in `mesh2` fell from 4,374 to 1,246 now that walls have UV width. Seen from the front, the side and bang locks read as solid locks. A few square ends remain at the front-left bangs.
- Uniform 0.025 and 0.04 (builds j, k) looked worse than thin cards. Side locks seen edge-on showed their walls as square blocks streaked with one stretched edge texel. The width cap and wall UVs (builds l to n) fixed that.

Cut-i (thin, 11-18): `mesh2` 9,840 tris (3,324 front, the same on the back, 3,192 wall), card thickness 0.01 (about 1.5 texels). FBX read-back 0 px differ; deform check passes (intersection 9.27 against stock's 10.11). `gaw report` counts 4,374 dead triangles in `mesh2`: the walls by design (their UVs run along the edge with no width) plus edge slivers. Close-ups look nearly the same as flat cut-b at these angles; the thickness shows at grazing views and the silhouette.
- Do not thicken `cut-raw.glb` before `finish_cards.py`. Builds e to h tried that: the back sheet would not limit-dissolve (155k tris kept) and Blender ran 7 minutes. Thickening the finished front costs nothing.
- Builds e and f showed pink and green specks at the bang tips: wall strips stretched stock's fringe and stray tip texels. The texel refill above removed them.
Not tested in game.

### Shared strand field and forehead rim

Run `grade_cap.py` with `--strand-mask` to include small hair islands such as Zidane's tail, then pass the emitted mask, assembled GLB, and matching stock `locks.json` to the strand painter.

```text
python tools/texkit/strand_paint.py --cross-mesh CANDIDATE.glb --locks MEASURE/locks.json --cap-mask CAP-mask.png --seal-hairline --out PAINTED.glb
```

Both atlases sample the same directions and stroke pattern in 3D, with a soft fade at the edge of the scalp mask. Separate atlas charts can carry distinct strokes, while canonical cards reuse one pattern. The painter protects alpha, atlas regions sampled by other meshes, and Zidane's three blink boxes.

`--seal-hairline` snaps card rim vertices to the forehead curve within `--seal-max-gap` and skips moves that would fold or collapse a face. Use Python with NumPy, Pillow, and SciPy. The `.strands.json` report counts changed texels and rim moves.

## shells

`gaw shells file.glb` lists each connected piece of every mesh: closed or open, thickness, bones, nearest piece, and LOOSE or LOOSE CARD status. Run it after any geometry edit. A new LOOSE piece is a floating part.

## belt strap

1. `strap-rebuild file.glb --out new.glb` replaces the flat strap card with a solid strap tucked under the waistband. Give the exit by the user's marked edge (`--exit-edge`, `--exit-curve`, `--exit-down`); with no flag it uses the waist paint.
2. `strap-check new.glb --out-dir DIR [--reference ref.glb]` draws close-ups (front, sides, 3/4, underside) at rest and in clips, with intersections, cracks and open edges named by triangle. `--reference` also checks the protected part of a reference strap.
3. `strap-sweep before.glb after.glb --out-dir DIR` draws the strap through each clip. Count flagged poses; look at the sheets.

A request that marks a strap edge gives you the exit position directly (`references/mark-and-fix.md`).

## Thin lines and seams in paint

- `line-repaint file.glb --out new.glb --uv u0,v0,u1,v1 --pad 8` repaints thin dark horizontal lines in one UV box from the texels above and below. Only that image changes. A line that comes from an island ending over a dark gutter needs `--pad` so filtering at the island edge stops showing the gutter.
- `boundary-check` labels each thin line or speck in the views (uv seam, clothing edge, intentional overlap, accidental paint mark, silhouette) and renders under texel, smooth and gameplay-distance filtering. Run it before deciding a line is a bug. `--probe x,y` prints the triangle, UV and texel under a screen pixel of the first view, which is how you find the UV box for a fix.
- Read the labels with their limits. Same-paint strokes under 12 pixels count as grain, long dark strokes as painted creases (overlap), and light strokes that are a lighter shade of the paint beside them as painted highlights. A different material painted in (a spill), and its soft edge, always stays a mark. The tuning flags are in `gaw help`.
- `paint-fix --op marks|edge|seams|pad` edits paint while keeping intentional overlaps and clothing edges, and writes a before/after/changed sheet. It refuses to write when a protected texel changed or nothing changed. Protect hand-picked texels with keep boxes; fix a speck the finder misses (one joined to a hem by a thin neck) with a hand-marked box.
- A dotted light or tan line along a UV seam usually means the island's paint stops one or two texels short of the triangle edge, so the edge texels show gutter or stray color. Use `--op pad` with `--reclaim 2` on each island side of the seam, one box per island, then check the view again. A seam can run across several islands: probe along the line and cover each one.
