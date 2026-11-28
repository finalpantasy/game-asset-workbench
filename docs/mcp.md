# Use GAW from an MCP client

Choose an existing project folder. Use Python 3.12 or later. The Windows download includes the server, GAW, and the helper scripts, so you only need to pass `--gaw` when the executable is elsewhere, as it is when you build from a source checkout.

```sh
python tools/gaw_mcp.py --root path/to/project --gaw path/to/gaw.exe
```

Use absolute launch paths in an MCP client. For example, Codex can register the server with `codex mcp add gaw -- python /path/to/GAW/tools/gaw_mcp.py --root /path/to/project --gaw /path/to/GAW/gaw.exe`.

Use project-relative paths. After painting a copy of a Mark & Fix sheet, call `gaw_texture_mask_check` with the before and after PNGs and the exported mask.

```json
{
  "before": "paint/original.png",
  "after": "paint/painted.png",
  "mask": "requests/my-edit/mask-body.png",
  "require_change": true
}
```

`tools/list` reports the available tools. It includes texture usage, extraction, masked paint review, swapping, GLB comparison, model reports, UVs, sprites, deformation, FFIX reference lookup, audio review, and Blender facial fitting. The SMRPG catalog has its own MCP server. [SMRPG catalog setup](../skills/gaw/references/smrpg.md)

Set `--blender`, `--pymusiclooper`, or `--fadtk` at launch to use a separate installation. Audio helpers use FFmpeg from PATH. Bandwidth profiling and restoration comparison need NumPy in the server's Python environment. The server returns JSON reports and paths for new outputs, including exit code 2 and the measured finding when a valid check detects a violation. Missing files return a tool error.

To use FFIX lookup, set `--ffix-library` when you start the server. Choose a trusted reference library because GAW runs its Python query helper.
