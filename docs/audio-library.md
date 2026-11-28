# Orchestral Audio Studio

The studio catalogs local audio folders, plays files in a browser, and builds sessions in Music Workshop. It indexes WAV, FLAC, MP3, Ogg, Opus, and AIFF files. Python 3.12 or newer runs the studio. FFmpeg renders the final mix and can decode sources your browser cannot preview.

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

![Orchestral Audio Studio with a waveform preview and two synthetic clips on the timeline](screenshots/orchestral-audio-studio.png)

**Play mix** auditions the arrangement at 48 kHz. **Save session** copies each distinct source once and writes a project-relative mix session. **Bounce mix** renders the session with FFmpeg and opens Music Workshop for mastering, loop review, and level-matched comparison. The browser monitor slider controls listening level. The exported session carries the clip settings.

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
