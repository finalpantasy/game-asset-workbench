# Character references

Use matching poses. In **References**, load front and side orthographic PNGs, then mark the crown and the point where the centerline meets the ground in both images.

Set the model's height. Mark both silhouette edges at the same height in each view, adding sections wherever a part needs its own width and depth, such as a helmet, shoulder plate, or boot. Select **Preview alignment** to see where the views disagree.


![Reference editor measuring a generated armor study](../../../docs/screenshots/character-references.png)

## CLI and MCP

Run `gaw character-references front.png side.png --landmarks landmarks.json --out-dir NEW`. MCP clients can call `gaw_character_references` with `front`, `side`, `landmarks`, and `output` paths relative to the project. Measurements and images are saved even if a section exceeds tolerance.

The UI exports editable landmarks. Points are `[x, y]` in source pixels, from the top left. Set `height` in model units and `tolerance_percent` as a percentage of that height.

```json
{
  "height": 1.8,
  "tolerance_percent": 2,
  "front": {"crown": [110, 30], "ground": [110, 440]},
  "side": {"crown": [90, 40], "ground": [90, 480]},
  "sections": [
    {"name": "Shoulders", "front": [[52, 132], [168, 132]],
     "side": [[62, 150], [116, 150]]}
  ]
}
```

## Use the outputs

- `aligned-front.png` and `aligned-side.png` share a 768-pixel square canvas, an origin, and `pixels_per_unit`. For Blender reference planes, map the front to X/Z and the side to Y/Z. Horizontal coordinates increase to the right and Z increases upward.
- `reference-sheet.png` draws the center and height guides and labels the marked sections. Orange section guides indicate a disagreement.
- `reference-report.json` records each section's width, depth, X and Y bounds, and Z in each image. The height difference and edge offsets use model units. `aligned` is true when all measured offsets fit the tolerance.
- `landmarks.json` stores the editable points. Reload it with the original PNGs.
