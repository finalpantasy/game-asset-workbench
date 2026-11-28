# Scene Patch

In **Scene Patch**, load the source and replacement PNGs, set the patch's top-left X and Y, and import a grayscale mask or paint one in **Mask**. White applies the patch, gray blends it, and black holds the source. Compare **Before**, **Replacement**, and **Result**, and switch mattes to inspect transparent edges.

| Control | Effect |
|---|---|
| **Set size** or `--fit W,H` | Exact placed width and height with premultiplied alpha in linear light, accepting a mask at placed size or scene size |
| **Defringe radius** or `--defringe 0..64` | RGB from the nearest fully opaque pixel through connected partial alpha, within the specified radius in replacement pixels, or original colors at 0 |
| **Purple reduction** or `--purple-strength 0..1` | Optional local correction where the result shifts toward purple against the source at the same coordinates |

The desktop resizes its current mask when you set a placed size. Strength runs from the patch's original color at 0 to a median CIE Lab chroma match at 1, sampled from opaque pixels where the mask has at least half coverage. For a new object or different lighting, enter matching material rectangles in **Choose color samples** as X, Y, width, and height in the input images, with lightness preserved where the sRGB correction fits the gamut.

After previewing, open **Purple drift** to see remaining pink or purple shifts in orange. The counts compare the fitted blend before color matching with the final result. Feathered counts show the subset at partial mask weight or replacement alpha. Purple reduction works on the visible blended color and retains its lightness within the sRGB gamut. Keep reduction at 0 when adding deliberately purple paint. Registration matters because the check compares the same coordinates in both images.

Export to a new folder for `scene.png`, the editable `mask.png`, and `scene-patch.json` with settings and readback results. `purple-drift.png` maps remaining hotspots in placed patch coordinates. The report gives their bounding rectangle in full-scene coordinates.

```sh
gaw scene-patch scene.png replacement.png --at 160,84 --fit 240,128 --defringe 3 --mask selection.png --out-dir review-01
```

`gaw_scene_patch` runs the same operation over MCP. [MCP example](../../../docs/mcp.md#scene-patch)

## Paint and Clone

After **Preview patch**, open **Paint or clone touchups**. Choose **Paint** for a color stroke or **Clone** and Alt-click nearby grain or shading to sample it. **Patch drift** shows the cast before brushwork, and **Mask** shows brush coverage. The placed mask and replacement alpha limit stroke strength. The clone source can be anywhere on the scene.

Use **Export scene** to save the finished scene and a replayable `strokes.json`. The report measures residual drift and counts the pixels changed by brushwork. Use the full scene's dimensions and coordinates in the recipe, and replay it with the same placement and color settings.

```sh
gaw scene-patch scene.png replacement.png --at 160,84 --fit 240,128 --defringe 3 --mask selection.png --strokes strokes.json --out-dir review-02
```
