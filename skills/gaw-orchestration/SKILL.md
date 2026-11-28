---
name: gaw-orchestration
description: Arrange, audition, and master orchestral audio in GAW. Use for sample-library and rendered-stem sync, audio clip arrangement, orchestral section bounces, and game music loop delivery through the Studio, CLI, or MCP.
---

# Orchestral audio in GAW

Use the [Orchestral Audio Studio guide](../../docs/audio-library.md) for setup, library registration, layout fields, and the CLI commands.

1. Sync the registered folders. Search by take, instrument, articulation, or provider. For Opus, BBC Symphony Orchestra, and SINE, use their rendered exports. Keep common timeline origins when exporting a cue's sections.
2. Build a session from asset IDs with gaw_audio_library_arrange, or add clips and audition them in Studio. Open an existing session before making a revision. Use gaw_audio_session_inspect to read its settings and gaw_audio_session_edit to apply a cut recipe. Placement, splits, and trims use project-rate sample indices. Keep the original source boundaries and fades when dividing a clip.
3. Render with gaw_audio_mix. Use the float premaster to review balance and the measured 24-bit master for delivery. Compare at the same listening level. Check the delivered loudness and peak when a ceiling limits the requested gain.
4. When the cue loops, measure and audition the finished seam. Preserve the exact sample indices with the delivery. Use existing license records to check the planned use of third-party sources.

Read the [mix and mastering guide](../../docs/audio-mix.md) for session settings. Use the [audio review guide](../../docs/audio-review.md) for loop checks and reference listening.
