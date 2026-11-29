# Orchestral Audio Studio

Browse WAV, FLAC, MP3, Ogg, Opus, and AIFF from local folders, audition them in your browser, and arrange them into a session for Music Workshop. Studio needs Python 3.12 or newer. FFmpeg handles the bounce, including file types the browser cannot preview.

Preview waveforms use the bundled WaveSurfer.js 8.1.1 build. [Upstream release](https://github.com/katspaugh/wavesurfer.js/releases/tag/8.1.1) · [BSD-3-Clause license](../tools/vendor/wavesurfer-LICENSE.txt)

## Open Audio Studio on Windows

Extract the Windows x64 release and open **Game Asset Workbench.exe**. Run **Install Game Asset Workbench.cmd** to add it to Start and the desktop.

Choose **File → Open audio project** to browse a library and start an arrangement. Use **File → Open saved songs** to open `mix-session.json` files directly. Each song opens in its own tab, including songs from the same project.

Drag a tab out to work on its song in a separate window, or choose **Window → Detach workspace**. Drag the tab back or choose **Window → Dock workspace** to return to the original window with your current edits.

Workbench includes Python and the AAF writer. Install FFmpeg on Windows for bounces, and use the Edge WebView2 Runtime that comes with Windows 11. [FFmpeg downloads](https://ffmpeg.org/download.html#build-windows) · [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/#download-section)

## Connect audio folders

Create or choose a project folder. Run these commands from it with the path to the GAW tools.

```powershell
python <gaw-tools>/audio_library.py add --config libraries.json --id strings --label "Strings exports" --directory D:/Audio/Strings
python <gaw-tools>/audio_library.py serve --config libraries.json --catalog catalog.json --project-root .
```

Open the local URL that the command prints. **Add library folder** registers another folder and scans it. **Sync libraries** finds new, changed, and removed files. A temporarily disconnected library keeps its catalog entries and shows as offline.

For EastWest Opus, Spitfire BBC Symphony Orchestra, or Orchestral Tools SINE, register the folders where your host writes the WAV exports. Export stems from the same timeline origin, retain any release tails you want to mix, and click **Sync libraries**. Keep source approvals and license records with the library. The import report names the library and relative path for every copied file.

## Find and tag sound effects

In **Advanced**, filter by **UCS category**. You can also narrow the results by library or search for `WOODHndl`, `wood handle`, or `operate` to find an effect tagged WOOD / HANDLE. Use **Untagged** to find assets that need a code.

Click the tag to edit it. For untagged audio, choose **Add UCS tag**. Search for a CatID, category, or synonym, then select a match and choose **Save tag**. **Clear correction** restores any detected tag.

Corrections take priority. GAW checks WAV iXML and RIFF INFO for a known CatID, then looks at the filename prefix. A correction follows the asset ID. A stem manifest preserves that ID through a rename. GAW copies the source audio byte-for-byte and records the tag in the session's `import-report.json`. [UCS 8.2.1 data and attribution](../tools/vendor/ucs-8.2.1-NOTICE.txt)

```powershell
python <gaw-tools>/audio_library.py ucs --category WOOD --query operate
python <gaw-tools>/audio_library.py search --config libraries.json --catalog next-scan/catalog.json --category WOOD --query operate
python <gaw-tools>/audio_library.py tag-ucs --config libraries.json --catalog next-scan/catalog.json --asset <asset-id> --cat-id WOODHndl
```

Use `--clear` to remove a correction. Search with `--config` for live corrections. Omit it to read corrections from the last catalog sync.

## Arrange and bounce

In **Easy**, choose your rendered stems and click **Add selected stems**. They start together at 0:00 by default. Select a clip to adjust its volume. Open **Audition range and game loop** to mark the loop on the timeline and play it. Switch to **Advanced** for sample fields, trims, fades, and stem revisions.

Select **Use the exports’ recorded start times** when the stem manifests record where each file starts in the cue. GAW converts the origins to the session rate. For a pickup before cue time zero, start a new mix. GAW keeps the whole pickup and shifts the selected stems together. Studio reports the shift and how many exports used cue time zero by default.

Use **Preview** to listen to one asset or **Add** to place a copy in the arrangement. Select a clip to trim it, move it, set fades, adjust gain and pan, or audition it with mute and solo. Mono clips use equal-power pan. Stereo clips retain separate channels and attenuate the side opposite the balance setting.

New mixes start at 48 kHz. Reopened mixes use their saved rate. **Save session** copies each distinct new library source once, while **Bounce mix** also renders the arrangement and opens Music Workshop so you can compare it at matched levels, master it, and listen to the loop seam.

## Reopen and edit

Open a saved mix. Drag a waveform to move its clip, or grab an edge to trim it. Zoom in when you need a closer view, and set **Snap** when you want a move or trim to land on a grid line. For an exact cut, enter the **Playhead sample** and choose **Split at playhead**. Clip edits support undo and redo.

![A reopened session with synthetic waveforms, a split cello clip, and a selected audition range](screenshots/orchestral-audio-studio.png)

Splits preserve fades and EQ. If you make no other changes, the split bounces to the same audio. The edit window is measured from the clip's source in point, with an exclusive end.

Use **Mark in** and **Mark out** to set a range, **Play range** to audition it, and **Save as game loop** to keep its sample positions in the bounce. Browser EQ starts at the audition point. Check edited boundaries and the finished master in the FFmpeg bounce.

Save revisions in new session folders. They reuse audio already inside the project. Keep those source folders when you move or archive the project.

## Review revised stems

Sync the libraries. Open the saved session and choose **Review stem updates**. Select the replacements you want to hear, then switch between **Hear saved mix** and **Hear with updates**. Both play at the current clip gains from the beginning or the start of your game loop.

Choose **Compare at matched levels** to hear the same selection through the mastering chain. Open the resulting A/B page and switch using the buttons or the A and B keys. The labels stay blind until you choose **Reveal versions**.

Enter a new **Session folder** name, then choose **Save selected to a new session** to carry over the original placement, trim boundaries, effects, and game loop. An open-ended clip keeps its previous source end, so a longer export cannot extend the arrangement. The import report records the base session, affected clips, and both file hashes. Reopen the base session to restore it.

A folder without a manifest links an export by its library-relative path. Add a `gaw-stems.json` file at the root of a registered library to track a stem that can change filenames. Keep its ID stable and update its path when you export a new take.

```json
{
  "schema_version": 1,
  "stems": [
    {
      "id": "cello-close",
      "path": "Strings/Cello close take 2.wav",
      "origin": {"sample": 0, "rate": 48000},
      "mic": "Close"
    }
  ]
}
```

The optional origin gives sample zero's position on the original cue timeline. Place the export as a timeline edit if the origin, mic position, or channel count changes, or if the export is too short for the saved trim. When adding a manifest to an existing library, keep the filename the same until you save the first revision with the stable ID.

## Review attack timing

Open a saved session and expand **Attack review**. Choose a reference clip, link any other mics of the same recording, and enter the intended attack positions in project samples. **Add playhead** copies the current position. By default, GAW looks 100 ms either side of each position and treats attacks within 5 ms as aligned.

Use a clean reference mic. GAW estimates the audible rise using both channels, with the clip's trims, fades, and EQ in place. Each reading can jump the playhead to the detected attack. When one correction fits every reading, **Apply timing edit** moves all linked mics together. If a move crosses sample zero, GAW checks that the removed portion is silent. The edit goes into Undo history. Save a new session to keep it and compare it against the original mix. [librosa](https://librosa.org/)

Install the analysis dependency in the Python environment running Studio and MCP.

```powershell
python -m pip install "librosa==0.11.0"
```

The CLI and MCP take an attack-targets JSON file. Clip indices start at zero.

```json
{
  "schema_version": 1,
  "reference_track": 0,
  "linked_tracks": [1, 2],
  "anchors": [4800, 14400],
  "radius_ms": 100,
  "tolerance_ms": 5
}
```

```powershell
python tools/audio_attack.py --session sessions/take/mix-session.json --targets attacks.json --output timing-edit.json
```

The corresponding tool is `gaw_audio_attack_review`. When a correction is proposed, pass the edit recipe to `gaw_audio_session_edit` with a new filename. The recipe checks the session and reviewed WAV hashes before applying.

## Review mix balance and loop tails

Open a saved session, expand **Mix review**, and choose **Check mix**. For each flagged passage, **Jump** moves the playhead and **Play passage** auditions the section. **Use audition range** limits the spectral scan to the selected samples. GAW checks the saved loop end separately.

The scan measures how much of the premaster's 60–8,000 Hz energy sits in the 150–500 Hz band. It flags half-second passages with at least a 25% share and a rise of at least 3 dB from the median active passage in the scan, using a 2% minimum baseline. A positive contributor reading shows how much removing that clip lowers low-mid energy.

A loop tail appears when a clip reaches −60 dBFS RMS both in the final 50 ms before the saved loop end and in the first 100 ms after it. Listen at the marked passage to judge whether the decay belongs inside the loop. The attack review setup above installs the analysis dependencies.

```powershell
python tools/audio_mix_review.py --session sessions/take/mix-session.json
```

The MCP tool `gaw_audio_mix_review` returns the same measurements. Supply start and end sample indices to review a passage, and set threshold_db to change the required rise.

## Compare saved mixes

Open the reference session, select a second session from **Saved sessions**, and choose **Compare saved mixes**. Both versions use the saved loop when their boundaries agree. Otherwise the comparison plays through the longer cue so you can hear both endings. Set **Use range for comparison** in the audition controls to choose exact sample boundaries.

The renderer attenuates the louder excerpt and checks the result. It uses integrated loudness or RMS for shorter passages. When there is too little signal to match, the clips play at their rendered levels. The project saves the comparison page, both WAVs, and a report under `comparisons/`. [Mix comparison commands](audio-mix.md#compare-and-verify-deliveries)

## Print a stem through VST3 or CLAP

In Advanced mode on Windows, open **VST3 and CLAP effects**, choose the plug-in and clip, then adjust the controls and select **Print to new session**.

Download the recipe and choose **Load effect settings** to apply it in another song. Workbench and MCP look for 64-bit effects in Windows Common Files by default, with `GAW_VST3_DIR` and `GAW_CLAP_DIR` available for custom folders at launch.

From a source checkout, build the native effect host first.

```powershell
python tools/build_native_audio_host.py
```

GAW processes the recording before applying clip edits, so the new session keeps the trims, fades, mix settings, and loop. Set **Tail samples** to capture the decay beyond the source and check the report for compensated delay and the SHA-256 hashes of the plug-in and rendered WAV.

Find bundles with `gaw_audio_plugin_list` and read their effect IDs and controls with `gaw_audio_plugin_inspect` before passing a saved recipe, session, zero-based track index, and new output folder to `gaw_audio_plugin_apply`.

## CLI and MCP

### Exchange an audio session with another DAW

The **DAWproject** panel can export the open saved session or import an archive into a new session. Download the export from the same panel. Tracktion Waveform Pro 14 supports DAWproject import and export. [Waveform Pro 14](https://www.tracktion.com/products/waveform-pro-whats-new)

Embedded WAVs travel with clip placement, source trims, fades, channel balance, and game-loop markers. Clips with EQ or cuts through a fade use a printed WAV in the exchange timeline. The original sources and GAW settings stay in the archive for exact reopening. For a mastering comparison, bounce the GAW master alongside the editable project. [DAWproject format](https://github.com/bitwig/dawproject)

Library-linked clips carry their asset ID, mic position, timing origin, and saved UCS tag. If another editor strips those records, select **Original GAW export** in Studio. GAW can reconnect a renamed or rewrapped WAV when its PCM samples and format match the reference. Review stem updates from the returned timeline to audition a newer take. Printed or stretched audio keeps its source history. Rebuild its processing on the new take before replacing it.

Flat and nested audio arrangements can use seconds or a constant tempo. FFmpeg prints constant-rate warps during import. Source-editor prints carry instrument sounds, device chains, automation, variable tempo stretches, and repeated item loops into the comparison. Check the import notices for source features that need review.

```powershell
python tools/audio_dawproject.py export --session sessions/take/mix-session.json --output take.dawproject
python tools/audio_dawproject.py import --project edited.dawproject --reference take.dawproject --out-dir sessions/returned-take
```

MCP exposes `gaw_audio_dawproject_export` and `gaw_audio_dawproject_import`. The optional `reference` argument accepts the original export's path within the project. Set `--sample-rate` in the CLI or `sample_rate` in MCP to choose the import rate for an external arrangement.

### REAPER projects

Run `python tools/build_projectconverter.py` once to build the console adapter and ProjectConverter 1.2.14. Setup downloads the pinned upstream source, Temurin JDK, Maven, and build dependencies into `target/daw-upstream`. Conversion runs locally. The runtime defaults to `target/projectconverter` beside the GAW tools folder. Studio and MCP also accept `--projectconverter-lib` when you build it elsewhere. [ProjectConverter source and license](https://github.com/git-moss/ProjectConverter/tree/d198808772f0b076d04db022eb8ae7d63a09b537)

Open a saved session and expand **REAPER projects**. **Export saved session** makes an editable RPP and a ZIP with its WAVs. Open the RPP in REAPER from the path shown in Studio. Save your edits inside the audio project. **Import REAPER edits** opens the returned arrangement as a new GAW session. Keep the generated **Original GAW export** reference to reconnect matching library audio.

Exchange positions and trims in seconds, with game-loop markers and linear fades. Print plug-ins, complex fades, changed playback rates, multi-take items, and repeating audio loops to WAV before import to preserve their sound. The GAW bounce carries the full mastering chain.

```powershell
python <gaw-tools>/audio_reaper.py export --session sessions/take/mix-session.json --out-dir reaper-take
python <gaw-tools>/audio_reaper.py import --project reaper-take/edited.rpp --reference reaper-take/reference.dawproject --out-dir sessions/returned-take
```

MCP provides `gaw_audio_reaper_export` and `gaw_audio_reaper_import` with the same arguments. Keep the RPP and its WAV or FLAC sources inside the project.

### Export AAF for Ardour or Logic Pro

Install the pinned AAF writer in the Python environment running Studio and MCP.

```powershell
python -m pip install --require-hashes -r <gaw-tools>/audio-aaf-requirements.txt
```

In **AAF · Ardour and Logic Pro**, choose **Export saved session**. The AAF embeds 24-bit stereo WAV essence at the session's original sample positions. Each audible clip includes its clip EQ, fades, gain, and pan. The report shows the common gain adjustment if needed to fit the PCM range. Keep a GAW master bounce for the final loudness and game loop. [pyaaf2](https://github.com/markreidvfx/pyaaf2/tree/v1.7.1)

In Ardour, choose **Session → Open** and select **Advanced Authoring Format (AAF)**. On macOS, use Logic Pro's AAF project import. [Ardour AAF import](https://manual.ardour.org/working-with-sessions/interchange-with-other-daws/) · [Logic Pro AAF import](https://support.apple.com/en-ae/guide/logicpro/lgcp6f2262ba/10.7/mac/11.0)

```powershell
python <gaw-tools>/audio_aaf.py --session sessions/take/mix-session.json --output take.aaf
```

MCP provides `gaw_audio_aaf_export` with the same session and output paths.

### Library and session commands

```powershell
python <gaw-tools>/audio_library.py sync --config libraries.json --out-dir first-scan
python <gaw-tools>/audio_library.py sync --config libraries.json --previous first-scan/catalog.json --out-dir next-scan
python <gaw-tools>/audio_library.py search --catalog next-scan/catalog.json --query "strings staccato"
```

Use track settings from the [Music Workshop session guide](audio-mix.md) in a layout's clips array. Each clip supplies the catalog ID in its id field. The layout can also contain sample_rate, master, and loop.

To use the manifest origins, call `gaw_audio_library_place_stems` with the catalog and the selected asset IDs. Pass the returned `layout` to arrange. The report gives the pickup shift and the IDs that used cue time zero.

```json
{
  "sample_rate": 48000,
  "clips": [
    {"id": "replace-with-asset-id", "name": "Cello", "gain_db": -4, "at_sample": 24000}
  ]
}
```

Start gaw_mcp.py with --root set to the audio project and --audio-library-config set to the registry. Use gaw_audio_library_sync, gaw_audio_library_search, and gaw_audio_library_arrange to build a session from registered files. gaw_audio_library_add registers a folder inside the project. Use the Studio page or the CLI to register an external drive. [MCP setup](mcp.md)

Call gaw_audio_library_review_stems with the saved session and current catalog. It returns affected clip indices and approval IDs for the replacements that fit. Pass those IDs, the same files, and a new output folder to gaw_audio_library_revise_stems. Review again if the source or session changes.

Call gaw_audio_library_compare_stems with the same inputs to render a comparison before saving the new session. The comparison report includes the selected approval IDs and affected clips, along with the levels and file hashes. Add both start and end to choose an exclusive sample range.

```powershell
python <gaw-tools>/audio_library.py review-stems --config libraries.json --catalog next-scan/catalog.json --session sessions/take/mix-session.json
python <gaw-tools>/audio_library.py compare-stems --config libraries.json --catalog next-scan/catalog.json --session sessions/take/mix-session.json --approval <id-from-review> --out-dir take-comparison
python <gaw-tools>/audio_library.py revise-stems --config libraries.json --catalog next-scan/catalog.json --session sessions/take/mix-session.json --approval <id-from-review> --out-dir sessions/take-02
```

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
