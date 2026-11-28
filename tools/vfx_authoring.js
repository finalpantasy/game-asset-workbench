// Inlined into the Workshop editor after its state and layer controls.
const timingInputs = ["name", "start", "duration", "burst", "rate", "life-min", "life-max", "x", "y", "z"]
    .map(name => $("emitter-" + name));
const curveGraph = $("curve-graph");
const curveContext = curveGraph.getContext("2d");

function timelineInterval(className, start, end) {
    const bar = document.createElement("span");
    bar.className = className;
    bar.style.left = 100 * start / effect.duration + "%";
    bar.style.width = 100 * Math.max(0, end - start) / effect.duration + "%";
    return bar;
}

function refreshTimeline() {
    const lastDeath = recipe.emitters.map(layer => layer.start ?? 0);
    for (const p of effect.particles) {
        lastDeath[p.layer] = Math.max(lastDeath[p.layer], p.birth + p.life);
    }
    $("timeline-end").value = effect.duration + " s";
    $("add-emitter").disabled = recipe.emitters.length >= effect.limits.emitters;
    $("remove-emitter").disabled = recipe.emitters.length === 1;
    const rows = recipe.emitters.map((layer, index) => {
        const start = layer.start ?? 0;
        const row = document.createElement("div");
        row.className = "timeline-row";
        const name = document.createElement("button");
        name.className = "timeline-name";
        name.textContent = layer.name;
        name.title = layer.name;
        function selectLayer() {
            settings.value = index;
            editFields();
        }
        name.addEventListener("click", selectLayer);
        const track = document.createElement("button");
        track.className = "timeline-track";
        track.setAttribute("aria-label", "Seek " + layer.name);
        track.title = start.toFixed(3) + " s to " + lastDeath[index].toFixed(3) + " s";
        const emission = timelineInterval("timeline-emission", start, start + (layer.rate > 0 ? layer.duration : 0));
        emission.hidden = !layer.burst && !(layer.rate > 0 && layer.duration > 0);
        track.append(timelineInterval("timeline-life", start, lastDeath[index]), emission);
        track.addEventListener("click", (event) => {
            const rect = track.getBoundingClientRect();
            seekTo(event.detail ? (event.clientX - rect.left) / rect.width * effect.duration : start);
            selectLayer();
        });
        row.append(name, track);
        return row;
    });
    $("timeline-rows").replaceChildren(...rows);
}

function showTiming(index) {
    const layer = layerAt(index);
    const values = [layer.name, layer.start ?? 0, layer.duration, layer.burst ?? 0, layer.rate ?? 0,
        ...layer.life, ...(layer.position ?? [0, 0, 0])];
    timingInputs.forEach((input, i) => { input.value = values[i]; });
    $("emitter-start").max = effect.duration;
    $("emitter-duration").max = effect.duration;
    $("emitter-burst").max = effect.limits.particles;
    $("emitter-origin").hidden = Boolean(layer.track);
    for (const input of timingInputs.slice(-3)) input.disabled = Boolean(layer.track);
    $("timing-status").value = "";
    for (const [i, button] of [...$("timeline-rows").querySelectorAll(".timeline-name")].entries()) {
        button.setAttribute("aria-pressed", String(i === index));
    }
}

function scaledTrack(layer, duration) {
    if (duration === layer.duration) return layer.track;
    const last = layer.track.length - 1;
    const keys = layer.track.map(([age, ...point], index) => [
        index === last ? duration : age * duration / layer.duration,
        ...point,
    ]);
    if (keys.some(([age], index) => index > 0 && age - keys[index - 1][0] < .001)) {
        throw new Error("The moving emitter needs at least 0.001 s between waypoints.");
    }
    return keys;
}

function applyEmitters(emitters, index, changeLayerState) {
    const baked = VfxBirths.compile({...recipe, emitters}, effect.limits.particles);
    recipe.emitters = emitters;
    effect.layers = baked.layers;
    effect.particles = baked.particles;
    changeLayerState?.();
    bounds = VfxRender.bounds(effect);
    gpuFrame = null;
    refreshLayerControls(index);
}

