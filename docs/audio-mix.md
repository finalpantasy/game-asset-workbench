# Mix and master music in GAW

Music Workshop requires Python 3.12 or newer and FFmpeg. From your audio project folder, run the commands below. If you're working from another folder, pass the project path as `--project-root` when rendering. Stem paths in the session are relative to that folder.

```sh
python tools/audio_mix.py render --stem stems/strings.wav --stem stems/woodwinds.wav --out-dir mix-01
python tools/audio_mix.py render --session mix-session-edited.json --out-dir mix-02
python tools/audio_mix.py measure mix-02/master.wav
```

Open `studio.html` to switch between the premaster and master at the same point in the track. Level match reduces the louder bounce to the quieter one's measured integrated level. The track lanes show clip placement. Select a clip to edit its gain, pan, trims, fades, and EQ. Adjust the mastering settings on the same page. Use **Download session** to save the JSON inside your audio project, then render to a new folder to hear the edit.

![Music Workshop showing two synthetic stems, the master player, and clip and mastering controls](screenshots/music-workshop.png)

## Session fields

```json
{
  "schema_version": 1,
  "sample_rate": 48000,
  "tracks": [
    {"file": "stems/strings.wav", "name": "Strings", "gain_db": -3, "pan": -0.2},
    {
      "file": "stems/woodwinds.wav",
      "name": "Woodwinds",
      "in_sample": 12000,
      "out_sample": 108000,
      "at_sample": 48000,
      "fade_in_samples": 2400,
      "fade_out_samples": 4800,
      "eq": [{"frequency_hz": 320, "q": 1.2, "gain_db": -2}]
    }
  ],
  "master": {
    "target_lufs": -16,
    "max_true_peak_db": -1,
    "compressor": {"threshold_db": -18, "ratio": 2, "attack_ms": 20, "release_ms": 200}
  },
  "loop": {"start_sample": 24000, "end_sample": 120000}
}
```

- Use up to 64 mono or stereo clips on a 30-minute timeline at 44.1, 48, or 96 kHz. Count samples at the project rate after decoding and resampling. Trim and loop ends are exclusive. Omit `out_sample` to use the source end.
- Set `minimum_samples` to keep a cue or scene open through a known end time. The mix includes silence through that point and plays any longer tails in full.
- The optional `window` keeps part of a clip after its EQ and fades. Its `start_sample` and exclusive `end_sample` are relative to the clip's `in_sample`. The retained audio begins at `at_sample`. [Timeline editing](audio-library.md#reopen-and-edit)
- Mono pan uses an equal-power curve. Stereo pan attenuates the opposite channel and preserves the center balance. Set `mute` or `solo` to true for audition bounces while retaining the full arrangement length.
- Each clip and the master can use up to six parametric EQ bands. Optional compressor settings act on the master after EQ and gain. Omit its object to keep those dynamics as engineered.
- The final pass uses measured true peak to constrain the gain. Set `target_lufs` to request a loudness target, or omit it to keep the processed level where the ceiling allows. The report gives the delivered loudness and any shortfall. Listen to the result before changing compression to chase a target.

The output includes the 32-bit float stereo premaster, the 24-bit stereo master, a saved session, and a JSON report. If you set a loop, it includes an exact end-to-start seam preview made from the finished master. Keep the loop sample numbers for the game export. [Loop review and restoration](audio-review.md)

Use `gaw_audio_mix` over MCP with `stems` or a project-relative `session` and a new `output` folder. `gaw_audio_meter` meters a single project-relative file. [MCP setup](mcp.md)

## Compare and verify deliveries

```sh
python tools/audio_mix.py compare --approved take-01.json --candidate take-02.json --out-dir listening
python tools/audio_mix.py render --session take-02.json --export-stems --out-dir delivery
python tools/audio_mix.py verify-stems --reference delivery/premaster.wav --stem delivery/stems/01.wav --stem delivery/stems/02.wav --out-dir proof
```

Open `listening/comparison.html` for the blind comparison. Use sessions at the same sample rate. Add `--start` and `--end` to choose a common range with an exclusive end. The comparison report records the applied gains and the measured level difference.

