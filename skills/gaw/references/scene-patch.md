# Scene Patch

In **Scene Patch**, load the source and replacement PNGs, set the patch's top-left X and Y, and import a grayscale mask or paint one in **Mask**. White applies the patch, gray blends it, and black holds the source. Compare **Before**, **Replacement**, and **Result**, and switch mattes to inspect transparent edges.

| Control | Effect |
|---|---|
| **Set size** or `--fit W,H` | Exact placed width and height with premultiplied alpha in linear light, accepting a mask at placed size or scene size |
| **Defringe radius** or `--defringe 0..64` | RGB from the nearest fully opaque pixel through connected partial alpha, within the specified radius in replacement pixels, or original colors at 0 |

The desktop resizes its current mask when you set a placed size. Strength runs from the patch's original color at 0 to a median CIE Lab chroma match at 1, sampled from opaque pixels where the mask has at least half coverage. For a new object or different lighting, enter matching material rectangles in **Choose color samples** as X, Y, width, and height in the input images, with lightness preserved where the sRGB correction fits the gamut.

Export to a new folder for the verified `scene.png`, the editable patch-size `mask.png`, and `scene-patch.json` with settings and readback results for bit depth, alpha, ICC profile, and unmasked pixels.

```sh
gaw scene-patch scene.png replacement.png --at 160,84 --fit 240,128 --defringe 3 --mask selection.png --out-dir review-01
```

`gaw_scene_patch` runs the same operation over MCP. [MCP example](../../../docs/mcp.md#scene-patch)