$("timing-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const index = Number(settings.value);
    const layer = layerAt(index);
    const [name, ...numbers] = timingInputs;
    const [start, duration, burst, rate, low, high, ...position] = numbers.map(input => input.valueAsNumber);
    try {
        if (start + duration > effect.duration + 1e-9) throw new Error("Emission extends past the end of the effect.");
        if (low > high) throw new Error("Min life must be at most max life.");
        const emitters = [...recipe.emitters];
        if (emitters.some((item, i) => i !== index && item.name === name.value)) {
            throw new Error("Use a unique layer name.");
        }
        const next = {...layer, name: name.value, start, duration, burst, rate, life: [low, high]};
        if (layer.track) next.track = scaledTrack(layer, duration);
        else next.position = position;
        emitters[index] = next;
        applyEmitters(emitters, index);
        $("timing-status").value = "Timing applied.";
    } catch (error) {
        $("timing-status").value = error.message;
    }
});

$("add-emitter").addEventListener("click", () => {
    const index = recipe.emitters.length;
    const names = new Set(recipe.emitters.map(layer => layer.name));
    let suffix = 1;
    while (names.has("layer-" + suffix)) suffix++;
    const duration = Math.min(.30, effect.duration);
    const start = Math.min(Math.round(time * 1000) / 1000, effect.duration - duration);
    const layer = {
        name: "layer-" + suffix, start, duration, burst: 12, rate: 20,
        life: [.32, .56], color: ["#fcda92", "#fd8250"], size: .024, trail: .06,
        position: [0, .8, 0], radius: .08, speed: [.3, 1], velocity: [.55, .85, 0], gravity: [0, -1.6, 0],
    };
    $("timing-editor").open = true;
    try {
        applyEmitters([...recipe.emitters, layer], index, () => {
            visible.push(true);
            originalCurves.push(null);
            customCurves.push(null);
            curveChoices.push("default");
        });
        $("emitter-name").focus();
    } catch (error) {
        $("timing-status").value = error.message;
    }
});

$("remove-emitter").addEventListener("click", () => {
    const index = Number(settings.value);
    const emitters = recipe.emitters.filter((_, i) => i !== index);
    try {
        applyEmitters(emitters, Math.min(index, emitters.length - 1), () => {
            for (const values of [visible, originalCurves, customCurves, curveChoices]) values.splice(index, 1);
        });
        $("timing-status").value = "Layer removed.";
    } catch (error) {
        $("timing-status").value = error.message;
    }
});

function updateCurveChoice(index) {
    $("envelope").querySelector('option[value="recipe"]').disabled = !originalCurves[index];
    $("envelope").querySelector('option[value="custom"]').disabled = !customCurves[index];
    $("envelope").value = curveChoices[index];
}

function applyEnvelope(index, choice, envelope) {
    curveChoices[index] = choice;
    const layer = layerAt(index);
    if (envelope) layer.envelope = envelope;
    else delete layer.envelope;
    bounds = VfxRender.bounds(effect);
    gpuFrame = null;
    updateCurveChoice(index);
    showCurveKeys();
}

$("envelope").addEventListener("input", () => {
    const choice = $("envelope").value, index = Number(settings.value);
    const source = {recipe: originalCurves[index], custom: customCurves[index], ...curves};
    applyEnvelope(index, choice, source[choice]);
});

function curveMaximum() {
    return $("curve-channel").value === "size" ? 4 : 1;
}

function showCurveKeys() {
    const channel = $("curve-channel").value;
    const authored = layerAt(Number(settings.value)).envelope?.[channel];
    const defaults = channel === "size" ? [[0, 1], [1, 1]] :
        Array.from({length: 9}, (_, i) => [i / 8, (1 - i / 8) ** 2]);
    drawCurveRows(authored ?? defaults);
    $("curve-status").value = "";
}

