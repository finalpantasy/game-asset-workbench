# Scene Patch

In **Scene Patch**, load the source and replacement PNGs, set the patch's top-left X and Y, and import a grayscale mask or paint one in **Mask**. White applies the patch, gray blends it, and black holds the source. Compare **Before**, **Replacement**, and **Result**, and switch mattes to inspect transparent edges.

Strength runs from the patch's original color at 0 to a median CIE Lab chroma match at 1, sampled from opaque pixels where the mask has at least half coverage. For a new object or different lighting, set matching material rectangles with **Choose color samples** using X, Y, width, and height in each image. The sRGB calculation preserves lightness where the corrected color fits the gamut.

Export to a new folder for the verified `scene.png`, the editable patch-size `mask.png`, and `scene-patch.json` with settings and readback results for bit depth, alpha, ICC profile, and unmasked pixels.

```sh
gaw scene-patch scene.png replacement.png --at 160,84 --mask selection.png --out-dir review-01
```

`gaw_scene_patch` runs the same operation over MCP. [MCP example](../../../docs/mcp.md#scene-patch)
