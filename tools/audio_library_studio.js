"use strict";
const $ = id => document.getElementById(id);
const cache = new Map();
const maximumClips = 16;
let rate = 48000, clips = [], master = {}, loop = null;
let offset = 0, selected = -1, queryTimer, requestId = 0, busy = false;
let context, monitor, analyser, graph = [], startClock = null, playhead = 0, stopFrame = 0, animation, requestCount = 0;
let cursorStart = 0, gesture, decodeQueue = Promise.resolve(), loadingGeneration = 0;
let past = [], future = [], savedSignature;
const meterData = new Float32Array(256);
const preview = $("preview");
const waveform = window.WaveSurfer?.create({container: "#waveform", height: 42, waveColor: "#719bb0",
    progressColor: "#9ee1cc", cursorColor: "#f8e5ac", barWidth: 2, barGap: 1, interact: true, dragToSeek: true});
let waveformRequest = 0;
waveform?.on("interaction", time => { if (Number.isFinite(preview.duration)) preview.currentTime = time; });
preview.addEventListener("timeupdate", () => {
    if (waveform && !$("waveform").hidden) waveform.setTime(preview.currentTime);
});
const project = () => "mix-" + new Date().toISOString().slice(0, 19).replace(/[T:]/g, "-");
const status = message => { $("status").textContent = message; };
$("session").value = project();

async function api(route, data) {
    const response = await fetch(route, data === undefined ? {} : {
        method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(data)
    });
    const body = await response.json();
    if (!response.ok) throw new Error(body.error || response.statusText);
    return body;
}

async function library() {
    const request = ++requestId;
    const params = new URLSearchParams({q: $("search").value, library: $("library").value, offset});
    const data = await api("catalog?" + params);
    if (request !== requestId) return;
    const current = $("library").value;
    const labels = Object.fromEntries(data.libraries.map(entry => [entry.id, entry.label]));
    $("library").replaceChildren(new Option("All libraries", ""), ...data.libraries.map(entry =>
        new Option(entry.label + (entry.online ? "" : " (offline)"), entry.id)));
    $("library").value = current;
    $("results").replaceChildren(...data.results.map(row => {
        const item = document.createElement("div");
        item.className = "asset";
        const label = document.createElement("div"), title = document.createElement("div"), meta = document.createElement("small");
        const name = row.path.split("/").at(-1);
        title.className = "asset-name";
        title.textContent = name;
        title.title = row.path;
        meta.textContent = (labels[row.library] || row.library) +
            (row.seconds === null ? "" : " · " + row.seconds.toFixed(2) + " s");
        label.append(title, meta);
        const previewButton = document.createElement("button");
        previewButton.textContent = "Preview";
        previewButton.setAttribute("aria-label", "Preview " + name);
        previewButton.addEventListener("click", () => {
            pause();
            $("preview-name").textContent = name;
            const url = "audio/" + row.id, request = ++waveformRequest;
            $("waveform").hidden = true;
            preview.src = url;
            preview.play().catch(error => { if (request === waveformRequest) status(error.message); });
            if (waveform && row.size <= 24 * 1024 ** 2) {
                waveform.load(url).then(() => {
                    if (request === waveformRequest) {
                        $("waveform").hidden = false;
                        waveform.setTime(preview.currentTime);
                    }
                }).catch(() => {});
            }
        });
        const add = document.createElement("button");
        add.textContent = "Add";
        add.setAttribute("aria-label", "Add " + name);
        add.addEventListener("click", () => {
            if (clips.length >= maximumClips) { status("The mixer accepts up to 16 clips."); return; }
            pause();
            const clip = {source: {id: row.id, url: "audio/" + row.id, bytes: row.size,
                seconds: row.seconds, samples: row.rate === rate && row.seconds !== null ? Math.round(row.seconds * rate) : null},
                name: name.slice(0, 80), at_sample: 0, in_sample: 0, out_sample: null, gain_db: 0, pan: 0,
                fade_in_samples: 0, fade_out_samples: 0, mute: false, solo: false, eq: []};
            clips.push(clip);
            select(clips.length - 1);
            checkpoint();
            loadWaveforms();
        });
        item.append(label, previewButton, add);
        return item;
    }));
    $("counter").value = data.total ? (offset + 1) + "–" + (offset + data.results.length) + " of " + data.total : "0 assets";
    $("previous").disabled = offset === 0;
    $("next").disabled = offset + data.results.length >= data.total;
    $("sync-state").value = data.libraries.length + (data.libraries.length === 1 ? " library" : " libraries");
}

