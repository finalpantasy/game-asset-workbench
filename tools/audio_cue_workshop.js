"use strict";
const $ = id => document.getElementById(id);
const phases = ["cast", "charge", "impact", "tail"];
const nativeMarks = ["prepare", "chant", "release", "effect_start", "status_change", "hp_change", "last_active_frame"];
const title = value => value[0].toUpperCase() + value.slice(1);
let recipe = {schema_version: 1, id: "spell", layers: []}, captureTiming = null, busy = false;

function make(tag, text, attrs = {}) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
    return node;
}

function input(label, value, update, attrs = {}) {
    const field = make("input", "", attrs), wrapper = make("label", label);
    field.value = value;
    field.addEventListener("input", () => update(field.value));
    wrapper.append(field);
    return wrapper;
}

function select(label, values, initial, update) {
    const field = make("select", ""), wrapper = make("label", label);
    for (const [key, name] of values) field.append(new Option(name, key));
    field.value = initial;
    field.addEventListener("change", () => update(field.value));
    wrapper.append(field);
    return wrapper;
}

function button(name, run) {
    const control = make("button", name);
    control.addEventListener("click", () => { if (!busy) run(); });
    return control;
}

function unique(prefix, items) {
    let next = items.length + 1;
    while (items.some(item => item.id === prefix + "-" + next)) next++;
    return prefix + "-" + next;
}

function drawLayers() {
    const rows = recipe.layers.map(layer => {
        const row = make("section", "", {class: "layer", "aria-label": layer.id});
        const heading = make("div", "", {class: "layer-title"});
        heading.append(input("Layer ID", layer.id, value => { layer.id = value; }, {maxlength: 64}),
            select("Phase", phases.map(phase => [phase, title(phase)]), layer.phase, value => { layer.phase = value; }),
            input("Offset in samples", layer.offset_samples ?? 0, value => { layer.offset_samples = Number(value); },
                {type: "number", step: 1}),
            button("Remove layer", () => { recipe.layers.splice(recipe.layers.indexOf(layer), 1); drawLayers(); }));
        row.append(heading);
        for (const take of layer.variants) {
            const track = make("div", "", {class: "take"});
            track.append(input("Take ID", take.id, value => { take.id = value; }, {maxlength: 64}),
                input("Audio file", take.clip.file, value => { take.clip.file = value; }, {placeholder: "audio/chime.wav"}),
                input("Gain in dB", take.clip.gain_db ?? 0, value => { take.clip.gain_db = Number(value); },
                    {type: "number", step: ".1", min: -96, max: 24}),
                input("Pan", take.clip.pan ?? 0, value => { take.clip.pan = Number(value); },
                    {type: "number", step: ".1", min: -1, max: 1}),
                button("Remove take", () => { layer.variants.splice(layer.variants.indexOf(take), 1); drawLayers(); }));
            row.append(track);
        }
        row.append(button("Add take", () => {
            layer.variants.push({id: unique("take", layer.variants), clip: {file: ""}});
            drawLayers();
        }));
        return row;
    });
    $("layers").replaceChildren(...rows);
}

function addLayer(phase) {
    recipe.layers.push({id: unique(phase, recipe.layers), phase, variants: [{id: "take-1", clip: {file: ""}}]});
}

function snapshotTiming() {
    if (captureTiming) return captureTiming;
    const markers = {};
    for (const phase of phases) if ($("mark-" + phase).value !== "") markers[phase] = $("mark-" + phase).valueAsNumber;
    return {schema_version: 1, sample_rate: Number($("rate").value), duration_samples: $("duration").valueAsNumber, markers};
}

function showTiming(timing) {
    captureTiming = timing.source ? timing : null;
    $("rate").value = timing.sample_rate;
    $("duration").value = timing.duration_samples;
    for (const phase of phases) $("mark-" + phase).value = timing.markers[phase] ?? "";
    $("rate").disabled = Boolean(captureTiming);
    $("duration").readOnly = Boolean(captureTiming);
    for (const phase of phases) $("mark-" + phase).readOnly = Boolean(captureTiming);
    $("edit-timing").hidden = !captureTiming;
    $("picture").disabled = !captureTiming;
    if (!captureTiming) $("picture").checked = false;
    $("timing-source").textContent = captureTiming ? "Recorded at " + timing.source.frame_rate + " fps" : "";
}

