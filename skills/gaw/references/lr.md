# lrview: Lightning Returns capture viewer

`gaw lrview MODEL.glb --set NAME=DIR ... [options]` opens a GLB with one node and mesh per draw call. Each
material has no image; `extras.lr_tex_hash` (and `lr_tex_hash_1..3` for other samplers) names the texture.
Images come from folders of `<hash>.dds` (or `.png`) files, one folder per texture set. Nothing is written
except the `--screenshot` PNG. Source: `crates/zidane-inspector/src/lrview.rs` (own GLB reader, DDS decoder,
CPU rasterizer and window; it does not use the FF9 `Model`).

## Sets

- `--set NAME=DIR` defines a set, repeatable; the first one shows first. `--set NAME` (no `=`) picks the set
  to show. `--sets-file F` reads JSON (`{"name": "dir"}` or `[{"name","dir"}]`) or lines `name=dir`.
- A hash missing from the chosen set falls back to the stock folder: `--stock DIR`, else the set named
  `stock`, else env `GAW_LR_STOCK`. The UI shows coverage "n/m textures" (n found in this set, m distinct
  hashes in the model), plus how many came from stock and how many are missing anywhere (magenta).
- Decoded images are cached across set switches under `--cache-mb` (default 3000, oldest use dropped first).
- DDS: BC1, BC2, BC3, BC4, BC5, BC7 (legacy FourCC or DX10 header), uncompressed RGBA/BGRA and masked
  16/24/32-bit. Only mip 0 is read; a mip chain is built for drawing.

## Window

Tab / Shift+Tab or 1-9 switch set. `[` `]` (or `,` `.`) step through draws; click picks one; I isolates the
picked draw (others hidden, camera reframes); Esc shows all; F frames what is shown. T alpha test (off by
default, since many LR alpha channels are not coverage), V flips V, sampler buttons pick which hash to
draw. W places each draw, B applies the bbox, S skins, X reads c0-c3 as columns (wrong, kept to compare). The chain
matches the vertex shader (verified against vs_12_11 and a real capture, the static scene and the skinned
characters both assemble): p = raw * ModelBBoxScale (c169) + ModelBBoxOffSet (c170); on isSkining draws
p = sum w_k * J[idx_k] * (p,1) with J = 3 rows of float4 from jointMatrices (c21 + 3 * idx); world = (p,1) * rows
c0..c3 (row vector times matrix, translation in c3). Character shaders name no worldMatrix in their constant
table, so c0-c3 of vs_c is used for any draw that has a bbox. All three are on by default (`--raw` starts with the
stored positions); draws with no world and no bbox are screen-space (pixel coordinates) and hidden while placing.
Captures need _LR_JOINTS/_LR_WEIGHTS (LR joint indices are TEXCOORD7, weights TEXCOORD6). Drag turns, right or middle drag pans, scroll zooms.
Title bar and overlay show the set and coverage; the side panel shows the picked draw's hashes, the file
size and format each came from.

## Command line

- `gaw lrview m.glb --list --set a=DIR --set b=DIR`: draws, hashes, per-set coverage; no window.
- `gaw lrview m.glb --set a=DIR --set b=DIR --screenshot out_{set}.png --size 1024`: offscreen CPU render,
  no window or GPU; `{set}` writes one file per set. With `--set NAME` it saves only that set.
- View options: `--draw N` (node `draw` number, then list position) or `--hash H` to pick a draw,
  `--isolate`, `--sampler 0..3`, `--yaw DEG`, `--pitch DEG`, `--alpha-test`, `--flip-v`, `--raw`, `--no-place`, `--no-bbox`,
  `--no-skin`, `--transpose`, `--focus X,Y,Z,R` (only draws placed within R of a point), `--hide N,N`, `--only-skinned`,
  `--require-hash H`.
- `gaw lrview --decode-dds IN.dds --out OUT.png` checks the decoder on one file.

Keep game textures, models and screenshots out of this repo.