function drawCurveRows(keys) {
    const high = curveMaximum();
    const rows = keys.map(([age, value], index) => {
        const endpoint = index === 0 || index === keys.length - 1;
        const row = document.createElement("div");
        row.className = "curve-row";
        const makeInput = (label, max, number) => {
            const input = document.createElement("input");
            input.type = "number";
            input.min = 0;
            input.max = max;
            input.step = "any";
            input.required = true;
            input.value = number;
            input.setAttribute("aria-label", label + " " + (index + 1));
            return input;
        };
        const ageInput = makeInput("Key age", 1, age);
        ageInput.readOnly = endpoint;
        row.append(ageInput, makeInput("Key value", high, value));
        if (!endpoint) {
            const remove = document.createElement("button");
            remove.textContent = "×";
            remove.setAttribute("aria-label", "Remove key " + (index + 1));
            remove.dataset.removeKey = index;
            row.append(remove);
        }
        return row;
    });
    $("curve-keys").replaceChildren(...rows);
    updateCurveGraph();
}

function curveDraft() {
    const keys = [...$("curve-keys").children].map(row => [...row.querySelectorAll("input")]);
    if (keys.some(row => row.some(input => !input.validity.valid || !Number.isFinite(input.valueAsNumber)))) return null;
    const points = keys.map(row => row.map(input => input.valueAsNumber));
    return points.every(([age], i) => i === 0 || age > points[i - 1][0]) ? points : null;
}

function updateCurveGraph() {
    const keys = curveDraft();
    $("apply-curve").disabled = !keys;
    $("add-curve-key").disabled = !keys || keys.length === 16;
    for (const button of $("curve-keys").querySelectorAll("button")) button.disabled = !keys;
    const {width, height} = curveGraph;
    const high = curveMaximum();
    curveContext.clearRect(0, 0, width, height);
    curveContext.strokeStyle = "#344248";
    curveContext.lineWidth = 1;
    curveContext.beginPath();
    for (const fraction of [.25, .5, .75]) {
        const x = width * fraction, y = height * fraction;
        curveContext.moveTo(x, 0);
        curveContext.lineTo(x, height);
        curveContext.moveTo(0, y);
        curveContext.lineTo(width, y);
    }
    curveContext.stroke();
    if (!keys) return;
    const plot = keys.map(([age, value]) => [4 + age * (width - 8), height - 4 - value / high * (height - 8)]);
    curveContext.strokeStyle = curveContext.fillStyle = "#9de9d2";
    curveContext.lineWidth = 2;
    curveContext.beginPath();
    curveContext.moveTo(...plot[0]);
    for (const point of plot.slice(1)) curveContext.lineTo(...point);
    curveContext.stroke();
    for (const [x, y] of plot) {
        curveContext.beginPath();
        curveContext.arc(x, y, 3, 0, Math.PI * 2);
        curveContext.fill();
    }
}

$("curve-channel").addEventListener("change", showCurveKeys);
$("curve-keys").addEventListener("input", () => {
    updateCurveGraph();
    $("curve-status").value = curveDraft() ? "" : "Use increasing ages and values inside the channel range.";
});
$("curve-keys").addEventListener("click", (event) => {
    const index = event.target.dataset.removeKey;
    if (index === undefined) return;
    const keys = curveDraft();
    keys.splice(Number(index), 1);
    drawCurveRows(keys);
    $("add-curve-key").focus();
});
$("add-curve-key").addEventListener("click", () => {
    const keys = curveDraft();
    let gap = 1;
    for (let i = 2; i < keys.length; i++) {
        if (keys[i][0] - keys[i - 1][0] > keys[gap][0] - keys[gap - 1][0]) gap = i;
    }
    const [a, b] = [keys[gap - 1], keys[gap]];
    keys.splice(gap, 0, a.map((value, axis) => (value + b[axis]) / 2));
    drawCurveRows(keys);
    $("curve-keys").children[gap].querySelector("input").focus();
});
$("apply-curve").addEventListener("click", () => {
    const index = Number(settings.value), channel = $("curve-channel").value;
    const keys = curveDraft();
    const envelope = {...layerAt(index).envelope, [channel]: keys};
    customCurves[index] = envelope;
    applyEnvelope(index, "custom", envelope);
    $("curve-status").value = "Curve applied.";
});