function refresh() { library().catch(error => status(error.message)); }
$("search").addEventListener("input", () => { offset = 0; clearTimeout(queryTimer); queryTimer = setTimeout(refresh, 160); });
$("library").addEventListener("change", () => { offset = 0; refresh(); });
$("previous").addEventListener("click", () => { offset = Math.max(0, offset - 100); refresh(); });
$("next").addEventListener("click", () => { offset += 100; refresh(); });

async function sync(route, data) {
    if (busy) return;
    pause();
    setBusy(true);
    try {
        const report = await api(route, data);
        invalidateMedia();
        status(report.assets + " assets · " + report.added + " added · " + report.changed + " changed · " + report.removed + " removed");
        offset = 0;
        await library();
    } catch (error) { status(error.message); }
    finally { setBusy(false); }
}
$("sync").addEventListener("click", () => sync("sync", {}));
$("add-library").addEventListener("click", () => sync("add", {
    id: $("new-id").value, label: $("new-label").value, directory: $("new-path").value
}));

const secondsFields = {at: "at_sample", in: "in_sample", out: "out_sample", fadein: "fade_in_samples", fadeout: "fade_out_samples"};
const numberFields = {gain: "gain_db", pan: "pan"};
const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
const fmt = sample => Number((sample / rate).toFixed(9));
const mediaKey = clip => clip.source.file ?? clip.source.id;
const limit = () => rate * 1800;
const sourceSamples = clip => clip.source.samples ?? cache.get(mediaKey(clip))?.buffer?.length ?? null;
const nominalEnd = clip => clip.out_sample ?? sourceSamples(clip) ??
    (clip.source.seconds === null ? clip.in_sample + rate : Math.round(clip.source.seconds * rate));
const nominalLength = clip => nominalEnd(clip) - clip.in_sample;
const leftEdge = clip => clip.window?.start_sample ?? 0;
const rightEdge = clip => clip.window?.end_sample ?? nominalLength(clip);
const clipEnd = clip => clip.at_sample + Math.max(0, rightEdge(clip) - leftEdge(clip));
const length = () => Math.max(0, ...clips.map(clipEnd));
const audible = clip => !clip.mute && (clip.solo || !clips.some(row => row.solo));
const visibleSpan = () => Math.max(1, Math.ceil(length() / 2 ** Number($("zoom").value)));

function serialize(clip) {
    const {source, ...settings} = clip;
    return source.file ? {...settings, file: source.file} : {...settings, id: source.id};
}

function signature() { return JSON.stringify({clips: clips.map(serialize), master, loop, rate}); }
function snapshot() { return {signature: signature(), clips: structuredClone(clips), loop: structuredClone(loop), selected}; }

function checkpoint() {
    const next = snapshot();
    if (past.at(-1)?.signature !== next.signature) {
        past.push(next);
        if (past.length > 61) past.shift();
        future = [];
    }
    buttons();
}

function restore(from, to, take) {
    if (!take) return;
    pause();
    to.push(from.pop());
    clips = structuredClone(take.clips);
    loop = structuredClone(take.loop);
    showRange();
    select(take.selected);
}

$("undo").addEventListener("click", () => restore(past, future, past.at(-2)));
$("redo").addEventListener("click", () => {
    const take = future.pop();
    if (!take) return;
    pause();
    past.push(take);
    clips = structuredClone(take.clips);
    loop = structuredClone(take.loop);
    showRange();
    select(take.selected);
});

function setRangeInput(id, value) { $(id).value = value; }
function showRange() {
    setRangeInput("range-in", loop?.start_sample ?? 0);
    setRangeInput("range-out", loop?.end_sample ?? length());
    $("use-loop").checked = Boolean(loop);
}

