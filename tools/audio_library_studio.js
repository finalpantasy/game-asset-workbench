"use strict";
const $ = id => document.getElementById(id);
const cache = new Map();
const maximumClips = 64;
const alignedStems = new Map();
let rate = 48000, clips = [], master = {}, loop = null;
let minimumSamples = 0;
let offset = 0, selected = -1, queryTimer, requestId = 0, busy = false;
let context, monitor, analyser, graph = [], startClock = null, playhead = 0, stopFrame = 0, animation, requestCount = 0;
let cursorStart = 0, gesture, decodeQueue = Promise.resolve(), loadingGeneration = 0;
let past = [], future = [], savedSignature;
let openedSession = "", openedSignature, openedDigest, stemReview = null, playbackMessage;
let attackReview = null;
let jsfxDetails = null;
let nativeDetails = null;
let reaperReady = false, aafReady = false;
let tagAsset, ucsOffset = 0, ucsTotal = 0, ucsRequest = 0, ucsTimer, ucsLoading = false, ucsSaving = false;
const ucsEditor = $("ucs-editor");
const ucsMatches = $("ucs-matches");
const ucsPageSize = 50;
const ucsLabel = tag => tag.cat_id + " · " + tag.category + " / " + tag.subcategory;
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

function setStudioMode(mode) {
    document.body.dataset.mode = mode;
    for (const key of ["easy", "advanced"]) $("mode-" + key).setAttribute("aria-pressed", String(mode === key));
}

try {
    if (localStorage.getItem("gaw-studio-mode") === "advanced") setStudioMode("advanced");
} catch (error) {
    // The page still works when the browser disables storage.
}
for (const mode of ["easy", "advanced"]) $("mode-" + mode).addEventListener("click", () => {
    setStudioMode(mode);
    try { localStorage.setItem("gaw-studio-mode", mode); } catch (error) {}
    offset = 0;
    refresh();
});

async function api(route, data) {
    const response = await fetch(route, data === undefined ? {} : {
        method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(data)
    });
    const body = await response.json();
    if (!response.ok) throw new Error(body.error || response.statusText);
    return body;
}

function tagButtons() {
    $("ucs-query").disabled = ucsSaving;
    ucsMatches.disabled = ucsSaving || ucsLoading;
    $("ucs-save").disabled = ucsSaving || ucsLoading || !ucsMatches.value;
    $("ucs-clear").disabled = ucsSaving || tagAsset?.ucs?.source !== "manual";
    $("ucs-previous").disabled = ucsSaving || ucsLoading || !ucsOffset;
    $("ucs-next").disabled = ucsSaving || ucsLoading || ucsOffset + ucsPageSize >= ucsTotal;
    $("ucs-cancel").disabled = ucsSaving;
}

async function loadUcsMatches(offset = 0) {
    ucsOffset = offset;
    const request = ++ucsRequest;
    const params = new URLSearchParams({q: $("ucs-query").value, offset});
    ucsLoading = true;
    $("ucs-editor-status").textContent = "";
    tagButtons();
    try {
        const data = await api("ucs?" + params);
        if (!ucsEditor.open || request !== ucsRequest) return;
        ucsTotal = data.total;
        ucsMatches.replaceChildren(...data.results.map(tag => new Option(ucsLabel(tag), tag.cat_id)));
        if (data.results.length === 1) ucsMatches.selectedIndex = 0;
        $("ucs-count").value = data.total
            ? (offset + 1) + "–" + (offset + data.results.length) + " of " + data.total
            : "No matching CatIDs";
    } catch (error) {
        if (request === ucsRequest && ucsEditor.open) {
            ucsMatches.replaceChildren();
            ucsTotal = 0;
            $("ucs-count").value = "";
            $("ucs-editor-status").textContent = error.message;
        }
    } finally {
        if (request === ucsRequest) {
            ucsLoading = false;
            tagButtons();
        }
    }
}

function editUcsTag(row, name) {
    if (ucsSaving) return;
    tagAsset = row;
    const source = {filename: "Filename tag", metadata: "Embedded tag", manual: "Manual correction"};
    $("ucs-asset").textContent = name;
    $("ucs-current").textContent = row.ucs ? source[row.ucs.source] + " · " + ucsLabel(row.ucs) : "Untagged";
    $("ucs-query").value = row.ucs?.cat_id || "";
    $("ucs-count").value = "";
    ucsMatches.replaceChildren();
    ucsEditor.showModal();
    loadUcsMatches();
}

async function saveUcsTag(catId) {
    const identifier = tagAsset.id;
    ucsSaving = true;
    $("ucs-editor-status").textContent = "";
    tagButtons();
    try {
        const result = await api("tag-ucs", {asset: identifier, cat_id: catId});
        $("ucs-message").value = catId ? "Saved " + result.ucs.cat_id + " for " + $("ucs-asset").textContent
            : "Cleared the UCS correction for " + $("ucs-asset").textContent;
        ucsEditor.close();
        offset = 0;
        await library();
        (document.getElementById("ucs-" + identifier) || $("ucs-category")).focus();
    } catch (error) {
        (ucsEditor.open ? $("ucs-editor-status") : $("ucs-message")).textContent = error.message;
    } finally {
        ucsSaving = false;
        tagButtons();
    }
}

$("ucs-query").addEventListener("input", () => {
    clearTimeout(ucsTimer);
    ++ucsRequest;
    ucsLoading = true;
    tagButtons();
    ucsTimer = setTimeout(() => loadUcsMatches(), 130);
});
ucsMatches.addEventListener("change", tagButtons);
$("ucs-previous").addEventListener("click", () => loadUcsMatches(ucsOffset - ucsPageSize));
$("ucs-next").addEventListener("click", () => loadUcsMatches(ucsOffset + ucsPageSize));
$("ucs-save").addEventListener("click", () => saveUcsTag(ucsMatches.value));
$("ucs-clear").addEventListener("click", () => saveUcsTag(null));
$("ucs-cancel").addEventListener("click", () => ucsEditor.close());
ucsEditor.addEventListener("cancel", event => { if (ucsSaving) event.preventDefault(); });
ucsEditor.addEventListener("close", () => { clearTimeout(ucsTimer); ++ucsRequest; });

