---
name: gaw-vfx
description: Author seeded spell particles, moving trails, auras, and impact bursts with Game Asset Workbench. Use for designing a new effect, tuning emitter physics, or exporting particle data for a custom renderer.
---

# Author particle effects with GAW

Use the stock cast and approved revision at the battle camera before tuning an FFIX spell. Mark the release, hit, and end of the effect. Pick one visible change and keep the battle timing, targets, damage or healing, and sound cues as reference checks.

1. Start with gaw_vfx_particles over MCP, or run the tool from the GAW bundle with Python 3.10 or later. Choose sparks for a moving caster, aura for a sustained layer, burst for an impact, or cast for a moving emitter and target burst.
2. Open preview.html. Scrub to the moment you want to revise. Open a stock capture beside the preview and set the offset to line up the release. Solo an emitter using the layer checkboxes. Edit gravity, drag, shape, trail length, size, colors, or blend and download the revised recipe. Use a fixed seed while comparing two edits.
3. Edit effect.json to change emission timing, rate, lifetime, or the emitter path. Build into a new output folder. Check the peak active count. Then play the effect at the intended camera distance and pause at the end to see whether any particles outlast the cue.
4. Integrate GawParticles.cs or particles.json into your own renderer. On FFIX, put new visuals on the existing effect cues. Capture stock and candidate on the same target setup and compare them before promoting a revision.

Example commands from the bundle:

    python tools/vfx_particles.py --preset cast --out-dir thunder-study
    python tools/vfx_particles.py --recipe effect-edited.json --time 0.82 --emitter impact-sparks --out-dir thunder-review

## Recipe

The root contains schema_version 1, seed, duration in seconds, and emitters. Each emitter gives name, duration, life as a minimum and maximum, size in world units, and color as two hex colors. Start, burst count, and particles per second are optional.

- Use position for a fixed emitter or track keys of [relative time, X, Y, Z]. The first key is at zero and the last matches the emission duration. Position and velocity at birth come from the interpolated track.
- Set inherit_motion to 0 for a static spray or toward 1 for particles that carry the caster's motion. Particles remain in world space after birth. A track reversal affects new births.
- Use velocity for a directed launch, speed for a randomized radial speed range, and radius for initial spread. Gravity and drag act on each particle after birth.
- Use spark for a streak or glow for a soft card, with add or alpha blending. Set trail in seconds for streaks. Layer dimmer glows under sharper particles and check that the action stays readable.

The preview draws the particle recipe, including its gravity and drag. Engine rendering still needs your material and renderer. GawParticles.TrySample returns layer index, position, size, lifetime progress, and opacity from the same births. Layer colors and blending are in particles.json. The optional time report lets an MCP client check the same pose numerically.


## Add floor contacts

Select an emitter and turn on **Floor contacts**. Floor height uses world Y. Bounce controls the fraction of vertical speed kept after impact. Friction removes a fraction of sideways speed at the same impact. The dashed guide appears in the front and side views.

For a recipe, set the emitter's floor to {"height": 0, "restitution": 0.55, "friction": 0.3}. Particles that spawn below the plane start on it. Once the rebound drops to 0.05 units per second or reaches eight impacts, the particle settles vertically while tangential drag and forces continue. The plane acts on the particle center.

Flipbooks and the generated C# sampler retain the same motion. The MCP build report counts contacts across all emitters.

## Export a flipbook

Choose Front, Side, or Top in the browser. Open **Flipbook export**, then set the frame rate, tile size, and columns. The ZIP includes the edited recipe, transparent PNGs, and timed manifests. Export fits the full effect and keeps the world origin at the same pixel in each tile. It includes every emitter, including layers hidden for inspection.

    python tools/vfx_flipbook.py --recipe effect.json --fps 24 --size 192 --columns 8 --out-dir effect-flipbook
    gaw sprite-frames effect-flipbook/pass-01-add.json --out effect-flipbook/particles.tres

The command and MCP tool use installed Chromium, Chrome, or Edge. Set GAW_CHROMIUM to the browser executable if it lives outside the standard locations. Each manifest also works with gaw_sprite_frames. For mixed blends, play the sheets together in flipbook.json order. Use an additive material for add sheets and a straight-alpha material for alpha sheets. Position the sprite with pivot_pixels as its origin.


## Review native FFIX captures

Use the capture folders produced by the FFIX native review harness. Keep frames.csv and complete.txt together. Capture metadata supplies the frame rate when available. A trace adds caster cues if it recorded them.

    python tools/vfx_capture_review.py --stock stock-take --candidate edited-take --encode-video --out-dir cast-review

Open review.html. It aligns the takes at HP or status change when both recorded it. Use **Align at** to select another cue that both takes share. Each cue button can also jump the shared timeline. Check the native tick and target outcomes in capture-review.json before comparing the visuals.

FFmpeg is required for --encode-video. The encoded videos retain one frame per capture row. Without encoding, the review page can open full takes with the same frame order and rate. The report distinguishes the recorded timestamp from the video's frame-based timestamp. Use the full take rather than a trimmed comparison clip.