function resetProject(spec, sources, name) {
    pause();
    invalidateMedia();
    if (context && rate !== spec.sample_rate) {
        context.close().catch(() => {});
        context = null;
        monitor = null;
        analyser = null;
    }
    rate = spec.sample_rate;
    clips = spec.tracks.map(({file, ...settings}, i) => ({...settings, source: {...sources[i],
        file, url: "media/" + encodeURIComponent(name) + "/" + i}}));
    master = spec.master;
    loop = spec.loop;
    playhead = cursorStart = 0;
    $("zoom").value = 0;
    $("take-rate").value = (rate / 1000) + " kHz";
    $("session").value = project();
    $("bounce-link").hidden = true;
    showRange();
    select(clips.length ? 0 : -1);
    past = [snapshot()];
    future = [];
    savedSignature = signature();
    buttons();
    loadWaveforms();
}

async function revisions(selectedName = $("revisions").value) {
    const {sessions} = await api("revisions");
    $("revisions").replaceChildren(new Option("Saved sessions", ""), ...sessions.map(name => new Option(name, name)));
    $("revisions").value = sessions.includes(selectedName) ? selectedName : "";
    buttons();
}

function mayReplace() {
    return signature() === savedSignature || window.confirm("Leave the unsaved arrangement?");
}

$("revisions").addEventListener("change", buttons);
$("open").addEventListener("click", async () => {
    const name = $("revisions").value;
    if (busy || !name || !mayReplace()) return;
    setBusy(true);
    try {
        const data = await api("open?" + new URLSearchParams({name}));
        resetProject(data.session, data.sources, name);
        status("Opened " + name + ".");
    } catch (error) { status(error.message); }
    finally { setBusy(false); }
});
$("new").addEventListener("click", () => {
    if (!busy && mayReplace()) {
        resetProject({sample_rate: 48000, tracks: [], master: {}, loop: null}, [], "");
        $("revisions").value = "";
        buttons();
        status("New arrangement.");
    }
});

function drawWave(canvas, clip, from, to) {
    const audio = cache.get(mediaKey(clip));
    if (!audio?.peaks) return;
    const {peaks, buffer} = audio;
    const ctx = canvas.getContext("2d");
    const center = canvas.height / 2;
    ctx.strokeStyle = "#a7d6e4";
    ctx.beginPath();
    if (to - from <= canvas.width) {
        const channels = Array.from({length: buffer.numberOfChannels}, (_, ch) => buffer.getChannelData(ch));
        for (const samples of channels) {
            ctx.moveTo(0, center - clamp(samples[from] ?? 0, -1, 1) * center);
            for (let sample = from; sample < to; sample++) {
                ctx.lineTo((sample - from + .5) * canvas.width / (to - from),
                    center - clamp(samples[sample] ?? 0, -1, 1) * center);
            }
        }
    } else {
        for (let x = 0; x < canvas.width; x++) {
            const index = clamp(Math.floor((from + (to - from) * x / canvas.width) * peaks.length / buffer.length), 0, peaks.length - 1);
            const peak = Math.min(1, peaks[index]);
            ctx.moveTo(x, center - peak * center);
            ctx.lineTo(x, center + peak * center);
        }
    }
    ctx.stroke();
}