function addLibraryClips(rows, positions = new Map()) {
    if (busy || !rows.length) return false;
    if (clips.length + rows.length > maximumClips) {
        status("The mix accepts up to " + maximumClips + " clips.");
        return false;
    }
    pause();
    for (const row of rows) {
        const name = row.path.split("/").at(-1).slice(0, 80);
        clips.push({source: {id: row.id, url: "audio/" + row.id, bytes: row.size, seconds: row.seconds,
            samples: row.rate === rate && row.seconds !== null ? Math.round(row.seconds * rate) : null},
            name, at_sample: positions.get(row.id) ?? 0, in_sample: 0, out_sample: null, gain_db: 0, pan: 0,
            fade_in_samples: 0, fade_out_samples: 0, mute: false, solo: false, eq: []});
    }
    select(clips.length - 1);
    checkpoint();
    loadWaveforms();
    return true;
}

function clearAlignedStems() {
    alignedStems.clear();
    for (const input of $("results").querySelectorAll("input[data-easy]")) input.checked = false;
    buttons();
}

$("add-aligned").addEventListener("click", async () => {
    const rows = [...alignedStems.values()];
    if (!$("recorded-starts").checked) {
        if (addLibraryClips(rows)) clearAlignedStems();
        return;
    }
    let plan;
    setBusy(true);
    try {
        plan = await api("place-stems", {assets: rows.map(row => row.id), sample_rate: rate});
        if (plan.preroll_samples && clips.length) {
            throw new Error("Start a new mix to keep the pickup that begins before cue time zero.");
        }
    } catch (error) {
        status(error.message);
        return;
    } finally {
        setBusy(false);
    }
    if (addLibraryClips(rows, new Map(plan.layout.clips.map(clip => [clip.id, clip.at_sample])))) {
        clearAlignedStems();
        const pickup = plan.preroll_samples ? " Kept " + plan.preroll_samples + " samples before cue zero." : "";
        const missing = plan.missing_origin.length ? " " + plan.missing_origin.length + " exports use cue time zero." : "";
        status("Placed " + rows.length + " stems." + pickup + missing);
    }
});
$("clear-stems").addEventListener("click", clearAlignedStems);