function drawTimeline(result) {
    const {timing, layers} = result;
    const duration = result.sample_frames ?? Math.max(timing.duration_samples, ...layers.map(row => row.start_sample + 1));
    const lanes = phases.map(phase => {
        const lane = make("div", "", {class: "timeline-lane"});
        const rail = make("div", "", {class: "rail", "aria-hidden": "true"});
        if (phase in timing.markers) {
            const marker = make("i", "", {class: "event"});
            marker.style.left = 100 * timing.markers[phase] / duration + "%";
            rail.append(marker);
        }
        for (const layer of layers.filter(row => row.phase === phase)) {
            const clip = make("span", "", {class: layer.mixed === false ? "clip-mark muted" : "clip-mark"});
            clip.style.left = 100 * layer.start_sample / duration + "%";
            clip.style.width = 100 * ((layer.end_sample ?? layer.start_sample + 1) - layer.start_sample) / duration + "%";
            rail.append(clip);
        }
        lane.append(make("span", title(phase)), rail);
        return lane;
    });
    $("timeline").replaceChildren(...lanes);
    $("jump").replaceChildren(...phases.filter(phase => phase in timing.markers).map(phase => button(title(phase), () => {
        const when = timing.markers[phase] / timing.sample_rate;
        for (const player of [$("preview"), $("replay")]) if (!player.hidden) player.currentTime = when;
    })));
    $("played").replaceChildren(...layers.map(layer => make("li",
        layer.id + " / " + layer.variant + " at sample " + layer.start_sample + (layer.mixed === false ? " (muted)" : ""))));
    $("played").hidden = false;
}

async function api(route, data) {
    const response = await fetch(route, {method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(data)});
    const body = await response.json();
    if (!response.ok) throw new Error(body.error || response.statusText);
    return body;
}

function action(id, run) {
    $(id).addEventListener("click", async () => {
        if (busy) return;
        busy = true;
        $(id).disabled = true;
        try { $("status").textContent = await run(); }
        catch (error) { $("status").textContent = error.message; }
        finally { busy = false; $(id).disabled = false; }
    });
}

function request() {
    recipe.id = $("cue-id").value;
    return {recipe, timing: snapshotTiming(), seed: $("seed").valueAsNumber};
}

for (const phase of phases) {
    const marker = input(title(phase) + " sample", "", () => {}, {id: "mark-" + phase, type: "number", min: 0, step: 1});
    $("timing-marks").append(marker);
    const choices = select(title(phase), [["", "Automatic"], ...nativeMarks.map(name => [name, name.replaceAll("_", " ")])],
        "", () => {});
    choices.querySelector("select").id = "anchor-" + phase;
    $("anchor-choices").append(choices);
    addLayer(phase);
}
drawLayers();
$("add-layer").addEventListener("click", () => { if (!busy) { addLayer("impact"); drawLayers(); } });
$("edit-timing").addEventListener("click", () => {
    if (busy || !captureTiming) return;
    const {source, ...timing} = captureTiming;
    showTiming(timing);
});

action("open-timing", async () => {
    showTiming(await api("cue-open-timing", {file: $("timing-file").value}));
    return "Opened timing.";
});
action("save-timing", async () => {
    const value = await api("cue-save-timing", {timing: snapshotTiming(), output: $("timing-file").value});
    return "Saved " + value.file;
});
action("import-capture", async () => {
    const anchors = {};
    for (const phase of phases) if ($("anchor-" + phase).value) anchors[phase] = $("anchor-" + phase).value;
    showTiming(await api("cue-import-ffix", {capture: $("capture").value, sample_rate: Number($("rate").value), anchors}));
    return "Imported recorded timing.";
});
action("open-recipe", async () => {
    recipe = await api("cue-open", {file: $("recipe-file").value});
    $("cue-id").value = recipe.id;
    drawLayers();
    return "Opened " + recipe.id;
});
action("save-recipe", async () => {
    recipe.id = $("cue-id").value;
    const value = await api("cue-save", {recipe, output: $("recipe-file").value});
    return "Saved " + value.file;
});
action("plan", async () => {
    for (const player of [$("preview"), $("replay")]) { player.pause(); player.hidden = true; }
    $("manifest").hidden = true;
    drawTimeline(await api("cue-plan", request()));
    return "Showing selected takes.";
});
action("render", async () => {
    $("status").textContent = "Rendering cue…";
    for (const player of [$("preview"), $("replay")]) player.pause();
    const result = await api("cue-render", {...request(), picture: $("picture").checked});
    drawTimeline(result);
    $("preview").src = result.bundle + "/bounce/master.wav";
    $("preview").hidden = Boolean(result.replay);
    $("replay").hidden = !result.replay;
    if (result.replay) $("replay").src = result.bundle + "/replay.mp4";
    $("manifest").href = result.bundle + "/cue-report.json";
    $("manifest").hidden = false;
    return result.status === "reused" ? "Opened cached cue." : "Cue rendered.";
});
action("compare", async () => {
    $("status").textContent = "Comparing both cue versions…";
    for (const player of [$("preview"), $("replay")]) player.pause();
    const result = await api("cue-compare", {...request(), approved: $("approved").value});
    $("comparison").href = result.comparison;
    $("comparison").hidden = false;
    return result.matched ? "Level-matched comparison ready." : "Comparison ready at rendered levels.";
});
action("export-events", async () => {
    $("status").textContent = "Exporting event layers…";
    const result = await api("cue-export-events", {...request(), output: $("event-folder").value.trim()});
    const count = result.layers.length;
    return `Exported ${count} WAV ${count === 1 ? "layer" : "layers"} and event-cue.json to ${result.bundle}.`;
});
$("preview").addEventListener("play", () => $("replay").pause());
$("replay").addEventListener("play", () => $("preview").pause());