function drawTracks() {
    if (gesture) return;
    const span = visibleSpan();
    const maxStart = Math.max(0, length() - span);
    cursorStart = clamp(cursorStart, 0, maxStart);
    $("view-start").hidden = maxStart === 0;
    $("view-start").max = maxStart;
    $("view-start").value = cursorStart;
    $("begin").textContent = (cursorStart / rate).toFixed(3) + " s";
    $("end").textContent = ((cursorStart + (length() ? span : 0)) / rate).toFixed(3) + " s";
    $("seek").max = Math.max(1, length());
    $("frame").max = $("seek").max;
    const rangeIn = clamp($("range-in").valueAsNumber, cursorStart, cursorStart + span);
    const rangeOut = clamp($("range-out").valueAsNumber, cursorStart, cursorStart + span);
    $("clips").replaceChildren(...clips.map((clip, index) => {
        const button = document.createElement("button"), text = document.createElement("small");
        const lane = document.createElement("span"), marker = document.createElement("span");
        button.className = "clip";
        button.setAttribute("aria-pressed", String(index === selected));
        button.addEventListener("click", () => { select(index); $("clips").children[index]?.focus(); });
        text.textContent = clip.name;
        text.title = clip.name;
        lane.className = "clip-lane";
        const visibleStart = Math.max(cursorStart, clip.at_sample);
        const visibleEnd = Math.min(cursorStart + span, clipEnd(clip));
        if (visibleStart < visibleEnd) {
            const region = document.createElement("span"), canvas = document.createElement("canvas");
            region.className = "clip-region" + (audible(clip) ? "" : " quiet");
            region.style.left = 100 * (visibleStart - cursorStart) / span + "%";
            region.style.width = 100 * (visibleEnd - visibleStart) / span + "%";
            canvas.width = 480;
            canvas.height = 36;
            canvas.setAttribute("aria-hidden", "true");
            const origin = clip.in_sample + leftEdge(clip) - clip.at_sample;
            drawWave(canvas, clip, visibleStart + origin, visibleEnd + origin);
            region.append(canvas);
            for (const side of ["left", "right"]) {
                if ((side === "left" && visibleStart !== clip.at_sample) ||
                    (side === "right" && visibleEnd !== clipEnd(clip))) continue;
                const handle = document.createElement("span");
                handle.className = "edge " + side;
                handle.dataset.edge = side;
                region.append(handle);
            }
            region.addEventListener("pointerdown", event => startDrag(event, index, lane, region));
            lane.append(region);
        }
        if ($("range").open && rangeIn < rangeOut) {
            const guide = document.createElement("span");
            guide.className = "range-guide";
            guide.style.left = 100 * (rangeIn - cursorStart) / span + "%";
            guide.style.width = 100 * (rangeOut - rangeIn) / span + "%";
            lane.append(guide);
        }
        marker.className = "playhead";
        lane.append(marker);
        button.append(text, lane);
        return button;
    }));
    $("empty").hidden = clips.length > 0;
    buttons();
    clock();
}

function select(index) {
    selected = clips[index] ? index : -1;
    const clip = clips[selected];
    $("inspector").hidden = !clip;
    if (clip) {
        $("clip-name").value = clip.name;
        for (const [input, field] of Object.entries(secondsFields)) $("clip-" + input).value = clip[field] === null ? "" : fmt(clip[field]);
        for (const [input, field] of Object.entries(numberFields)) $("clip-" + input).value = clip[field];
        $("clip-left").value = leftEdge(clip);
        $("clip-right").value = clip.window?.end_sample ?? "";
        for (const key of ["mute", "solo"]) $("clip-" + key).checked = clip[key];
    }
    drawTracks();
}

function buttons() {
    for (const id of ["sync", "add-library", "new"]) $(id).disabled = busy;
    for (const id of ["save", "bounce"]) $(id).disabled = busy || !clips.length;
    $("open").disabled = busy || !$("revisions").value;
    $("undo").disabled = busy || past.length < 2;
    $("redo").disabled = busy || !future.length;
    $("duplicate").disabled = clips.length >= maximumClips;
    $("play").disabled = !clips.length;
    $("play-range").disabled = !clips.length;
    $("stop").disabled = startClock === null && playhead === 0;
}

function setBusy(value) { busy = value; buttons(); }

function canSplit() {
    const clip = clips[selected];
    return clip && (clip.out_sample !== null || sourceSamples(clip) !== null || clip.window?.end_sample != null) &&
        clip.at_sample < playhead && playhead < clipEnd(clip) && clips.length < maximumClips;
}
$("split").addEventListener("click", () => {
    if (!canSplit()) return;
    const point = playhead;
    pause();
    const clip = clips[selected], right = rightEdge(clip);
    const cut = leftEdge(clip) + point - clip.at_sample;
    const tail = {...clip, at_sample: point, window: {start_sample: cut, end_sample: right}};
    clip.window = {start_sample: leftEdge(clip), end_sample: cut};
    clips.splice(selected + 1, 0, tail);
    select(selected + 1);
    checkpoint();
    status("Split at sample " + point + ".");
});

function snap(value) {
    const step = Math.max(1, Math.round(Number($("snap").value) * rate));
    return Math.round(value / step) * step;
}

