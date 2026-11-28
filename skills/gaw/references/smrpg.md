# Super Mario RPG

Use the importer under `tools/smrpg` to build a catalog from your own Switch extraction and the Recomp texture manifest. The first profile covers the opening room plus sample characters and items. Model previews use static geometry, embedded base-color maps, and original UVs. Normal, data, and lighting sheets stay separate.

Open the catalog with `gaw smrpg`. Search by name or asset ID. Use the category filter to narrow the results and drag to orbit the model. Choose a model image in the Texture panel, replace or upscale it, then save under a new name and select the variant in the top bar. Originals are read-only. Each model edit checks that only the selected image changed.

The same command can run as a stdio MCP server. It lists and inspects assets, returns PNG previews, selects variants in an open window, replaces a texture from the catalog inbox, and upscales textures. Image indices come from the inspect tool. MCP replacements use paths relative to the catalog inbox. The server writes variants into the catalog, with a new name for each result.

Models without embedded images can still be inspected and previewed. Texture edits require an embedded PNG or a standalone PNG asset.

Lanczos is built in. Enable PBRify V4 by setting GAW_PBRIFY_PYTHON, GAW_PBRIFY_RUNNER, and GAW_PBRIFY_MODEL to the appropriate local files before launching the viewer or server. The runner in tools/smrpg is the reference implementation. For normal, mask, and lighting textures, use the channel-wise resize. See gaw help for the viewer and server invocation.

For batch material sets, use `tools/smrpg/material_pass.py`. It builds paired maps, registers GAW variants, and saves reusable recipes in the catalog. The joint trace command rebuilds recessed bevels from the stock normal map. See [Faithful Super Mario RPG materials](../../../tools/smrpg/MATERIALS.md).
