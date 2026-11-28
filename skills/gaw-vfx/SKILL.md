---
name: gaw-vfx
description: Author seeded spell particles, moving trails, auras, and impact bursts with Game Asset Workbench. Use for designing a new effect, tuning emitter physics, or exporting particle data for a custom renderer.
---

# Author particle effects with GAW

Use the stock cast and approved revision at the battle camera before tuning an FFIX spell. Mark the release, hit, and end of the effect. Pick one visible change and keep the battle timing, targets, damage or healing, and sound cues as reference checks.

1. Start with `gaw_vfx_particles` over MCP or run the tool from the GAW bundle with Python 3.10 or later. Choose `sparks` for a moving caster, `aura` for a sustained layer, `burst` for an impact, `cast` for a moving emitter and target burst, or `vortex` for a full spell with spiral ribbons and shockwaves.
2. Open `preview.html` and scrub to the cue you want to revise. Use the layer checkboxes to isolate the silhouette of each ribbon, the ground ring, or the luminous core. Tune **Turns/sec**, **Spin decay**, and **Trail seconds** to set the direction, slowdown, and length of the ribbons. Change **Lifetime curve** to control when a layer swells and fades. Check all layers together at battle-camera scale and download the revised recipe. Keep the seed fixed between revisions.
3. In **Emitter timeline**, select a layer and open **Emission timing**. Set when it starts, how long it emits, the burst count, birth rate, and particle life. Click **Apply timing** and scrub the start and end of the cast. The particle lifetime bar shows when the last particle dies.
4. Export the C# sampler or the legacy Unity mesh adapter for your renderer. On FFIX, put new visuals on the existing effect cues. Capture stock and candidate on the same target setup and compare them before promoting a revision.

Run these commands from the bundle.

    python tools/vfx_particles.py --preset vortex --out-dir vortex-study
    python tools/vfx_particles.py --recipe effect-edited.json --time 1.42 --emitter spiral-ribbon-1 --out-dir vortex-review

## Edit layers and lifetime keys

Click a timeline track to select its layer and scrub to that time. With the track focused, press Enter to jump to its start. **Add layer** starts a new burst near the playhead. A fixed layer has editable world-space origin fields. Changing a moving layer's duration stretches its existing path in time. Edit the path's waypoints in the recipe to change its shape.

Under **Edit lifetime keys**, choose **Size** or **Opacity**. Enter normalized ages and values, then click **Apply curve**. Endpoints stay at ages 0 and 1. **Custom keys** restores the last applied edit for the layer, and **Recipe curve** restores its opening curve when present.

Download the recipe after applying your changes. Rebuild it in a new output folder with `gaw_vfx_particles` or the CLI to update the C# sampler and check the peak particle count. The preview and CLI rebuild from the same seed.

## Inspect bloom in the live preview

Choose **WebGPU** under **Renderer**. Use **Bloom** to see how bright layers glow into the surrounding image. Scrub to the brightest part of the cast and solo each emitter to check its contribution. Use **Canvas** to inspect the rendering used for flipbooks. The recipe, pose samples, and exported PNGs are independent of the preview renderer.

Open straight into WebGPU with `--preview-renderer webgpu --preview-bloom 0.7`. Bloom accepts values from 0 to 2. MCP accepts the same settings as `preview_renderer` and `preview_bloom`. Hardware WebGPU needs a supported browser and graphics driver. The preview returns to Canvas if WebGPU is unavailable or the device is lost.

## Check particles against battle stage depth

In WebGPU mode, open **Battle stage** and turn on **Show stage**. Set the stand-in target's position, height, and radius. Check the spell from **Three-quarter** to see whether the trails wrap behind the target and clear its silhouette. Set **Floor height** and **Soft edge** in world units. Soft edge controls how far the particle fades from the floor or target surface.

**Download stage** saves the floor, target, current view, and zoom in a separate JSON file. Reopen it with **Open stage…**, CLI `--preview-stage particle-stage.json`, or MCP `preview_stage`.