function startDrag(event, index, lane, region) {
    if (event.button !== 0 || gesture) return;
    event.preventDefault();
    pause();
    const clip = clips[index];
    const edge = event.target.dataset.edge;
    if (edge && clip.out_sample === null && sourceSamples(clip) === null && clip.window?.end_sample == null) {
        status("Load this clip's waveform before trimming its edge.");
        return;
    }
    gesture = {index, region, edge, pointer: event.pointerId, x: event.clientX, width: lane.clientWidth,
        span: visibleSpan(), at: clip.at_sample, left: leftEdge(clip), right: rightEdge(clip), clip, moved: false};
    region.setPointerCapture(event.pointerId);
}
window.addEventListener("pointermove", event => {
    if (!gesture || gesture.pointer !== event.pointerId) return;
    const {x, width, span, at, left, right, clip, edge, region} = gesture;
    if (!gesture.moved && Math.abs(event.clientX - x) < 3) return;
    gesture.moved = true;
    const delta = (event.clientX - x) * span / width;
    let placement = at, start = left, stop = right;
    if (edge === "left") {
        start = clamp(left + snap(at + delta) - at, Math.max(0, left - at), right - 1);
        placement = at + start - left;
    } else if (edge === "right") {
        stop = clamp(left + snap(at + right - left + delta) - at, left + 1,
            Math.min(nominalLength(clip), left + limit() - at));
    } else {
        placement = clamp(snap(at + delta), 0, limit() - (right - left));
    }
    gesture.result = {placement, start, stop};
    region.style.left = 100 * (placement - cursorStart) / span + "%";
    region.style.width = 100 * (stop - start) / span + "%";
});
function endDrag(event) {
    if (!gesture || gesture.pointer !== event.pointerId) return;
    const {result, edge, clip, index} = gesture;
    gesture = null;
    if (event.type === "pointerup" && result) {
        clip.at_sample = result.placement;
        if (edge) clip.window = {start_sample: result.start, end_sample: result.stop};
    }
    select(index);
    $("clips").children[index]?.focus();
    checkpoint();
}
window.addEventListener("pointerup", endDrag);
window.addEventListener("pointercancel", endDrag);

$("clip-name").addEventListener("input", event => {
    if (event.target.value.trim()) { clips[selected].name = event.target.value; drawTracks(); }
});
for (const [inputId, field] of Object.entries({...secondsFields, ...numberFields})) {
    $("clip-" + inputId).addEventListener("input", event => {
        const input = event.target;
        if (!input.validity.valid || (inputId !== "out" && input.value === "")) return;
        const isTime = inputId in secondsFields;
        if (isTime) pause();
        clips[selected][field] = input.value === "" ? null :
            isTime ? Math.round(input.valueAsNumber * rate) : input.valueAsNumber;
        updateGains();
        drawTracks();
    });
    $("clip-" + inputId).addEventListener("change", checkpoint);
}
$("clip-name").addEventListener("change", checkpoint);
for (const side of ["left", "right"]) $("clip-" + side).addEventListener("change", event => {
    const input = event.target;
    if (!input.validity.valid) return;
    pause();
    const clip = clips[selected];
    const start = side === "left" ? input.valueAsNumber || 0 : leftEdge(clip);
    const stop = side === "right" ? (input.value === "" ? null : input.valueAsNumber) : (clip.window?.end_sample ?? null);
    clip.window = {start_sample: start, end_sample: stop};
    drawTracks();
    checkpoint();
});
for (const key of ["mute", "solo"]) $("clip-" + key).addEventListener("input", event => {
    clips[selected][key] = event.target.checked;
    updateGains();
    drawTracks();
    checkpoint();
});
$("remove").addEventListener("click", () => {
    pause();
    clips.splice(selected, 1);
    select(Math.min(selected, clips.length - 1));
    checkpoint();
});
$("duplicate").addEventListener("click", () => {
    if (clips.length >= maximumClips) return;
    pause();
    const copy = {...clips[selected], name: clips[selected].name.slice(0, 75) + " copy"};
    clips.splice(selected + 1, 0, copy);
    select(selected + 1);
    checkpoint();
});

function validation() {
    for (const clip of clips) {
        const left = leftEdge(clip), right = rightEdge(clip), span = nominalLength(clip);
        if (span <= 0 || (sourceSamples(clip) !== null && nominalEnd(clip) > sourceSamples(clip)) ||
            left < 0 || right <= left || right > span ||
            Math.max(clip.fade_in_samples, clip.fade_out_samples) > span || clipEnd(clip) > limit()) {
            throw new Error("Check the source, edit window, fades, and placement for " + clip.name + ".");
        }
    }
    if (!clips.some(audible)) throw new Error("Unmute or solo an audible clip.");
    if (loop && loop.end_sample > length()) throw new Error("The game loop ends after the arrangement.");
}

