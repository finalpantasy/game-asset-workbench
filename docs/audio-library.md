# Orchestral Audio Studio

Browse WAV, FLAC, MP3, Ogg, Opus, and AIFF from local folders, audition them in your browser, and arrange them into a session for Music Workshop. Studio needs Python 3.12 or newer. FFmpeg handles the bounce, including file types the browser cannot preview.

Preview waveforms use the bundled WaveSurfer.js 8.1.1 build. [Upstream release](https://github.com/katspaugh/wavesurfer.js/releases/tag/8.1.1) · [BSD-3-Clause license](../tools/vendor/wavesurfer-LICENSE.txt)

## Connect audio folders

Create or choose a project folder. Run these commands from it with the path to the GAW tools.

```powershell
python <gaw-tools>/audio_library.py add --config libraries.json --id strings --label "Strings exports" --directory D:/Audio/Strings
python <gaw-tools>/audio_library.py serve --config libraries.json --catalog catalog.json --project-root .
```

Open the local URL that the command prints. **Add library folder** registers another folder and scans it. **Sync libraries** finds new, changed, and removed files. A temporarily disconnected library keeps its catalog entries and shows as offline.

For EastWest Opus, Spitfire BBC Symphony Orchestra, or Orchestral Tools SINE, register the folders where your host writes the WAV exports. Export stems from the same timeline origin, retain any release tails you want to mix, and click **Sync libraries**. Keep source approvals and license records with the library. The import report names the library and relative path for every copied file.

## Arrange and bounce

Use **Preview** to listen to one asset or **Add** to place a copy in the arrangement. Select a clip to trim it, move it, set fades, adjust gain and pan, or audition it with mute and solo. Mono clips use equal-power pan. Stereo clips retain separate channels and attenuate the side opposite the balance setting.

New mixes start at 48 kHz. Reopened mixes use their saved rate. **Save session** copies each distinct new library source once, while **Bounce mix** also renders the arrangement and opens Music Workshop so you can compare it at matched levels, master it, and listen to the loop seam.

## Reopen and edit

Open a saved mix. Drag a waveform to move its clip, or grab an edge to trim it. Zoom in when you need a closer view, and set **Snap** when you want a move or trim to land on a grid line. For an exact cut, enter the **Playhead sample** and choose **Split at playhead**. Clip edits support undo and redo.

![A reopened session with synthetic waveforms, a split cello clip, and a selected audition range](screenshots/orchestral-audio-studio.png)

Splits preserve fades and EQ. If you make no other changes, the split bounces to the same audio. The edit window is measured from the clip's source in point, with an exclusive end.

Use **Mark in** and **Mark out** to set a range, **Play range** to audition it, and **Save as game loop** to keep its sample positions in the bounce. Browser EQ starts at the audition point. Check edited boundaries and the finished master in the FFmpeg bounce.

Save revisions in new session folders. They reuse audio already inside the project. Keep those source folders when you move or archive the project.

## CLI and MCP

```powershell
python <gaw-tools>/audio_library.py sync --config libraries.json --out-dir first-scan
python <gaw-tools>/audio_library.py sync --config libraries.json --previous first-scan/catalog.json --out-dir next-scan
python <gaw-tools>/audio_library.py search --catalog next-scan/catalog.json --query "strings staccato"
```

Use track settings from the [Music Workshop session guide](audio-mix.md) in a layout's clips array. Each clip supplies the catalog ID in its id field. The layout can also contain sample_rate, master, and loop.

```json
{
  "sample_rate": 48000,
  "clips": [
    {"id": "replace-with-asset-id", "name": "Cello", "gain_db": -4, "at_sample": 24000}
  ]
}
```

Start gaw_mcp.py with --root set to the audio project and --audio-library-config set to the registry. Use gaw_audio_library_sync, gaw_audio_library_search, and gaw_audio_library_arrange to build a session from registered files. gaw_audio_library_add registers a folder inside the project. Use the Studio page or the CLI to register an external drive. [MCP setup](mcp.md)

Use gaw_audio_session_inspect to read a saved session and its available source lengths. Apply a sample-indexed recipe with gaw_audio_session_edit, or use the corresponding CLI.

```powershell
python <gaw-tools>/audio_session.py edit --session sessions/take/mix-session.json --edits cuts.json --output take-edited.json
```

```json
{"edits": [
  {"op": "split", "track": 0, "sample": 12000},
  {"op": "move", "track": 1, "at_sample": 24000}
]}
```

Clip numbering starts at zero. Edits run in order, so a split inserts the second clip directly after the first and moves the indices of any clips that follow. Set absolute timeline start_sample and end_sample for a trim. To change controls, use clip with a settings object for gain, pan, mute, solo, name, fades, or EQ. Then bounce with gaw_audio_mix.
