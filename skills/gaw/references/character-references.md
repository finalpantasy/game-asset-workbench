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


## Assemble a Blender scene

![GAW build dialog with four layers in the generated fixture](../../../docs/screenshots/character-scene.png)

In **References → Build Blender scene**, choose the exported references folder and a rigged body GLB. Optional face, hair, and armor GLBs need to be positioned in the body's rest coordinates.

- **Skinned part** with the same rest rig and an empty bone field
- **Unskinned part** with the name of the body bone that carries it

The scene opens in front orthographic view with the reference planes packed and each supplied layer in its own collection. A shared parent scales the rest body uniformly to the marked height and centers its bounds on the ground. Use the report to find width and depth differences at the marked heights.

```powershell
gaw character-scene --references refs --body body.glb --hair hair.glb --hair-bone Head --out-dir scene
```

For MCP, call `gaw_character_scene` with `references`, `body`, and `output`, plus paths for any parts and `*_bone` fields for rigid bindings. Point GAW to your local Blender executable in the dialog or with `--blender` at launch.

## Review character layers

In **References → Review Blender layers**, choose a saved Blender scene with one armature, a `Body` collection, and at least one `Face`, `Hair`, or `Armor` collection. Leave the action blank for a rest review, or choose an action from the list populated by the first review.

```powershell
gaw character-layer-check scene/character.blend --clip "Run" --samples 9 --out-dir run-review
```

`layer-check.json` records findings per pose and layer. `crossings.png` shows front and side projections of the pose with the most new crossings. A crossing is a triangle pair. Silhouette overlap, tangent contact, or containment without a surface intersection can produce zero crossings. Review intended overlaps, and sample more frames when an intersection occurs between poses. When evaluated topology changes, the report marks that pose's affected pairs as unclassified.