function clock() {
    const displayed = clamp(playhead, 0, length());
    $("clock").value = (displayed / rate).toFixed(3) + " s";
    if (document.activeElement !== $("seek")) $("seek").value = displayed;
    if (document.activeElement !== $("frame")) $("frame").value = displayed;
    const ratio = (displayed - cursorStart) / visibleSpan();
    for (const marker of $("clips").querySelectorAll(".playhead")) {
        marker.hidden = ratio < 0 || ratio > 1;
        marker.style.left = ratio * 100 + "%";
    }
    $("split").disabled = busy || !canSplit();
}

function pause() {
    requestCount++;
    if (startClock !== null) {
        playhead = clamp(Math.round((context.currentTime - startClock) * rate), 0, stopFrame);
        if ($("status").textContent === "Live arrangement playback") status("Playback paused.");
    }
    startClock = null;
    for (const {source, nodes} of graph) {
        source.stop();
        for (const node of nodes) node.disconnect();
    }
    graph = [];
    cancelAnimationFrame(animation);
    $("play").textContent = "Play mix";
    $("meter").value = 0;
    buttons();
    clock();
}

function follow() {
    if (startClock === null) return;
    playhead = clamp(Math.round((context.currentTime - startClock) * rate), 0, stopFrame);
    clock();
    analyser.getFloatTimeDomainData(meterData);
    $("meter").value = Math.min(1, Math.max(...meterData.map(Math.abs)));
    if (playhead >= stopFrame) {
        pause();
        status("Playback ended.");
        return;
    }
    animation = requestAnimationFrame(follow);
}

function setPosition(frame) {
    const resume = startClock !== null;
    pause();
    playhead = clamp(Math.round(frame), 0, length());
    if (playhead < cursorStart || playhead > cursorStart + visibleSpan()) {
        cursorStart = playhead - Math.floor(visibleSpan() / 2);
        drawTracks();
    }
    clock();
    if (resume) play();
}
$("frame").addEventListener("change", event => {
    if (Number.isFinite(event.target.valueAsNumber)) setPosition(event.target.valueAsNumber);
});
$("seek").addEventListener("change", event => setPosition(event.target.valueAsNumber));
$("view-start").addEventListener("input", event => { cursorStart = event.target.valueAsNumber; drawTracks(); });
$("zoom").addEventListener("input", () => {
    cursorStart = playhead - Math.floor(visibleSpan() / 2);
    drawTracks();
});

function range() {
    const start = $("range-in").valueAsNumber, end = $("range-out").valueAsNumber;
    if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || end - start < 2 || end > length()) {
        throw new Error("Choose a range of at least two samples inside the arrangement.");
    }
    return {start_sample: start, end_sample: end};
}
function saveRange() {
    try {
        loop = $("use-loop").checked ? range() : null;
        checkpoint();
    } catch (error) {
        $("use-loop").checked = Boolean(loop);
        status(error.message);
    }
}
$("mark-in").addEventListener("click", () => {
    setRangeInput("range-in", playhead);
    if ($("use-loop").checked) saveRange();
    drawTracks();
});
$("mark-out").addEventListener("click", () => {
    setRangeInput("range-out", playhead);
    if ($("use-loop").checked) saveRange();
    drawTracks();
});
for (const id of ["range-in", "range-out"]) $(id).addEventListener("change", () => {
    if ($("use-loop").checked) saveRange();
    drawTracks();
});
$("range").addEventListener("toggle", drawTracks);
$("use-loop").addEventListener("change", saveRange);
$("play-range").addEventListener("click", () => {
    try {
        const selection = range();
        pause();
        play(selection);
    } catch (error) { status(error.message); }
});

