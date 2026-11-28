# Texture Paint

In **Texture Paint**, open the source PNG atlas and its editable grayscale mask, then open a recipe or draw strokes on **Painted**. Black locks the source, white allows the full brush opacity, and gray reduces it. Use **Original** and **Mask** to inspect the inputs at the same scale.

![Texture Paint showing a masked edit on a generated crate atlas](../../../docs/screenshots/texture-paint.png)

Use **Paint** for color. To copy local detail with **Clone**, Alt-click the source and draw the destination stroke to record the offset in atlas pixels. Undo and Redo step through strokes.

Export to a new folder for `painted.png`, `mask.png`, `strokes.json`, and `texture-paint.json`. Check the report. It verifies the PNG bit depth, ICC profile, alpha, and locked pixels.

To replay the work, load the original atlas with the exported recipe and mask. To start a second pass, open the verified `painted.png` as the new source and reuse the mask, keeping each recipe with the atlas it was authored against.

```powershell
gaw textures paint atlas.png strokes.json --mask edit-mask.png --out-dir atlas-review
gaw swap model.glb --image-index 0 --png atlas-review/painted.png --out edited.glb
```

MCP clients can call `gaw_texture_paint` to replay, `gaw_swap_texture` to save a model copy, and `gaw_texture_usage` to see which mesh primitives share an atlas before editing.

## Make a mask from a GLB

In **Texture Paint → UV mask from GLB**, select an embedded PNG atlas and a mesh. Choose a single primitive if you want to paint a smaller area. **Export and load mask** takes you to **UV coverage**. Teal texels are paintable. Orange marks shared coverage, and yellow marks texels locked for base-level filtering.

[UV coverage on a GLB with deliberately overlapping UVs](../../../docs/screenshots/texture-uv-mask.png)

```powershell
gaw textures uv-mask model.glb --image-index 0 --mesh-index 2 --primitive-index 0 --out-dir face-mask
```

Use the indices from `gaw textures model.glb --usage --json`. The export includes the original `atlas.png`, the editable `mask.png`, the `coverage.png` overlay, and `uv-mask.json` with the mesh, primitive, and material uses that overlap the selection. Switch to **Painted** to edit with the mask already loaded.

Coverage follows the base-color UVs of the selected surfaces, including texture transforms and sampler wrapping. Other surfaces and material slots that use the image can lock pixels, including in material variants. Multiple instances of the selected mesh share its edit. Mipmaps can mix areas beyond the base-level filter guard, so review the result at gameplay distance.

## Stroke recipe

Coordinates start from the top-left edge, with the first pixel centered at `[0.5, 0.5]`. Match the atlas dimensions. One point makes a dab. Multiple points form a continuous path whose coverage stays consistent even if the path crosses itself.

```json
{
  "schema_version": 1,
  "size": [256, 256],
  "strokes": [
    {
      "points": [[20.5, 30.5], [40.5, 32.5]],
      "radius": 3.5,
      "opacity": 0.75,
      "brush": {"mode": "paint", "color": [142, 92, 61]}
    },
    {
      "points": [[126.5, 80.5], [128.5, 92.5]],
      "radius": 5,
      "opacity": 0.8,
      "brush": {"mode": "clone", "offset": [-14, 8]}
    }
  ]
}
```

Clone adds the offset to each destination texel and samples that location as it looked at the start of the stroke, so earlier strokes are visible to Clone and changes from the current stroke cannot feed back into it. Sources outside the image or with zero alpha are skipped. Both brushes preserve destination alpha and the hidden color of fully transparent texels.
