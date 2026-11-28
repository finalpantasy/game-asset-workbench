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

- Use up to 16 mono or stereo stems. The project supports 44.1, 48, and 96 kHz and a 30-minute timeline. Sample indices refer to the project rate after decoding and resampling. Source trim and loop ends are exclusive. Omit `out_sample` to use the source end.
- The optional `window` keeps part of a clip after its EQ and fades. Its `start_sample` and exclusive `end_sample` are relative to the clip's `in_sample`. The retained audio begins at `at_sample`. [Timeline editing](audio-library.md#reopen-and-edit)
- Mono pan uses an equal-power curve. Stereo pan attenuates the opposite channel and preserves the center balance. Set `mute` or `solo` to true for audition bounces while retaining the full arrangement length.
- Each clip and the master can use up to six parametric EQ bands. Optional compressor settings act on the master after EQ and gain. Omit its object to keep those dynamics as engineered.
- The final pass uses measured true peak to constrain the gain. Set `target_lufs` to request a loudness target, or omit it to keep the processed level where the ceiling allows. The report gives the delivered loudness and any shortfall. Listen to the result before changing compression to chase a target.

The output includes the 32-bit float stereo premaster, the 24-bit stereo master, a saved session, and a JSON report. If you set a loop, it includes an exact end-to-start seam preview made from the finished master. Keep the loop sample numbers for the game export. [Loop review and restoration](audio-review.md)

Use `gaw_audio_mix` over MCP with `stems` or a project-relative `session` and a new `output` folder. `gaw_audio_meter` meters a single project-relative file. [MCP setup](mcp.md)
