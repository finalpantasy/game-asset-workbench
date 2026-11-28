# Scene Patch

Open **Scene Patch** to put a replacement PNG into a background or canvas. Load the source and replacement, set the replacement's top-left X and Y, then import a grayscale mask or paint one in **Mask**. White applies the patch, gray blends it, and black holds the source. **Before**, **Replacement**, and **Result** show the three stages. Switch between light and dark mattes to inspect transparent edges.

Preview with the default strength of 1 to match the patch's median CIE Lab chroma to the source. Automatic matching samples opaque pixels where the mask has at least half coverage. Use **Choose color samples** to set matching material rectangles when the repaint changes the object or lighting. Enter X, Y, width, and height in the coordinates of each image. A strength of 0 applies the patch's original color. Color matching uses sRGB and retains the patch's lightness where the corrected color fits the gamut.

Export to a new folder. It contains `scene.png`, the editable patch-size `mask.png`, and `scene-patch.json` with placement, color settings, and the readback result. The export retains the source's 8-bit or 16-bit precision, alpha, ICC profile when present, and unmasked pixel values. The source and replacement stay available as inputs for another pass.

```sh
gaw scene-patch scene.png replacement.png --at 160,84 --mask selection.png --out-dir review-01
```

`gaw_scene_patch` runs the same operation over MCP. [MCP example](../../../docs/mcp.md#scene-patch)