**Include verified stems in bounce** exports one aligned 32-bit float WAV for each audible track. The WAVs include placement, fades, pan, EQ, and gain. They sum to the premaster, which leaves room for processing across the full mix. The mastering review offers downloads for each file and shows the reconstruction result.

Use the verifier on exported WAVs that share the reference's rate, channel count, and sample count. It subtracts their sum from the reference and saves `residual.wav` so you can hear the difference. A residual within one 24-bit step passes. The report gives the peak and RMS error and marks a zero residual. When you test against the delivered master, a shared compressor or a change to master loudness can leave a measurable residual. Above tolerance, the CLI exits with code 2.

Over MCP, use `gaw_audio_mix_compare`, `gaw_audio_mix` with `export_stems`, and `gaw_audio_mix_verify_stems`.

## Author a game sound cue

Open **Cue Workshop** from Orchestral Audio Studio. Set the timing in samples or choose **Import FFIX capture** to use recorded battle events. The importer uses prepare, chant, the first status or HP change, and the last active effect frame where available. Choose alternate anchors for a specific capture in **Choose recorded anchors**. The saved timing includes the video frame, the native tick when recorded, and hashes of the capture's timing files.

Add cast, charge, impact, and tail layers. Give each layer one or more takes, then start it at its marker or apply a signed sample offset. Keep the cue, layer, and take IDs stable across revisions so the same seed selects the same takes. Choose **Render cue**. The report lists the layers you hear and their exact start and end samples.

Select **Include capture footage** to hear a rendered cue over the original FFIX camera capture. Phase buttons seek to the same timing in the audio and picture previews. Use **Compare with approved** to hear both cue versions at the same level with the same markers and seed.

Save a recipe or timing file when you want to keep it. Workshop stores renders under `cue-renders/` and reopens a previous bundle when the selected audio bytes, clip settings, and timing match. A changed take gets a new bundle, so you can return to the earlier render. Open the bundle's `mix-session.json` in the regular mixer.

A manual timing file can contain:

```json
{
  "schema_version": 1,
  "sample_rate": 48000,
  "duration_samples": 96000,
  "markers": {"cast": 0, "charge": 12000, "impact": 48000, "tail": 60000}
}
```

Each recipe assigns an audio file and optional mixer settings to a take:

```json
{
  "schema_version": 1,
  "id": "ward",
  "layers": [
    {
      "id": "chime",
      "phase": "impact",
      "offset_samples": -48,
      "variants": [{"id": "soft", "clip": {"file": "audio/chime.wav", "gain_db": -3}}]
    }
  ]
}
```

```sh
mkdir cue-renders
python tools/audio_cues.py import-ffix --capture captures/protect --output timing.json
python tools/audio_cues.py plan --recipe ward.json --timing timing.json --seed 7
python tools/audio_cues.py render --recipe ward.json --timing timing.json --seed 7 --cache cue-renders --picture
python tools/audio_cues.py compare --approved ward.json --candidate ward-next.json --timing timing.json --seed 7 --cache cue-renders --out-dir ward-review
```

Use `gaw_audio_cue_import_ffix`, `gaw_audio_cue_plan`, `gaw_audio_cue_render`, and `gaw_audio_cue_compare` from MCP. The CLI and MCP renderers use the same cue timing and take selection as the Workshop.

### Export event layers

In Cue Workshop, enter a new project-relative folder and select **Export event layers**. GAW writes a stereo float WAV for each audible layer, plus `event-cue.json`. The WAV starts at the edited clip boundary and includes each clip's trims, fades, EQ, pan, and gain. The game applies its own bus processing to these premaster layers.

Use the manifest's `phase` and signed `offset_samples` to schedule each layer on the game's event clock. A negative offset requires predicting that phase or scheduling from an earlier event. The `reference_start_sample` field gives the absolute position in the Studio preview. The manifest also records the selected take, sample count, sample rate, and WAV hash.

```powershell
python tools/audio_cues.py export-events --recipe protect.json --timing protect-timing.json --seed 0 --out-dir protect-events
```

The corresponding MCP tool is `gaw_audio_cue_export_events`.