const db = value => 10 ** (value / 20);
function panner(channels) {
    const set = (param, value, initial) => initial ? param.value = value : param.setTargetAtTime(value, context.currentTime, .008);
    if (channels === 1) {
        const node = context.createStereoPanner();
        node.connect(monitor);
        return {input: node, nodes: [node], set: (value, initial) => set(node.pan, value, initial)};
    }
    const split = context.createChannelSplitter(2), output = context.createChannelMerger(2);
    const left = context.createGain(), right = context.createGain();
    split.connect(left, 0); split.connect(right, 1);
    left.connect(output, 0, 0); right.connect(output, 0, 1);
    output.connect(monitor);
    return {input: split, nodes: [split, left, right, output], set: (value, initial) => {
        set(left.gain, Math.cos(Math.max(0, value) * Math.PI / 2), initial);
        set(right.gain, Math.cos(Math.max(0, -value) * Math.PI / 2), initial);
    }};
}

function updateGains() {
    if (!context) return;
    for (const {clip, pan, level} of graph) {
        level.gain.setTargetAtTime(audible(clip) ? db(clip.gain_db) : 0, context.currentTime, .008);
        pan.set(clip.pan, false);
    }
}

function audioContext() {
    if (!context) {
        context = new AudioContext({sampleRate: rate});
        monitor = context.createGain();
        analyser = context.createAnalyser();
        analyser.fftSize = 256;
        monitor.gain.value = Number($("monitor").value);
        monitor.connect(analyser);
        analyser.connect(context.destination);
    }
    return context;
}

function waveformPeaks(buffer) {
    const width = Math.max(1, Math.ceil(buffer.length / 4096));
    const peaks = new Float32Array(Math.ceil(buffer.length / width));
    for (let ch = 0; ch < buffer.numberOfChannels; ch++) {
        const data = buffer.getChannelData(ch);
        for (let i = 0, bin = 0; i < data.length; bin++) {
            const stop = Math.min(data.length, i + width);
            let amplitude = peaks[bin];
            while (i < stop) amplitude = Math.max(amplitude, Math.abs(data[i++]));
            peaks[bin] = amplitude;
        }
    }
    return peaks;
}

function invalidateMedia() {
    loadingGeneration++;
    cache.clear();
}

function decode(clip) {
    const key = mediaKey(clip);
    if (cache.has(key)) return cache.get(key).ready;
    const generation = loadingGeneration;
    const ctx = audioContext();
    const entry = {};
    entry.ready = decodeQueue.then(async () => {
        if (generation !== loadingGeneration) throw new Error("Reload the waveform.");
        if (clip.source.bytes > 128 * 1024 ** 2) throw new Error("Use Bounce for files larger than 128 MiB.");
        const response = await fetch(clip.source.url);
        if (!response.ok) throw new Error("Could not decode " + clip.name + ". Try syncing its library.");
        const buffer = await ctx.decodeAudioData(await response.arrayBuffer());
        if (generation !== loadingGeneration) throw new Error("Reload the waveform.");
        if (buffer.duration > 1800 || buffer.numberOfChannels > 2) throw new Error("Preview needs mono or stereo audio up to 30 minutes.");
        const used = [...cache.values()].reduce((sum, item) => sum + (item.bytes ?? 0), 0);
        entry.bytes = buffer.length * buffer.numberOfChannels * 4;
        if (used + entry.bytes > 512 * 1024 ** 2) throw new Error("Live audio memory is full. Bounce to hear the arrangement.");
        entry.buffer = buffer;
        entry.peaks = waveformPeaks(buffer);
        return buffer;
    }).catch(error => {
        if (cache.get(key) === entry) cache.delete(key);
        throw error;
    });
    cache.set(key, entry);
    decodeQueue = entry.ready.catch(() => {});
    return entry.ready;
}

let loadingRun = 0;
async function loadWaveforms() {
    const run = ++loadingRun;
    for (const clip of clips.slice()) {
        try { await decode(clip); }
        catch { /* The offline renderer also accepts stems the browser cannot decode. */ }
        if (run !== loadingRun) return;
        drawTracks();
    }
}

function ramp(gain, from, to, when, begin, finish, initial, final) {
    if (finish <= begin) return;
    const valueAt = sample => initial + (final - initial) * clamp((sample - begin) / (finish - begin), 0, 1);
    gain.setValueAtTime(valueAt(from), when);
    for (const point of [begin, finish, to]) {
        if (point > from && point <= to) gain.linearRampToValueAtTime(valueAt(point), when + (point - from) / rate);
    }
}

