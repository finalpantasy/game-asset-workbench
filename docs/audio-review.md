# Review music loops and compare renders

Use Python 3.12 or newer to run `tools/audio_review.py` and put FFmpeg on PATH for loop review. Both commands print JSON. Install PyMusicLooper and FADtk in separate environments when you need them.

## Hear the game loop

Pass the start and end sample frames from the game configuration. The end defaults to exclusive, so supply `--end-inclusive` when it denotes the last playable frame. If a loose Memoria Ogg contains `LoopStart` and `LoopEnd` comments, `--tags` reads them with ffprobe.

```sh
python tools/audio_review.py loop title-render.wav --start 48000 --end 288000 --preview title-seam.wav
python tools/audio_review.py loop title-override.ogg --tags --preview override-seam.wav
```

Listen at the join. The preview places up to two seconds from the end of the loop immediately before up to two seconds from its start, exactly where you can check for a click or a break in the tempo, harmony, or reverb. The per-channel report shows the last-to-first sample jump beside the RMS of adjacent sample steps within 20 ms of each edge.

Omit both points to look for alternatives with [PyMusicLooper 3.8.0](https://github.com/arkrow/PyMusicLooper/tree/v3.8.0). Install `pymusiclooper==3.8.0` in a separate Python environment and pass its executable with `--pymusiclooper`, or put it on PATH. FFmpeg decodes to 24-bit PCM at the source sample rate for both the search and the seam report. For a compressed game asset, compare the decoded sample numbering against the game player before using a suggested point.

```sh
python tools/audio_review.py loop title-render.wav --candidates 3
```

## Order an orchestra listening review

Keep local orchestra references and candidate renders in separate folders. Match the excerpts by orchestration and duration. Use the same reference set across rounds.

```sh
python tools/audio_review.py rank orchestra-references candidate-renders
```

The adapter calls [FADtk 1.1.0](https://github.com/microsoft/fadtk/tree/1.1.0) with EnCodec embeddings and sorts by proximity to the reference distribution. Since the score is sensitive to the recording set, excerpt length, arrangement, and model, use it to decide what to listen to first. Choose by ear. Loudness and true peak still belong in the mixer.

For Windows CPU use, create a separate Python 3.12 environment with compatible PyTorch, torchaudio, and SciPy versions, then pass its FADtk executable with `--fadtk` or activate the environment to put it on PATH.

```powershell
uv venv --python 3.12 .venv-fad
uv pip install --python .venv-fad/Scripts/python.exe fadtk==1.1.0 scipy==1.16.3 torch==2.7.1 torchaudio==2.7.1 torchvision==0.22.1 --extra-index-url https://download.pytorch.org/whl/cpu
python tools/audio_review.py rank orchestra-references candidate-renders --fadtk .venv-fad/Scripts/fadtk.exe
```

EnCodec may download model weights on the first run. The [EnCodec 0.1.1 PyPI release](https://pypi.org/project/encodec/0.1.1/) is under CC BY-NC 4.0.

GAW copies the two sets to a temporary directory so FADtk's embedding caches stay out of your source folders. Only audio files directly in each folder are included. Use WAV if an optional decoder is missing.
