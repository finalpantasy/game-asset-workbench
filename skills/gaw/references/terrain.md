# Terrain: `gaw terrain`

Open **Terrain** in the desktop window and select either file in a heightfield pair. The page shows a hillshade, an artifact overlay, and the results of the default terrain checks. To open a field directly, run `gaw view field.hf.json --page terrain`.

`gaw terrain` works on heightfields: erode them, find the tells of procedural generation, cut sections, and draw plan views. It runs on one core and is deterministic. The same input and seed give the same bytes. It needs no paid tool. Flags and defaults are in `gaw help` (find `gaw terrain`); this page says when to use each command and in what order.

The MCP server exposes all six terrain commands with project-relative input paths. [Terrain MCP usage](../../../docs/mcp.md#terrain)

## Format

- `NAME.hf.json`: `{"nx", "nz", "cell", "originX", "originZ", "seaLevel"}`. `seaLevel` is optional. Cell (i, j) sits at world (originX + i * cell, originZ + j * cell).
- `NAME.f32`: little-endian float32 heights in meters, row-major: `nz` rows of `nx` columns.
- A mask is `NAME-mask.f32` (with its own `.hf.json`, or bare on the input's grid), values 0 to 1. A grayscale PNG mask also works: black is 0, white is 1.
- Every command also reads a 16-bit grayscale PNG when given `--min`, `--max` and `--cell` (and `--origin`, `--sea` if needed). `gaw terrain convert` goes either way between the two formats.
- `--sea` overrides the header's sea level on any command.
- Every terrain picture is north-up: larger z is at the top and x grows to the right. `shade`, `erode-review.png` and `artifacts-overlay.png` carry a north arrow and a scale bar. Reports give world meters, not pixels.

## Commands

| Command | Use it to | Writes |
|---|---|---|
| `gaw terrain shade IN --out NEW.png` | See a field: hillshade, contours, coastline, plus an optional mask or second map (flow, change) | one PNG |
| `gaw terrain artifacts IN --out-dir NEW` | Gate a field for procedural tells: periodic bumps or ripples, long straight ridges or gullies, a coast whose beach and shallows bands keep one width, relief made at one size or noise that was never smoothed | `artifacts-report.json`, `artifacts-overlay.png`; exit 1 on FAIL |
| `gaw terrain erode IN --out-dir NEW [--mask M]` | Carve drainage: droplet (hydraulic) erosion, then talus slumping. The mask keeps placed features (greens, tees, paths) untouched where it is 0 | eroded, deposition, change and flow fields, `erode-review.png`, `erode-report.json` |
| `gaw terrain section IN --line "x1,z1;x2,z2" --out-dir NEW` | Check a landform by numbers: a crowned ridge, a swale, a valley floor, a grade | `section.json`, `section.png` |
| `gaw terrain synth --kind K --out-dir NEW` | Make a test field: an island, noise, a cone, or a field with a known tell (`bumps`, `trench`, `ring`, `ridged`) to see each check fire | a field and its shade PNG |
| `gaw terrain convert IN --out OUT` | Move between `.hf.json` + `.f32` and 16-bit PNG | the converted file |

## Order

1. `shade` the input and look at it.
2. `artifacts` on the input. Read which check failed and where the overlay marks it.
3. `erode` with a mask over the parts that must not move. Read `erode-report.json`: `max_change_where_mask0_m` must be 0, and the command exits with an error if a mask-0 cell changed. Open `erode-review.png`: before, after, change (red cut, blue fill) and flow.
4. `artifacts` again on `eroded.hf.json`, then `section` across the features that matter (a fairway crown, a creek swale) and read the crown height and shape calls.
5. `shade --overlay flow.hf.json --overlay-mode log` shows where creeks and beaches would form.

## Reading the results

- Periodic strength runs from 0 to 1, where 1 is a perfect repeat. Multi-scale noise and eroded land score about 0.2 to 0.4; a bump grid scores 1. The report gives the repeat distance and direction of the strongest window.
- Straight runs are measured at two scales. Each run counts only where the line is a valley floor or a crest across its own direction. The broad scale needs a run three times longer to fail.
- The coast check needs a sea level. A segment is a square of the segment length. Each band has a coefficient of variation per segment, and the coast fails when half the segments (by default) are too even in either band.
- The scale check sums the height spectrum in half-octave bands, averaged over at least 3 x 3 overlapping tiles (up to 256 cells; fields under 128 cells, or under 0.1 m RMS relief after removing the slope, are skipped). Peak ratio is a band's energy against the bands one octave either side: a pure power law gives 1, and the check fails at 2. Spectral slope is how fast relief falls toward fine scales: it fails under 2.5.
- Measured on 18 real 512 x 512 elevation tiles at 17 to 36 m cells (Alps, Rockies, Andes, Himalaya, Tibet, Southern Alps, Torres del Paine, Licancabur, Grand Canyon, Appalachians, Scotland, Iceland, Hawaii, Badlands, Loess Plateau, Kansas plains, Namib dunes): peak ratio 1.07 to 1.87 and slope 2.9 to 5.9 on all but the dunes. Single- and few-octave ridged noise: slope 0.4 to 2.2, or a peak of 2.0 to 3.1. Multi-octave ridged noise with octaves exactly 2x apart can slip under both (2 of 9 test fields did).
- Real dune fields have one spacing (Namib: 2.3x at 1.3 km) and fail the peak. For dunes, sand ripples or terraced fields, raise `--scale-peak-max` in the calling script and say why.
- `flow` is upslope cells (multiple flow directions), so multiply it by cell squared for area. It is a guide for creeks, not a river model.
- Feather a mask over a few cells. A hard edge from 0 to 1 leaves a visible step where eroded ground meets the kept ground.
- Droplets that reach the sea drop their load at the shore, so long runs can build a smooth apron of even width around the coast. On a 614 x 621 test island the default run turned a passing coast into a failing one (beach CV 0.33 down to 0.15). Run `artifacts` after every erosion, not only before.
- Erosion fills closed basins with sediment. A noisy input with many pits comes back with flat basin floors, and the change panel shows them in blue. Smooth the input or mask those places if that is not wanted.

## Limits

- Thresholds were set on synthetic fields: noise, an island, a cone and the three tell fields. Check them against a real field you trust before using `artifacts` as a hard gate. Then set the flags in the calling script rather than relying on the defaults.
- `erode` spawns one droplet per cell by default; droplets that start below sea level are skipped and counted. On a 614 x 621 grid at 4 m a default run takes a few seconds.