```json
{"view":"3q","zoom":2,"floor":0,"softness":0.16,"target":{"x":0,"z":0,"height":1.62,"radius":0.37}}
```

Use `"target": null` for a floor-only check. The stage is a preview aid. The recipe still controls simulated floor contacts, and the flipbook renders the spell on a transparent background.

## Recipe

The root contains schema_version 1, seed, duration in seconds, and emitters. Each emitter gives name, duration, life as a minimum and maximum, size in world units, and color as two hex colors. Start, burst count, and particles per second are optional.

- Use position for a fixed emitter or track keys of [relative time, X, Y, Z]. The first key is at zero and the last matches the emission duration. Position and velocity at birth come from the interpolated track.
- Set inherit_motion to 0 for a static spray or toward 1 for particles that carry the caster's motion. Particles remain in world space after birth. A track reversal affects new births.
- Use velocity for a directed launch, speed for a randomized radial speed range, and radius for initial spread. Gravity and drag act on each particle after birth.
- Use `spark` for a streak, `glow` for a soft card, `ribbon` for a curved and tapered trail, or `ring` for a horizontal shockwave. Set `trail` in seconds for sparks and ribbons. Set `blend` to `add` or `alpha`. Reduce the opacity of overlapping additive layers if you lose their colors.
- Set `vortex` to `{"center": [0, 0], "turns": 0.7, "decay": 0.5}` to rotate the flight path around the vertical axis at the given world X and Z. `turns` is the initial signed speed in turns per second. `decay` controls how quickly that spin falls off. Zero decay keeps the spin constant.
- Set `envelope` to `{"size": [[0, 0.1], [0.4, 1], [1, 1.3]], "opacity": [[0, 0], [0.15, 0.6], [1, 0]]}` to grow and fade a ring. Each channel takes 2 to 16 linearly interpolated keys with strictly increasing ages from 0 to 1. Size multiplies the emitter size and accepts values from 0 to 4. Opacity accepts values from 0 to 1. Either channel can be omitted. The editor offers curve presets and can restore the recipe's original curve.

The preview draws the particle recipe, including its gravity and drag. `GawParticles.TrySample` returns layer index, position, size, lifetime progress, and opacity. `GetLayer` supplies the shape, blend mode, colors, and trail duration. `TrySampleTrail` fills a caller-owned array from the oldest point to the head. The optional time report lets an MCP client check the same pose numerically.

## Export meshes for legacy Unity

    python tools/vfx_particles.py --recipe effect-edited.json --unity-mesh --csharp-id Ward --out-dir ward-native

MCP uses `unity_mesh: true` and `csharp_id: "Ward"` for the same export. Compile `GawParticles.cs` and `GawUnityParticleMesh.cs` together. An assembly can include several effects when each has a distinct ID of up to 48 letters, digits, or underscores. The ID `Ward` produces `GawVfx.Effect_Ward`. Without an ID the namespace is `GawVfx`.

The adapter's factory supplies a fresh Unity `Mesh` for each layer and batch. Attach it to a `MeshFilter` and assign the layer's material. The material should multiply the exported white-alpha shape texture by vertex color, use clamp wrapping, and render strips with backface culling off. Set blend and draw order from the recipe. Legacy Unity batches stay within 65,535 vertices.

```csharp
var particles = new GawUnityParticleMesh((layer, batch) => {
    var mesh = new Mesh();
    var child = new GameObject(GawParticles.GetLayer(layer).Name + "-" + batch);
    child.transform.SetParent(effectRoot, false);
    child.layer = effectRoot.gameObject.layer;
    child.AddComponent<MeshFilter>().sharedMesh = mesh;
    child.AddComponent<MeshRenderer>().sharedMaterial = layerMaterials[layer];
    ownedMeshes.Add(mesh);
    return mesh;
});
```

On each battle update, call `particles.Sample(secondsFromCue, worldUnitsPerRecipeUnit, right, up, forward)` with an orthonormal camera basis in the effect root's local space. The host owns the cue, scene depth handling, mesh lifetime, and materials. Call `Clear()` when a cue is canceled. Destroy the child objects and their meshes when the effect is disposed.


