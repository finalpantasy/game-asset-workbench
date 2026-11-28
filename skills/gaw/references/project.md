# Character projects

Run `gaw project --project DIR --json` to inspect paths without opening a window. Use an existing folder. Project selection takes this order: `--project DIR` (or `--project=DIR`), the `GAW_PROJECT` environment variable, then the current directory. Child checks inherit the selection.

GAW looks for `stock.glb`, `parts/`, `exports/`, `requests/`, and `views/saved-views.json` in the project. Create `exports/` first. Optional settings in `gaw-project.json` must be nonempty path strings and resolve from the selected folder. Unknown settings fail.

```json
{
  "stock": "models/hero.glb",
  "parts": "parts",
  "goldens": "approved",
  "game_root": "../private-game"
}
```

The GUI and command line use the same project. Explicit input paths and `--parts`, `--dir`, or `--requests-dir` still let you choose a specific input, view folder, or request folder. Without a part map, supported tools can use bone groups; kit-specific tools still need the map.

Save edits inside the project. Directory aliases cannot escape it. The configured `game_root` and any FFIX installation identified by `FF9.exe` or `x64/FF9.exe` are protected from output writes outside their `Modding` subfolders. Roundtrip, safe swap, and edit saves reserve new names atomically.

Missing visual goldens are reported as incomplete. Review the pictures. Keep private configuration and game files out of the source package.

`relayout_script` in the path report points to the helper in the executable's adjacent `tools` folder when bundled, or the source checkout for a development build.
