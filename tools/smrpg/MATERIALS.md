# Faithful Super Mario RPG materials in GAW

Start with the stock model, UVs, and texture maps from the same game extraction. Inventory the atlases used by the target scene. Decide each map's role before processing it. The scene's candidate list and graphics log tell you which map IDs are packed and which ones the game uploaded.

## Material rules

- **Stone and masonry.** Keep the original tile outlines, bevels, and color. Use stock-aligned PBRify V4 and authored surface detail inside the UV charts. Keep grain away from the seams. When joints need deeper cuts, trace their centers from the paired normals and build a continuous recess. Let the normal map provide the edge shading.
- **Textiles.** Preserve the emblem, border, weave direction, and transparency. Add low-contrast fibers inside the original color areas. Keep emission and material masks registered to the artwork.
- **Metal and characters.** Work inside the UV islands. Preserve engraving, finish masks, highlights, faces, and emblems. Give metal a restrained local finish. Apply character detail to the garment regions.
- **Normal, mask, light, and effect maps.** Resize the packed channels independently. The packed normals use alpha for X and green for Y. Alpha in an effect atlas controls coverage, so keep each frame in its original position and preserve gradients. Preserve aspect ratio and write every mip down to 1 × 1.

For walls with sharp source chips and pits, use the masonry-crisp color and crisp normal profiles together. Compare the reprojected stock normal and the new normal at the same scale. The detail guard protects mortar edges from added surface grain while the crisp profile retains their signed slopes.

Inspect a matched native capture at 100% before choosing a variant. Check lit and shaded faces and compare the textures separately. Judge a motion atlas across the replay. Keep the stock and prior variants available.

## Commands

Use Python with Pillow, NumPy, and OpenCV. Run from the GAW workbench directory.

~~~powershell
py -3.14 tools/smrpg/material_pass.py build RECIPE.json NEW_OUTPUT
py -3.14 tools/smrpg/material_pass.py register RECIPE.json NEW_OUTPUT CATALOG/catalog.json
py -3.14 tools/smrpg/joint_relief.py TRACE_RECIPE.json NEW_JOINT_OUTPUT
~~~

Build writes texture PNGs, packed RGBA mip chains, and a receipt with map IDs and dimensions. Register saves the named texture and model variants to the catalog and stores the exact recipe under its recipes directory. Replacing embedded PNGs preserves the model's original geometry and UV buffers. A model's desktop preview uses base color. Inspect the paired maps as texture assets, or use the game with the complete fixture to judge the lighting.

A material recipe lists each map's stock input, role, and optional UV mask, PBRify input, and registered detail. Paths resolve from the recipe directory. An accepted map can be carried forward byte for byte. Four-chart layouts use one source per chart in top-left, top-right, bottom-left, bottom-right order. A normal recipe can use aligned authored relief with a reference and a bounded gain. Set relief interpretation to height for a grayscale height field. An unchanged pixel matches the reference value. A darker pixel recesses the face. Use a neutral reference image for discrete cuts.

Slate that repeats across nearby floor tiles benefits from matched color and normal pairs per material alias. Use the same registered source and chart order for both maps. Fade the new slate before the existing bevel and use a UV mask to protect adjacent atlas islands. The slate-stone recipe uses ImageGen and PBRify V4 to prepare the surface samples. Its private replay checks each pair against the graphics log.

The weathering option applies to an existing color or normal atlas. Supply its PNG as the base and one mask for the atlas or four masks in chart order. Red carries cavity depth. Green limits restoration of darker stock marks. Blue carries the broader damp discoloration. Use the same masks for the color and normal pair so the visible dark pit lines up with the recess. The weathered-paving recipe includes the stock traces used for the Castle floor.

A joint trace recipe lists stock-space chart bounds, the first horizontal course and pitch, and the staggered vertical-joint seeds. Supply the stock packed normal, the 4× color and normal maps, a lower-grain color reference, and UV coverage and component labels. The saved opening-room recipe includes the four pillar charts. Rebuild those maps with the joint command and compare them with the accepted variant before applying the approach to another material.