function schedule(clip, at, finish, scheduled) {
    const first = Math.max(at, clip.at_sample), last = Math.min(finish, clipEnd(clip));
    if (last <= first) return;
    const from = leftEdge(clip) + first - clip.at_sample, to = from + last - first;
    const when = scheduled + (first - at) / rate;
    const buffer = cache.get(mediaKey(clip)).buffer;
    const source = context.createBufferSource();
    const attack = context.createGain(), release = context.createGain(), level = context.createGain();
    const pan = panner(buffer.numberOfChannels);
    const eq = clip.eq.filter(band => band.gain_db).map(band => {
        const filter = context.createBiquadFilter();
        filter.type = "peaking";
        filter.frequency.value = band.frequency_hz;
        filter.Q.value = band.q;
        filter.gain.value = band.gain_db;
        return filter;
    });
    source.buffer = buffer;
    const nodes = [source, ...eq, attack, release, level];
    for (let i = 1; i < nodes.length; i++) nodes[i - 1].connect(nodes[i]);
    level.connect(pan.input);
    ramp(attack.gain, from, to, when, 0, clip.fade_in_samples, 0, 1);
    ramp(release.gain, from, to, when, nominalLength(clip) - clip.fade_out_samples, nominalLength(clip), 1, 0);
    level.gain.value = audible(clip) ? db(clip.gain_db) : 0;
    pan.set(clip.pan, true);
    source.start(when, (clip.in_sample + from) / rate, (to - from) / rate);
    graph.push({clip, source, level, pan, nodes: [...nodes, ...pan.nodes]});
}

async function play(selection = null) {
    if (startClock !== null) { pause(); return; }
    const request = ++requestCount;
    preview.pause();
    $("play").disabled = true;
    try {
        await audioContext().resume();
        for (const clip of clips.slice()) {
            await decode(clip);
            if (request !== requestCount) return;
        }
        validation();
        playhead = selection?.start_sample ?? (playhead >= length() ? 0 : playhead);
        stopFrame = selection?.end_sample ?? length();
        const scheduled = context.currentTime + .035;
        for (const clip of clips) schedule(clip, playhead, stopFrame, scheduled);
        startClock = scheduled - playhead / rate;
        drawTracks();
        $("play").textContent = "Pause mix";
        status("Live arrangement playback");
        animation = requestAnimationFrame(follow);
    } catch (error) {
        if (request === requestCount) { pause(); status(error.message); }
    } finally {
        buttons();
    }
}

$("play").addEventListener("click", () => play());
$("stop").addEventListener("click", () => { pause(); playhead = 0; clock(); buttons(); status("Playback stopped."); });
$("monitor").addEventListener("input", event => {
    if (monitor) monitor.gain.setTargetAtTime(event.target.valueAsNumber, context.currentTime, .01);
});

async function save(bounce) {
    if (busy) return;
    if (bounce) pause();
    setBusy(true);
    $("bounce-link").hidden = true;
    try {
        validation();
        const layout = {sample_rate: rate, master, loop, clips: clips.map(serialize)};
        const name = $("session").value;
        const before = signature();
        status(bounce ? "Bouncing through Music Workshop…" : "Saving the session revision…");
        const result = await api("arrange", {name, layout, bounce});
        savedSignature = before;
        status(result.render_error ? "Saved " + result.session + ". Bounce failed: " + result.render_error :
            "Saved " + result.session + ".");
        if (result.studio) { $("bounce-link").href = result.studio; $("bounce-link").hidden = false; }
        $("session").value = project();
        await revisions(name);
    } catch (error) { status(error.message); }
    finally { setBusy(false); clock(); }
}
$("save").addEventListener("click", () => save(false));
$("bounce").addEventListener("click", () => save(true));
window.addEventListener("keydown", event => {
    if (event.repeat || event.altKey || event.target.closest("input, textarea, select, [contenteditable]")) return;
    const key = event.key.toLowerCase(), modified = event.ctrlKey || event.metaKey;
    let id;
    if (modified && key === "z") id = event.shiftKey ? "redo" : "undo";
    if (!modified && key === "s") id = "split";
    if (!modified && key === " " && !event.target.closest("button, a, summary")) id = "play";
    if (id && !$(id).disabled) {
        event.preventDefault();
        $(id).click();
    }
});
savedSignature = signature();
past = [snapshot()];
revisions().catch(error => status(error.message));
refresh();
drawTracks();
