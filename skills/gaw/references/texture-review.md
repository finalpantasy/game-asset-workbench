# Texture review

The UV audit traces localized smearing. Matching camera passes register the same surface across model revisions so you can compare texture detail at the distances players see.

## Find bad UVs

```text
gaw lens uv asset.glb --atlas hide.png --out-dir uv-audit
gaw lens uv asset.glb --atlas hide.png --probe 241,380
```

Reports flag zero-area UV triangles, folds, stretch, shared texels, tight island gaps, and uneven texel density. `--probe` looks up an atlas pixel and returns its triangle, island, and surface position. Pixel coordinates use the top left of the atlas. If you set `--res`, use coordinates in that audit's pixel grid.

Mirrored islands often share paint on purpose. Inspect the exact triangles and the model before changing the layout.

## Capture a view

```text
gaw shot asset.glb --out-dir close --size 768,640 --yaw 145 --pitch 10 --target 0,1,0 --ortho-scale 2 --passes albedo,depth,id,uv,position
```

Reuse the same camera, target, size, and scale for each version. `--ortho-scale` sets the full vertical extent in model units. Yaw zero looks toward the target from +Z in glTF's Y-up axes. `--part` focuses the capture on a named primitive. Add `--clip` and `--time` to capture a pose.

| File | Data on the shared pixel grid |
| --- | --- |
| `albedo.png` | Unlit preview color with a transparent background |
| `depth.npy` | Float32 camera depth in model units, with infinity on the background |
| `uv.npy` | Float32 UV0 coordinates before sampler wrapping, with NaN on the background |
| `position.npy` | Float32 world positions in glTF axes, with NaN on the background |
| `id.npy`, `id.json` | One-based visible instance IDs and their primitive and image bindings, with zero on the background |
| `triangle.npy` | Global triangle indices, with -1 on the background |
| `camera.json` | Capture camera, frame size, pose, and requested passes |

The native renderer reads embedded PNG and JPEG textures and shows the Workbench's unlit UV0 preview with a cutout threshold. Runtime materials and lighting need in-game captures.

## Review the texture at distance

```text
gaw distance review distance-captures.json --out distance-review
```

Supply PNG pairs with matching cameras and framing. Each pair records its distance, angle, region bounds, and screen pixels per source texel. Choose `measured_capture` for game frames with matching replay evidence. For headless renders or mip simulations, choose `offline_simulation` and record how you made the images.

The report locates detail loss and high-frequency noise. Consecutive registered frames also support shimmer checks. See both evidence formats in the [synthetic sample manifests](https://github.com/finalpantasy/game-asset-workbench/blob/main/tools/texture_review/test_scene_distance.py).

The UV audit uses NumPy, Pillow, SciPy, and OpenCV. The distance review needs NumPy and Pillow. Install the full set from the release folder with `python -m pip install -r tools/lens/requirements.txt`. Both commands accept `--python PATH` to select a Python environment.