## Add floor contacts

Select an emitter and turn on **Floor contacts**. Floor height uses world Y. Bounce controls the fraction of vertical speed kept after impact. Friction removes a fraction of sideways speed at the same impact. The dashed guide appears in the front and side views.

For a recipe, set the emitter's floor to {"height": 0, "restitution": 0.55, "friction": 0.3}. Particles that spawn below the plane start on it. Once the rebound drops to 0.05 units per second or reaches eight impacts, the particle settles vertically while tangential drag and forces continue. The plane acts on the particle center.

Flipbooks and the generated C# sampler retain the same motion. The MCP build report counts contacts across all emitters.

## Export a flipbook

Choose Front (`xy`), Side (`zy`), Top (`xz`), or Three-quarter (`3q`) in the browser. Three-quarter shows the height of the ribbons and the spread of the ground rings. Open **Flipbook export**, then set the frame rate, tile size, and columns. The ZIP includes the edited recipe, transparent PNGs, and timed manifests. Export fits the full effect and keeps the world origin at the same pixel in each tile. It includes every emitter, including layers hidden for inspection.

    python tools/vfx_flipbook.py --recipe vortex-study/effect.json --view 3q --fps 24 --size 192 --columns 8 --out-dir effect-flipbook
    gaw sprite-frames effect-flipbook/pass-01-add.json --out effect-flipbook/particles.tres

The command and MCP tool use installed Chromium, Chrome, or Edge. Set GAW_CHROMIUM to the browser executable if it lives outside the standard locations. Each manifest also works with gaw_sprite_frames. For mixed blends, play the sheets together in flipbook.json order. Use an additive material for add sheets and a straight-alpha material for alpha sheets. Position the sprite with pivot_pixels as its origin.


## Review native FFIX captures

Use the capture folders produced by the FFIX native review harness. Keep frames.csv and complete.txt together. Capture metadata supplies the frame rate when available. A trace adds caster cues if it recorded them.

    python tools/vfx_capture_review.py --stock stock-take --candidate edited-take --encode-video --out-dir cast-review

Open review.html. It aligns the takes at HP or status change when both recorded it. Use **Align at** to select another cue that both takes share. Each cue button can also jump the shared timeline. Check the native tick and target outcomes in capture-review.json before comparing the visuals.

FFmpeg is required for --encode-video. The encoded videos retain one frame per capture row. Without encoding, the review page can open full takes with the same frame order and rate. The report distinguishes the recorded timestamp from the video's frame-based timestamp. Use the full take rather than a trimmed comparison clip.

### Fit a particle recipe to stock timing

    python tools/vfx_capture_review.py --stock stock-take --recipe effect.json --fit-start status_change --csharp-id Ward --out-dir ward-review

For a status effect, use `status_change` when the capture recorded it at a native tick. For an impact, use `hp_change` or a recorded release cue. If you omit `--fit-start`, the fit starts at the first active effect frame. The default end is the tick of the last active stock frame. Use `--fit-end` to choose a different recorded cue. Both cues need native ticks from the same cast. The fitter reads `battleTPS` or legacy `gameTPS` from capture metadata.

Open **Particle timing fit** in the review page to inspect the playback speed and active particle count. Moving the tick slider seeks to the corresponding stock frame when the capture recorded one. The count follows particle births and deaths, including particles whose opacity is zero. The fit scales the entire recipe until its last death reaches the selected end tick.

![Particle timing panel with a chart and tick slider on a synthetic capture](../../docs/screenshots/particle-timing-fit.png)

Compile `GawCueTiming.cs` alongside `GawParticles.cs` and the optional Unity mesh adapter. Pass the same C# ID to both exports. At runtime, call `GawCueTiming.TrySeconds` with the elapsed ticks since the chosen cue, then sample the effect at the returned time. When the function returns false at or after the end tick, clear or hide the effect. The report records the recipe hash and the stock tick window for review. Test the host and combat outcomes in a private FFIX cast before using the effect in a mod.