async function library() {
    const request = ++requestId;
    const category = document.body.dataset.mode === "advanced" ? $("ucs-category").value : "";
    const params = new URLSearchParams({q: $("search").value, library: $("library").value, category, offset});
    const data = await api("catalog?" + params);
    if (request !== requestId) return;
    const current = $("library").value;
    const labels = Object.fromEntries(data.libraries.map(entry => [entry.id, entry.label]));
    $("library").replaceChildren(new Option("All libraries", ""), ...data.libraries.map(entry =>
        new Option(entry.label + (entry.online ? "" : " (offline)"), entry.id)));
    $("library").value = current;
    if (data.ucs_categories && $("ucs-filter").hidden) {
        $("ucs-category").replaceChildren(new Option("All categories", ""), new Option("Untagged", "UNTAGGED"),
            ...data.ucs_categories.map(category => new Option(category, category)));
        $("ucs-filter").hidden = false;
    }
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
        if (data.ucs_categories) {
            const tag = document.createElement("button");
            tag.id = "ucs-" + row.id;
            tag.className = "ucs-tag";
            tag.dataset.advanced = "";
            tag.textContent = row.ucs ? ucsLabel(row.ucs) : "Add UCS tag";
            tag.title = row.ucs ? ucsLabel(row.ucs) : tag.textContent;
            tag.setAttribute("aria-label", "Edit UCS tag for " + name);
            tag.addEventListener("click", () => editUcsTag(row, name));
            label.append(tag);
        }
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
        add.dataset.advanced = "";
        add.textContent = "Add";
        add.setAttribute("aria-label", "Add " + name);
        add.addEventListener("click", () => addLibraryClips([row]));
        const choose = document.createElement("input");
        choose.type = "checkbox";
        choose.dataset.easy = "";
        choose.setAttribute("aria-label", "Select " + name);
        choose.checked = alignedStems.has(row.id);
        choose.addEventListener("change", () => {
            if (choose.checked) alignedStems.set(row.id, row);
            else alignedStems.delete(row.id);
            buttons();
        });
        item.append(label, previewButton, add, choose);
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
$("ucs-category").addEventListener("change", () => { offset = 0; refresh(); });
$("previous").addEventListener("click", () => { offset = Math.max(0, offset - 100); refresh(); });
$("next").addEventListener("click", () => { offset += 100; refresh(); });

async function sync(route, data) {
    if (busy) return;
    pause();
    clearStemReview();
    setBusy(true);
    try {
        const report = await api(route, data);
        invalidateMedia();
        clearAlignedStems();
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
const mediaKey = clip => clip.source.file ?? clip.source.url;
const limit = () => rate * 1800;
const sourceSamples = clip => clip.source.samples ?? cache.get(mediaKey(clip))?.buffer?.length ?? null;
const nominalEnd = clip => clip.out_sample ?? sourceSamples(clip) ??
    (clip.source.seconds === null ? clip.in_sample + rate : Math.round(clip.source.seconds * rate));
const nominalLength = clip => nominalEnd(clip) - clip.in_sample;
const leftEdge = clip => clip.window?.start_sample ?? 0;
const rightEdge = clip => clip.window?.end_sample ?? nominalLength(clip);
const clipEnd = clip => clip.at_sample + Math.max(0, rightEdge(clip) - leftEdge(clip));
const length = (tracks = clips) => Math.max(minimumSamples, ...tracks.map(clipEnd));
const audible = clip => !clip.mute && (clip.solo || !clips.some(row => row.solo));
const visibleSpan = () => Math.max(1, Math.ceil(length() / 2 ** Number($("zoom").value)));

function serialize(clip) {
    const {source, ...settings} = clip;
    return source.file ? {...settings, file: source.file} : {...settings, id: source.id};
}

function signature() { return JSON.stringify({clips: clips.map(serialize), master, loop, rate, minimumSamples}); }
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

function resetProject(spec, sources, name, digest = null, effectSettings = "", effectKind = "") {
    pause();
    document.title = name ? name + " · Orchestral Audio Studio" : "GAW Orchestral Audio Studio";
    openedSession = name;
    openedDigest = digest;
    clearStemReview();
    invalidateMedia();
    if (context && rate !== spec.sample_rate) {
        context.close().catch(() => {});
        context = null;
        monitor = null;
        analyser = null;
    }
    rate = spec.sample_rate;
    minimumSamples = spec.minimum_samples ?? 0;
    clips = spec.tracks.map(({file, ...settings}, i) => ({...settings, source: {...sources[i],
        file, url: "media/" + encodeURIComponent(name) + "/" + i}}));
    master = spec.master;
    loop = spec.loop;
    playhead = cursorStart = 0;
    $("zoom").value = 0;
    $("take-rate").value = (rate / 1000) + " kHz";
    $("session").value = project();
    $("bounce-link").hidden = true;
    $("comparison-link").hidden = true;
    $("jsfx-settings").hidden = true;
    $("native-settings").hidden = true;
    if (effectSettings) {
        const link = $(effectKind === "native" ? "native-settings" : "jsfx-settings");
        link.href = effectSettings;
        link.hidden = false;
    }
    showRange();
    select(clips.length ? 0 : -1);
    past = [snapshot()];
    future = [];
    openedSignature = savedSignature = signature();
    resetAttackReview();
    $("mix-review").hidden = !openedSession;
    $("mix-findings").hidden = true;
    $("dawproject-download").hidden = true;
    $("dawproject-status").textContent = "";
    buttons();
    loadWaveforms();
}

async function revisions(selectedName = $("revisions").value) {
    const {sessions, dawproject_exports: exports, jsfx, reaper, aaf, native_effects: nativeEffects} = await api("revisions");
    $("revisions").replaceChildren(new Option("Saved sessions", ""), ...sessions.map(name => new Option(name, name)));
    $("revisions").value = sessions.includes(selectedName) ? selectedName : "";
    if (exports) {
        $("dawproject-exports").replaceChildren(...exports.map(path => new Option(path, path)));
        $("dawproject-reference-field").hidden = false;
    }
    $("jsfx").hidden = jsfx !== true;
    $("native-effects").hidden = nativeEffects !== true;
    reaperReady = reaper === true;
    $("reaper-setup").hidden = reaperReady;
    aafReady = aaf === true;
    $("aaf-setup").hidden = aafReady;
    buttons();
}

function mayReplace() {
    return signature() === savedSignature || window.confirm("Leave the unsaved arrangement?");
}

function clearStemReview() {
    stemReview = null;
    $("stem-review").hidden = true;
}

function clearAttackReview() {
    attackReview = null;
    $("attack-result").textContent = "";
    $("attack-readings").replaceChildren();
    $("attack-readings").hidden = true;
    $("attack-apply").hidden = true;
}

function attackLinks() {
    const reference = Number($("attack-reference").value);
    const links = clips.flatMap((clip, index) => {
        if (index === reference) return [];
        const label = document.createElement("label");
        const checkbox = document.createElement("input");
        checkbox.type = "checkbox";
        checkbox.value = index;
        label.append(checkbox, clip.name);
        return [label];
    });
    $("attack-linked").replaceChildren(...(links.length ? ["Link mics", ...links] : []));
}

function resetAttackReview() {
    clearAttackReview();
    $("attack-review").hidden = !openedSession;
    $("attack-reference").replaceChildren(...clips.map((clip, index) => new Option(clip.name, index)));
    $("attack-targets").value = "";
    attackLinks();
}

function attackAnchors() {
    return $("attack-targets").value.trim().split(/[\s,]+/).filter(Boolean).map(Number);
}

$("attack-reference").addEventListener("change", () => { attackLinks(); clearAttackReview(); });
$("attack-review").addEventListener("input", clearAttackReview);
$("attack-mark").addEventListener("click", () => {
    $("attack-targets").value = [...new Set([...attackAnchors(), playhead])].join(", ");
    clearAttackReview();
});

$("attack-scan").addEventListener("click", async () => {
    if ($("attack-scan").disabled) return;
    const targets = {schema_version: 1, reference_track: Number($("attack-reference").value),
        linked_tracks: [...$("attack-linked").querySelectorAll("input:checked")].map(input => Number(input.value)),
        anchors: attackAnchors(), radius_ms: $("attack-radius").valueAsNumber,
        tolerance_ms: $("attack-tolerance").valueAsNumber};
    clearAttackReview();
    setBusy(true);
    $("attack-result").textContent = "Measuring attacks…";
    try {
        const report = await api("review-attacks", {name: openedSession, targets});
        if (report.session_sha256 !== openedDigest) throw new Error("Reopen the saved session and review its attacks again.");
        attackReview = report;
        const messages = {
            aligned: "The measured attacks are inside the tolerance.",
            variable: "The attacks need different timing corrections.",
            unresolved: "Adjust the search radius or choose a clearer reference clip.",
            blocked: report.blocker?.detail,
            proposed: report.proposal && `Move ${report.tracks.length} ${report.tracks.length === 1 ? "clip" : "linked clips"} ${Math.abs(report.displacement_samples)} samples ${report.displacement_samples < 0 ? "earlier" : "later"}.`,
        };
        $("attack-result").textContent = messages[report.status];
        for (const row of report.observations) {
            const item = document.createElement("li");
            const jump = document.createElement("button");
            jump.textContent = `Jump to ${row.observed_sample ?? row.target_sample}`;
            jump.addEventListener("click", () => setPosition(row.observed_sample ?? row.target_sample));
            const reading = row.status === "measured"
                ? `Target ${row.target_sample}, detected ${row.observed_sample} (${(1000 * row.drift_samples / rate).toFixed(2)} ms)`
                : `Target ${row.target_sample}, ${row.status === "ambiguous" ? "multiple possible attacks" : "attack undetected"}`;
            item.append(reading, " ", jump);
            $("attack-readings").append(item);
        }
        $("attack-readings").hidden = false;
        $("attack-apply").hidden = !report.proposal;
    } catch (error) {
        $("attack-result").textContent = error.message;
    } finally {
        setBusy(false);
    }
});

$("attack-apply").addEventListener("click", async () => {
    if ($("attack-apply").disabled) return;
    const proposal = attackReview.proposal;
    setBusy(true);
    try {
        const edited = await api("apply-attack-edit", {name: openedSession, proposal});
        pause();
        clips = edited.tracks.map(({file, ...track}, index) => ({...track, source: clips[index].source}));
        checkpoint();
        select(selected);
        clearAttackReview();
        $("attack-result").textContent = "Timing edit applied. Save a new session to keep it.";
    } catch (error) {
        $("attack-result").textContent = error.message;
    } finally {
        setBusy(false);
    }
});

function addMixPassage(reading, start, end) {
    const item = document.createElement("li");
    const jump = document.createElement("button");
    jump.textContent = "Jump";
    jump.setAttribute("aria-label", "Jump to " + fmt(start) + " s");
    jump.addEventListener("click", () => setPosition(start));
    const listen = document.createElement("button");
    listen.textContent = "Play passage";
    listen.setAttribute("aria-label", "Play passage at " + fmt(start) + " s");
    listen.addEventListener("click", () => play({start_sample: start, end_sample: end}));
    item.append(reading, " ", jump, " ", listen);
    $("mix-passages").append(item);
}

$("mix-scan-range").addEventListener("change", () => { $("mix-findings").hidden = true; });
$("mix-scan").addEventListener("click", async () => {
    if ($("mix-scan").disabled) return;
    $("mix-passages").replaceChildren();
    $("mix-passages").hidden = true;
    $("mix-findings").hidden = false;
    $("mix-review-status").textContent = "Measuring the premaster…";
    setBusy(true);
    try {
        const bounds = $("mix-scan-range").checked ? range() : null;
        const report = await api("mix-review", {name: openedSession, start: bounds?.start_sample, end: bounds?.end_sample});
        if (report.session_sha256 !== openedDigest) throw new Error("Reopen the saved session before reviewing its mix.");
        for (const row of report.hotspots) {
            const names = row.contributors.filter(track => track.removal_db > 0).map(track => track.name);
            const share = Math.round(row.band_share * 100);
            addMixPassage(`Low-mid rise at ${fmt(row.start_sample)} s · ${share}% in 150–500 Hz${names.length ? " · " + names.join(", ") : ""}`,
                row.start_sample, row.end_sample);
        }
        for (const row of report.loop_tails) {
            addMixPassage(`${row.name} extends past the loop end at ${fmt(row.loop_end_sample)} s`,
                row.start_sample, row.end_sample);
        }
        const count = report.hotspots.length + report.loop_tails.length;
        $("mix-review-status").textContent = count
            ? `${count} ${count === 1 ? "passage" : "passages"} to review in the premaster.`
            : "No low-mid hotspots or loop tails detected.";
        $("mix-passages").hidden = !count;
    } catch (error) {
        $("mix-review-status").textContent = error.message;
    } finally {
        setBusy(false);
    }
});

const jsfxMessage = message => { $("jsfx-status").textContent = message; };

$("jsfx").addEventListener("toggle", async () => {
    if (!$("jsfx").open) return;
    try {
        const result = await api("jsfx-effects");
        $("jsfx-files").replaceChildren(...result.effects.map(path => new Option(path, path)));
    } catch (error) { jsfxMessage(error.message); }
});

$("jsfx-file").addEventListener("input", () => {
    jsfxDetails = null;
    $("jsfx-sliders").replaceChildren();
    jsfxMessage("");
    buttons();
});

async function loadJsfx(recipe) {
    if (busy) return;
    const effect = recipe?.effect ?? $("jsfx-file").value.trim();
    jsfxDetails = null;
    $("jsfx-sliders").replaceChildren();
    setBusy(true);
    jsfxMessage("Loading effect controls…");
    try {
        if (recipe && recipe.schema_version !== 1) throw new Error("Choose version 1 effect settings.");
        const details = await api("jsfx-inspect", {effect});
        if (recipe?.effect_sha256 && recipe.effect_sha256 !== details.effect_sha256) {
            throw new Error("The effect changed since these settings were saved.");
        }
        $("jsfx-file").value = details.effect;
        const sliders = details.sliders.filter(slider => Number.isFinite(slider.minimum) && Number.isFinite(slider.maximum));
        if (recipe?.sliders && (typeof recipe.sliders !== "object" || Array.isArray(recipe.sliders) ||
            Object.entries(recipe.sliders).some(([key, value]) =>
                !sliders.some(slider => String(slider.index) === key) || !Number.isFinite(value)))) {
            throw new Error("The settings contain an unknown slider or an invalid value.");
        }
        $("jsfx-sliders").replaceChildren(...sliders.map(slider => {
            const label = document.createElement("label");
            const input = document.createElement(slider.choices?.length ? "select" : "input");
            label.textContent = slider.name || "Slider " + slider.index;
            if (slider.choices?.length) {
                input.replaceChildren(...slider.choices.map((item, i) => new Option(item, slider.minimum + i)));
            } else {
                input.type = "number";
                input.min = slider.minimum;
                input.max = slider.maximum;
                input.step = "any";
            }
            input.dataset.slider = slider.index;
            input.value = recipe?.sliders?.[slider.index] ?? slider.default;
            input.dataset.initial = String(slider.default);
            label.append(input);
            return label;
        }));
        if (recipe) {
            $("jsfx-mix").value = (recipe.mix ?? 1) * 100;
            $("jsfx-tempo").value = recipe.tempo_bpm ?? 120;
            $("jsfx-tail").value = recipe.tail_samples ?? 0;
        }
        jsfxDetails = details;
        jsfxMessage(details.name);
    } catch (error) { jsfxMessage(error.message); }
    finally { setBusy(false); }
}

$("jsfx-inspect").addEventListener("click", () => loadJsfx());
$("jsfx-recipe").addEventListener("change", async event => {
    const input = event.target, file = input.files[0];
    input.value = "";
    if (!file || busy) return;
    try {
        if (file.size > 128 * 1024) throw new Error("Choose effect settings up to 128 KiB.");
        const recipe = JSON.parse(await file.text());
        if (typeof recipe?.effect !== "string") throw new Error("The settings need a JSFX effect path.");
        await loadJsfx(recipe);
    } catch (error) { jsfxMessage(error.message); }
});

$("jsfx-apply").addEventListener("click", async () => {
    if ($("jsfx-apply").disabled) return;
    const base = openedSession, name = $("session").value, track = selected;
    const currentDigest = openedDigest;
    const link = $("jsfx-settings");
    pause();
    setBusy(true);
    link.hidden = true;
    jsfxMessage("Rendering the selected stem…");
    try {
        const controls = Array.from($("jsfx-sliders").querySelectorAll("[data-slider]"));
        const fields = [...controls, $("jsfx-mix"), $("jsfx-tempo"), $("jsfx-tail")];
        if (fields.some(input => !input.value || !input.validity.valid)) {
            throw new Error("Check the effect controls and render settings.");
        }
        const recipe = {
            schema_version: 1, effect: jsfxDetails.effect, effect_sha256: jsfxDetails.effect_sha256,
            sliders: Object.fromEntries(controls.filter(input => input.value !== input.dataset.initial)
                .map(input => [input.dataset.slider, Number(input.value)])),
            mix: $("jsfx-mix").valueAsNumber / 100,
            tempo_bpm: $("jsfx-tempo").valueAsNumber, tail_samples: $("jsfx-tail").valueAsNumber
        };
        const result = await api("jsfx-apply", {base, name, track, recipe, session_sha256: currentDigest});
        const session = await api("open?" + new URLSearchParams({name}));
        resetProject(session.session, session.sources, name, session.session_sha256, session.effect_settings, session.effect_kind);
        select(track);
        await revisions(base);
        jsfxMessage("Opened " + name + ". Compensated " + result.latency_samples + " samples of effect delay.");
    } catch (error) { jsfxMessage(error.message); }
    finally { setBusy(false); }
});

$("dawproject-file").addEventListener("change", buttons);
const nativeMessage = message => { $("native-status").textContent = message; };

async function refreshNativeBundles() {
    if (busy) return;
    const select = $("native-bundle"), previous = select.value;
    setBusy(true);
    try {
        const {bundles} = await api("native-bundles");
        select.replaceChildren(new Option("Choose a plug-in", ""), ...bundles.map(item =>
            new Option(item.name + " · " + item.format.toUpperCase(), item.bundle)));
        if (bundles.some(item => item.bundle === previous)) select.value = previous;
        else select.dispatchEvent(new Event("change"));
        if (!bundles.length) nativeMessage("Install a 64-bit effect in the VST3 or CLAP folder, then refresh.");
    } catch (error) { nativeMessage(error.message); }
    finally { setBusy(false); }
}

$("native-effects").addEventListener("toggle", () => {
    if ($("native-effects").open && !$("native-bundle").options.length) refreshNativeBundles();
});
$("native-refresh").addEventListener("click", refreshNativeBundles);

$("native-bundle").addEventListener("change", () => {
    nativeDetails = null;
    $("native-effect").replaceChildren();
    $("native-controls").replaceChildren();
    nativeMessage("");
    buttons();
});

function showNativeControls(details, recipe) {
    if (recipe?.plugin_sha256 && recipe.plugin_sha256 !== details.plugin_sha256) {
        throw new Error("The plug-in binary changed since these settings were saved.");
    }
    const parameters = recipe?.parameters ?? {};
    const specs = details.effect.params;
    if (typeof parameters !== "object" || Array.isArray(parameters) ||
        Object.entries(parameters).some(([id, value]) => !Number.isFinite(value) ||
            !specs.some(param => param.id === id && value >= param.min && value <= param.max))) {
        throw new Error("The saved settings contain an unknown parameter or an out-of-range value.");
    }
    $("native-controls").replaceChildren(...specs.map(param => {
        const label = document.createElement("label");
        const input = document.createElement("input");
        const current = details.values?.[param.id] ?? param.default;
        label.textContent = param.name;
        input.type = "number";
        input.min = param.min;
        input.max = param.max;
        input.step = "any";
        input.value = current;
        input.dataset.initial = input.value;
        input.dataset.param = param.id;
        input.value = parameters[param.id] ?? current;
        label.append(input);
        return label;
    }));
    if (recipe) {
        $("native-mix").value = (recipe.mix ?? 1) * 100;
        $("native-tempo").value = recipe.tempo_bpm ?? 120;
        $("native-tail").value = recipe.tail_samples ?? 0;
    }
    nativeDetails = details;
    nativeMessage(details.effect.name);
}

async function loadNativeEffect() {
    const effectId = $("native-effect").value;
    nativeDetails = null;
    $("native-controls").replaceChildren();
    if (!effectId) { buttons(); return; }
    setBusy(true);
    try {
        showNativeControls(await api("native-inspect", {bundle: $("native-bundle").value, effect_id: effectId}));
    } catch (error) { nativeMessage(error.message); }
    finally { setBusy(false); }
}

$("native-inspect").addEventListener("click", async () => {
    setBusy(true);
    nativeDetails = null;
    $("native-effect").replaceChildren();
    $("native-controls").replaceChildren();
    try {
        const {plugins} = await api("native-inspect", {bundle: $("native-bundle").value});
        const effects = plugins.filter(plugin => !plugin.is_instrument);
        $("native-effect").replaceChildren(new Option("Choose an effect", ""),
            ...effects.map(plugin => new Option(plugin.name, plugin.id)));
        nativeMessage(effects.length ? "" : "This plug-in has no audio effects.");
    } catch (error) { nativeMessage(error.message); }
    finally { setBusy(false); }
});
$("native-effect").addEventListener("change", loadNativeEffect);

$("native-recipe").addEventListener("change", async event => {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file || busy) return;
    nativeDetails = null;
    $("native-controls").replaceChildren();
    setBusy(true);
    try {
        if (file.size > 128 * 1024) throw new Error("Choose settings up to 128 KiB.");
        const recipe = JSON.parse(await file.text());
        if (recipe?.schema_version !== 1 || typeof recipe.bundle !== "string" || typeof recipe.effect_id !== "string") {
            throw new Error("Choose version 1 VST3 or CLAP settings.");
        }
        const details = await api("native-inspect", {bundle: recipe.bundle, effect_id: recipe.effect_id});
        showNativeControls(details, recipe);
        const bundle = $("native-bundle");
        if (![...bundle.options].some(option => option.value === recipe.bundle)) {
            bundle.add(new Option(recipe.bundle, recipe.bundle));
        }
        bundle.value = recipe.bundle;
        $("native-effect").replaceChildren(new Option("Choose an effect", ""),
            new Option(details.effect.name, details.effect.id));
        $("native-effect").value = details.effect.id;
    } catch (error) { nativeMessage(error.message); }
    finally { setBusy(false); }
});

$("native-apply").addEventListener("click", async () => {
    if ($("native-apply").disabled) return;
    const base = openedSession, name = $("session").value, track = selected;
    const sessionSha256 = openedDigest;
    const mix = $("native-mix"), tempo = $("native-tempo"), tail = $("native-tail");
    const controls = [...$("native-controls").querySelectorAll("input")];
    if ([mix, tempo, tail, ...controls].some(input => !input.value || !input.validity.valid)) {
        nativeMessage("Check the effect controls and render settings.");
        return;
    }
    pause();
    setBusy(true);
    nativeMessage("Rendering the selected stem…");
    try {
        const recipe = {
            schema_version: 1, bundle: nativeDetails.bundle, plugin_sha256: nativeDetails.plugin_sha256,
            effect_id: nativeDetails.effect.id, mix: mix.valueAsNumber / 100, tempo_bpm: tempo.valueAsNumber,
            tail_samples: tail.valueAsNumber,
            parameters: Object.fromEntries(controls.filter(input => input.value !== input.dataset.initial)
                .map(input => [input.dataset.param, input.valueAsNumber]))
        };
        const result = await api("native-apply", {base, name, track, recipe, session_sha256: sessionSha256});
        const session = await api("open?" + new URLSearchParams({name}));
        resetProject(session.session, session.sources, name, session.session_sha256, session.effect_settings, session.effect_kind);
        select(track);
        await revisions(base);
        nativeMessage("Opened " + name + ". Compensated " + result.latency_samples + " samples of effect delay.");
    } catch (error) { nativeMessage(error.message); }
    finally { setBusy(false); }
});

$("reaper-file").addEventListener("input", buttons);
$("reaper-export").addEventListener("click", async () => {
    if ($("reaper-export").disabled) return;
    const link = $("reaper-download"), message = $("reaper-status");
    link.hidden = true;
    message.textContent = "Packing the REAPER project and its WAVs…";
    setBusy(true);
    try {
        const report = await api("export-reaper", {name: openedSession});
        link.href = report.archive;
        link.hidden = false;
        $("reaper-location").textContent = report.project;
        $("reaper-file").value = report.project;
        $("reaper-reference").value = report.reference;
        message.textContent = ["Open the RPP in REAPER, save your edits, then import it here.", ...report.notices].join(" ");
    } catch (error) {
        message.textContent = error.message;
    } finally {
        setBusy(false);
    }
});

$("reaper-import").addEventListener("click", async () => {
    if ($("reaper-import").disabled || !mayReplace()) return;
    const name = $("reaper-name").value.trim() || project();
    const reaperProject = $("reaper-file").value.trim();
    const reference = $("reaper-reference").value.trim();
    const message = $("reaper-status");
    setBusy(true);
    message.textContent = "Reading the edited REAPER arrangement…";
    try {
        const result = await api("import-reaper", {name, project: reaperProject, reference: reference || null});
        const session = await api("open?" + new URLSearchParams({name}));
        resetProject(session.session, session.sources, name, session.session_sha256, session.effect_settings, session.effect_kind);
        await revisions(name);
        $("reaper-name").value = "";
        message.textContent = ["Opened " + name + ".", ...result.notices].join(" ");
    } catch (error) {
        message.textContent = error.message;
    } finally {
        setBusy(false);
    }
});

$("aaf-export").addEventListener("click", async () => {
    if ($("aaf-export").disabled) return;
    const link = $("aaf-download"), message = $("aaf-status");
    link.hidden = true;
    setBusy(true);
    message.textContent = "Printing the audible clips for AAF…";
    try {
        const report = await api("export-aaf", {name: openedSession});
        link.href = report.file;
        link.hidden = false;
        const offset = report.gain_offset_db ? " Applied " + report.gain_offset_db.toFixed(2) + " dB to every clip." : "";
        message.textContent = report.clips.length + " audio clips ready to edit." + offset;
    } catch (error) {
        message.textContent = error.message;
    } finally {
        setBusy(false);
    }
});

$("dawproject-import").addEventListener("click", async () => {
    if ($("dawproject-import").disabled || !mayReplace()) return;
    const source = $("dawproject-file").files[0];
    const name = $("dawproject-name").value.trim() || project();
    const params = new URLSearchParams({name});
    const reference = $("dawproject-reference").value.trim();
    if (reference) params.set("reference", reference);
    setBusy(true);
    $("dawproject-status").textContent = "Importing embedded audio…";
    try {
        const response = await fetch("import-dawproject?" + params, {
            method: "POST", headers: {"Content-Type": "application/octet-stream"}, body: source,
        });
        const result = await response.json();
        if (!response.ok) throw new Error(result.error || response.statusText);
        const session = await api("open?name=" + encodeURIComponent(name));
        resetProject(session.session, session.sources, name, session.session_sha256, session.effect_settings, session.effect_kind);
        await revisions(name);
        $("dawproject-file").value = "";
        $("dawproject-name").value = "";
        $("dawproject-reference").value = "";
        $("dawproject-status").textContent = ["Opened " + name + ".", ...result.notices].join(" ");
    } catch (error) {
        $("dawproject-status").textContent = error.message;
    } finally {
        setBusy(false);
    }
});

$("dawproject-export").addEventListener("click", async () => {
    if ($("dawproject-export").disabled) return;
    const link = $("dawproject-download");
    link.hidden = true;
    $("dawproject-status").textContent = "Packing the arrangement and WAVs…";
    setBusy(true);
    try {
        const report = await api("export-dawproject", {name: openedSession});
        link.href = report.file;
        link.hidden = false;
        $("dawproject-exports").prepend(new Option(report.file, report.file));
        const printed = report.printed_clips;
        $("dawproject-status").textContent = printed.length
            ? "DAWproject ready. Printed clip processing for " + printed.join(", ") + "."
            : "DAWproject ready to download.";
        if (report.unverified_library_sources) {
            $("dawproject-status").textContent += " Check the import records for " + report.unverified_library_sources +
                (report.unverified_library_sources === 1 ? " unverified library source." : " unverified library sources.");
        }
    } catch (error) {
        $("dawproject-status").textContent = error.message;
    } finally {
        setBusy(false);
    }
});

function chosenStems() {
    const chosen = new Set([...$("stem-updates").querySelectorAll("input:checked")].map(input => input.value));
    return stemReview?.sources.filter(item => chosen.has(item.approval)) ?? [];
}

function showStemReview(review) {
    stemReview = review;
    $("stem-updates").replaceChildren(...review.sources.map(item => {
        const row = document.createElement("div");
        row.className = "stem-update";
        const name = document.createElement(item.approval ? "label" : "strong");
        if (item.approval) {
            const input = document.createElement("input");
            input.type = "checkbox";
            input.value = item.approval;
            input.addEventListener("change", buttons);
            name.append(input);
        }
        name.append(item.names.join(", "));
        const detail = document.createElement("small");
        const source = item.candidate ? item.candidate.path + " · " : "";
        const frames = item.candidate_frames === undefined ? "" :
            item.approved_frames.toLocaleString() + " → " + item.candidate_frames.toLocaleString() + " source samples · ";
        detail.textContent = source + frames + item.detail;
        row.append(name, detail);
        return row;
    }));
    $("stem-review").hidden = false;
}

$("check-stems").addEventListener("click", async () => {
    if (busy) return;
    pause();
    setBusy(true);
    try {
        const review = await api("review-stems", {name: openedSession});
        if (review.base_session_sha256 !== openedDigest) throw new Error("Reopen the saved session before reviewing its exports.");
        showStemReview(review);
        status("Reviewed " + openedSession + ". Select the updates you want to audition.");
    } catch (error) { clearStemReview(); status(error.message); }
    finally { setBusy(false); }
});

function auditionStems(useUpdates) {
    pause();
    const snapshot = clips.slice();
    if (useUpdates) {
        for (const item of chosenStems()) {
            const {id, sha256, size} = item.candidate;
            const source = {id, url: "audio/" + id + "?sha256=" + sha256, bytes: size,
                seconds: item.candidate_frames / rate, samples: item.candidate_frames};
            item.tracks.forEach((index, i) => {
                snapshot[index] = {...snapshot[index], source, out_sample: item.source_ends[i]};
            });
        }
    }
    const selection = loop ?? {start_sample: 0, end_sample: length()};
    play(selection, snapshot, useUpdates ? "Playing mix with selected updates" : "Playing saved mix");
}
$("audition-approved").addEventListener("click", () => auditionStems(false));
$("audition-updated").addEventListener("click", () => auditionStems(true));

async function renderComparison(route, selection) {
    if (busy) return;
    pause();
    setBusy(true);
    const link = $("comparison-link");
    link.hidden = true;
    try {
        const span = $("compare-range").checked ? range() : null;
        const samples = span ? {start: span.start_sample, end: span.end_sample} : {};
        status("Rendering both versions for comparison…");
        const result = await api(route, {base: openedSession, ...selection, ...samples});
        link.href = result.comparison;
        link.hidden = false;
        link.focus();
        status(result.matched ? "Level-matched comparison ready." : "Comparison ready at rendered levels.");
    } catch (error) { status(error.message); }
    finally { setBusy(false); }
}

$("compare-saved").addEventListener("click", () => renderComparison("compare-sessions", {candidate: $("revisions").value}));
$("compare-stems").addEventListener("click", () => renderComparison("compare-stems", {
    approvals: chosenStems().map(item => item.approval)
}));

$("apply-stems").addEventListener("click", async () => {
    const name = $("session").value;
    const approvals = chosenStems().map(item => item.approval);
    if (busy || !approvals.length) return;
    pause();
    setBusy(true);
    try {
        const result = await api("revise-stems", {base: openedSession, approvals, name});
        status("Saved " + result.session + ". Open it from Saved sessions to continue editing.");
        $("session").value = project();
        clearStemReview();
        await revisions(name);
    } catch (error) { status(error.message); }
    finally { setBusy(false); }
});

$("revisions").addEventListener("change", buttons);
$("open").addEventListener("click", async () => {
    const name = $("revisions").value;
    if (busy || !name || !mayReplace()) return;
    setBusy(true);
    try {
        const data = await api("open?" + new URLSearchParams({name}));
        resetProject(data.session, data.sources, name, data.session_sha256, data.effect_settings, data.effect_kind);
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
        $("easy-volume").value = clip.gain_db;
        $("easy-volume-reading").value = clip.gain_db.toFixed(1) + " dB";
        $("clip-left").value = leftEdge(clip);
        $("clip-right").value = clip.window?.end_sample ?? "";
        for (const key of ["mute", "solo"]) $("clip-" + key).checked = clip[key];
    }
    drawTracks();
}

function buttons() {
    for (const id of ["sync", "add-library", "new"]) $(id).disabled = busy;
    for (const id of ["save", "bounce"]) $(id).disabled = busy || !clips.length;
    const stemCount = alignedStems.size;
    const slots = maximumClips - clips.length;
    $("add-aligned").disabled = busy || !stemCount || stemCount > slots;
    $("clear-stems").disabled = busy || !stemCount;
    $("recorded-starts").disabled = busy;
    $("aligned-count").value = stemCount > slots ? stemCount + " selected · " + slots + " slots available" : stemCount + " selected";
    $("open").disabled = busy || !$("revisions").value;
    const matchesSavedSession = Boolean(openedSession) && signature() === openedSignature;
    const canReview = !busy && matchesSavedSession;
    const canApply = canReview && chosenStems().length > 0;
    $("check-stems").disabled = !canReview;
    for (const id of ["attack-reference", "attack-targets", "attack-mark", "attack-radius", "attack-tolerance"]) {
        $(id).disabled = !canReview;
    }
    for (const input of $("attack-linked").querySelectorAll("input")) input.disabled = !canReview;
    $("attack-scan").disabled = !canReview;
    $("attack-apply").disabled = !canReview || !attackReview?.proposal;
    $("mix-scan").disabled = !canReview;
    $("mix-scan-range").disabled = !canReview;
    if (!matchesSavedSession) $("mix-findings").hidden = true;
    for (const id of ["jsfx-file", "jsfx-recipe", "jsfx-mix", "jsfx-tempo", "jsfx-tail"]) $(id).disabled = busy;
    $("jsfx-inspect").disabled = busy || !$("jsfx-file").value.trim();
    $("jsfx-apply").disabled = !canReview || !jsfxDetails || selected < 0;
    $("jsfx-target").value = clips[selected] ? "Selected stem · " + clips[selected].name : "";
    for (const id of ["native-bundle", "native-refresh", "native-recipe", "native-mix", "native-tempo", "native-tail"]) {
        $(id).disabled = busy;
    }
    $("native-inspect").disabled = busy || !$("native-bundle").value;
    $("native-effect").disabled = busy || $("native-effect").options.length <= 1;
    $("native-apply").disabled = !canReview || !nativeDetails || selected < 0;
    $("native-target").value = $("jsfx-target").value;
    $("dawproject-export").disabled = !canReview;
    $("dawproject-import").disabled = busy || !$("dawproject-file").files.length;
    $("dawproject-file").disabled = busy;
    $("dawproject-name").disabled = busy;
    $("dawproject-reference").disabled = busy;
    $("reaper-export").disabled = !canReview || !reaperReady;
    $("reaper-import").disabled = busy || !reaperReady || !$("reaper-file").value.trim();
    for (const id of ["reaper-file", "reaper-name", "reaper-reference"]) $(id).disabled = busy || !reaperReady;
    $("aaf-export").disabled = !canReview || !aafReady;
    $("compare-saved").disabled = busy || !openedSession || !$("revisions").value || $("revisions").value === openedSession;
    for (const id of ["audition-approved", "audition-updated", "compare-stems", "apply-stems"]) {
        $(id).disabled = !canApply;
    }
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
        if (inputId === "gain") {
            $("easy-volume").value = input.value;
            $("easy-volume-reading").value = input.valueAsNumber.toFixed(1) + " dB";
        }
        updateGains();
        drawTracks();
    });
    $("clip-" + inputId).addEventListener("change", checkpoint);
}
$("easy-volume").addEventListener("input", event => {
    const gain = $("clip-gain");
    gain.value = event.target.value;
    gain.dispatchEvent(new Event("input"));
});
$("easy-volume").addEventListener("change", checkpoint);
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

function validation(tracks = clips) {
    for (const clip of tracks) {
        const left = leftEdge(clip), right = rightEdge(clip), span = nominalLength(clip);
        if (span <= 0 || (sourceSamples(clip) !== null && nominalEnd(clip) > sourceSamples(clip)) ||
            left < 0 || right <= left || right > span ||
            Math.max(clip.fade_in_samples, clip.fade_out_samples) > span || clipEnd(clip) > limit()) {
            throw new Error("Check the source, edit window, fades, and placement for " + clip.name + ".");
        }
    }
    if (!tracks.some(audible)) throw new Error("Unmute or solo an audible clip.");
    if (loop && loop.end_sample > length(tracks)) throw new Error("The game loop ends after the arrangement.");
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
        if ($("status").textContent === playbackMessage) status("Playback paused.");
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

async function play(selection = null, tracks = clips.slice(), message = "Live arrangement playback") {
    if (startClock !== null) { pause(); return; }
    const request = ++requestCount;
    preview.pause();
    $("play").disabled = true;
    try {
        await audioContext().resume();
        for (const clip of tracks) {
            await decode(clip);
            if (request !== requestCount) return;
        }
        validation(tracks);
        playhead = selection?.start_sample ?? (playhead >= length(tracks) ? 0 : playhead);
        stopFrame = selection?.end_sample ?? length(tracks);
        const scheduled = context.currentTime + .035;
        for (const clip of tracks) schedule(clip, playhead, stopFrame, scheduled);
        startClock = scheduled - playhead / rate;
        drawTracks();
        $("play").textContent = "Pause mix";
        playbackMessage = message;
        status(message);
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
        if (minimumSamples) layout.minimum_samples = minimumSamples;
        const name = $("session").value;
        const before = signature();
        status(bounce ? "Bouncing through Music Workshop…" : "Saving the session revision…");
        const result = await api("arrange", {name, layout, bounce, export_stems: $("export-stems").checked});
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
    if (ucsEditor.open || event.repeat || event.altKey || event.target.closest("input, textarea, select, [contenteditable]")) return;
    const key = event.key.toLowerCase(), modified = event.ctrlKey || event.metaKey;
    let id;
    if (modified && key === "z") id = event.shiftKey ? "redo" : "undo";
    if (!modified && key === "s" && document.body.dataset.mode === "advanced") id = "split";
    if (!modified && key === " " && !event.target.closest("button, a, summary")) id = "play";
    if (id && !$(id).disabled) {
        event.preventDefault();
        $(id).click();
    }
});
savedSignature = signature();
past = [snapshot()];
const requestedSession = new URLSearchParams(location.search).get("session") ?? "";
revisions(requestedSession).then(() => {
    if (requestedSession && $("revisions").value === requestedSession) $("open").click();
}).catch(error => status(error.message));
refresh();
drawTracks();
