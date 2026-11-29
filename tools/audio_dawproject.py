"""Exchange audio arrangements using DAWproject 1.0."""

import argparse
import copy
import hashlib
import json
import math
import os
from pathlib import Path, PurePosixPath
import shutil
import stat
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZIP_DEFLATED, ZIP_STORED, ZipFile

from audio_mix import (
    MAX_PCM_BYTES, MAX_SECONDS, MAX_TRACKS, SAMPLE_RATES, clip_filters, clip_span, ffmpeg, file_digest,
    input_audio, normalize_session, numeric, stage_stem, wav_layout, wav_pcm_digest,
)
from audio_provenance import DIGEST, saved_source, source_lineage
from audio_review import AUDIO_EXTENSIONS
from audio_session import load, session_digest, validate_known


STATE = "gaw/session.json"
MAX_XML_BYTES = 4 * 1024**2
MAX_STATE_BYTES = 1024**2
LOOP_MARKERS = {"Game loop start": "start_sample", "Game loop end": "end_sample"}
END_MARKER = "Cue end"


def project_path(root, value, *, new=False, suffix=None):
    path = (root / value).resolve(strict=not new)
    if not path.is_relative_to(root) or (suffix and path.suffix.lower() != suffix):
        raise ValueError("Use a project-relative path with the required extension")
    if new and (path.exists() or not path.parent.is_dir()):
        raise ValueError("Choose a new output path with an existing parent")
    if not new and not path.is_file():
        raise ValueError("Select an existing project file")
    return path


def seconds(samples, rate):
    return format(samples / rate, ".17g")


def attributes(**values):
    return {key: str(value) for key, value in values.items()}


def xml_bytes(tree):
    ET.indent(tree, space="  ")
    return ET.tostring(tree, encoding="utf-8", xml_declaration=True)


def add_channel(track, ident, gain, pan=0, mute=False, solo=False, role="regular"):
    values = attributes(id=ident, audioChannels=2, role=role, solo=str(solo).lower())
    if role != "master":
        values["destination"] = "master-channel"
    channel = ET.SubElement(track, "Channel", values)
    ET.SubElement(channel, "Mute", attributes(value=str(mute).lower()))
    ET.SubElement(channel, "Pan", attributes(unit="normalized", value=(pan + 1) / 2))
    ET.SubElement(channel, "Volume", attributes(unit="linear", value=10 ** (gain / 20)))
    return channel


def stage_export(path, root, stage, ffmpeg_name):
    session, sources = load(path, root)
    rate, tracks = session["sample_rate"], session["tracks"]
    hashes = {source: file_digest(source) for source in set(sources)}
    args = argparse.Namespace(ffmpeg=ffmpeg_name)
    project = ET.Element("Project", {"version": "1.0"})
    ET.SubElement(project, "Application", {"name": "Game Asset Workbench", "version": "1.0"})
    transport = ET.SubElement(project, "Transport")
    ET.SubElement(transport, "Tempo", {"value": "120", "unit": "bpm", "id": "tempo"})
    ET.SubElement(transport, "TimeSignature", {"numerator": "4", "denominator": "4"})
    structure = ET.SubElement(project, "Structure")
    arrangement = ET.SubElement(project, "Arrangement")
    lanes = ET.SubElement(arrangement, "Lanes", {"timeUnit": "seconds"})
    master = ET.SubElement(structure, "Track", attributes(id="master", contentType="audio", name="Master"))
    add_channel(master, "master-channel", session["master"]["gain_db"], role="master")
    media, decoded, lineage, printed, clip_ends = {}, {}, {}, [], []
    unverified_sources = 0
    saved = {**session, "tracks": []}
    for i, (clip, source) in enumerate(zip(tracks, sources, strict=True), 1):
        if source not in decoded:
            member = f"audio/source-{i:02d}.wav"
            decoded[source] = (member, *stage_stem(args, source, rate, stage / f"source-{i:02d}.wav"))
        member, wave, channels, length = decoded[source]
        if member not in media:
            try:
                record = saved_source(source)
                if record and record["sha256"] == hashes[source]:
                    original = source_lineage(record)
                    original.setdefault("library_sha256", hashes[source])
                    lineage[member] = {**original, "pcm_sha256": wav_pcm_digest(wave)}
                elif record:
                    unverified_sources += 1
            except (OSError, ValueError, TypeError):
                unverified_sources += 1
        media[member] = wave
        saved["tracks"].append({**clip, "file": member})
        end, left, right = clip_span(clip, length, rate)
        count = right - left
        clip_ends.append(clip["at_sample"] + count)
        source_begin = clip["in_sample"] + left
        fade_in, fade_out = clip["fade_in_samples"], clip["fade_out_samples"]
        window_uses_fade = (fade_in or fade_out) and (left or right != end - clip["in_sample"])
        if any(band["gain_db"] for band in clip["eq"]) or window_uses_fade:
            printed_name = f"clip-{i:02d}.wav"
            output = stage / printed_name
            chain = ",".join(clip_filters(clip, end, left, right))
            ffmpeg(args, ["-v", "error", "-n", *input_audio(wave), "-map", "0:a:0", "-af", chain,
                          "-c:a", "pcm_f32le", output], stage)
            if wav_layout(output) != (rate, channels, count):
                raise ValueError(f"The printed source for {clip['name']} has the wrong shape")
            record = lineage.get(member)
            member, length = "audio/" + printed_name, count
            media[member] = output
            if record:
                lineage[member] = {**record, "pcm_sha256": wav_pcm_digest(output), "transform": "printed"}
            source_begin = fade_in = fade_out = 0
            printed.append(clip["name"])
        track_id = f"track-{i}"
        track = ET.SubElement(structure, "Track", attributes(id=track_id, contentType="audio", name=clip["name"]))
        add_channel(track, f"channel-{i}", clip["gain_db"], clip["pan"], clip["mute"], clip["solo"])
        lane = ET.SubElement(lanes, "Lanes", {"track": track_id})
        clips = ET.SubElement(lane, "Clips")
        entry = ET.SubElement(clips, "Clip", attributes(name=clip["name"], time=seconds(clip["at_sample"], rate),
            duration=seconds(count, rate), contentTimeUnit="seconds", playStart=seconds(source_begin, rate),
            playStop=seconds(source_begin + count, rate), fadeTimeUnit="seconds",
            fadeInTime=seconds(fade_in, rate), fadeOutTime=seconds(fade_out, rate)))
        audio = ET.SubElement(entry, "Audio", attributes(timeUnit="seconds", channels=channels, sampleRate=rate,
                                                       duration=seconds(length, rate)))
        ET.SubElement(audio, "File", {"path": member})
    length = max(session.get("minimum_samples", 0), *clip_ends)
    if session["loop"] and session["loop"]["end_sample"] > length:
        raise ValueError("The game loop ends after the arrangement")
    markers = ET.SubElement(arrangement, "Markers", {"timeUnit": "seconds"})
    if session["loop"]:
        for name, key in LOOP_MARKERS.items():
            ET.SubElement(markers, "Marker", attributes(name=name, time=seconds(session["loop"][key], rate)))
    ET.SubElement(markers, "Marker", attributes(name=END_MARKER, time=seconds(length, rate)))
    metadata = ET.Element("MetaData")
    ET.SubElement(metadata, "Title").text = path.parent.name if path.name == "mix-session.json" else path.stem
    if sum(file.stat().st_size for file in media.values()) > MAX_PCM_BYTES:
        raise ValueError("The embedded audio exceeds the 4 GiB interchange budget")
    if load(path, root)[0] != session or any(file_digest(source) != digest for source, digest in hashes.items()):
        raise ValueError("The session or a source changed during export.")
    project_data = xml_bytes(project)
    native = {"schema_version": 1, "project_sha256": hashlib.sha256(project_data).hexdigest(), "session": saved,
              "media_sha256": {member: file_digest(file) for member, file in media.items()}}
    if lineage:
        native["library_sources"] = lineage
    state_data = json.dumps(native, allow_nan=False).encode("utf-8")
    if len(state_data) > MAX_STATE_BYTES:
        raise ValueError("The GAW state exceeds the interchange size limit")
    bundle = stage / "project.dawproject"
    with ZipFile(bundle, "x", ZIP_DEFLATED, compresslevel=3) as package:
        package.writestr("project.xml", project_data)
        package.writestr("metadata.xml", xml_bytes(metadata))
        package.writestr(STATE, state_data)
        for member, file in media.items():
            package.write(file, member)
    if any(file_digest(source) != digest for source, digest in hashes.items()):
        raise ValueError("A source changed while the archive was being written.")
    return bundle, {"tracks": len(tracks), "embedded_audio_files": len(media), "printed_clips": printed,
                    "sample_rate": rate, "sample_frames": length, "session_sha256": session_digest(session),
                    "loop": session["loop"], "mastering_in_gaw_state": True,
                    "library_source_records": len(lineage), "unverified_library_sources": unverified_sources}


def export_project(session, root, output, ffmpeg_name):
    source = project_path(root, session)
    output = project_path(root, output, new=True, suffix=".dawproject")
    with TemporaryDirectory(prefix="gaw-dawproject-", dir=output.parent) as folder:
        bundle, report = stage_export(source, root, Path(folder), ffmpeg_name)
        if os.name == "nt":
            bundle.rename(output)
        else:
            os.link(bundle, output)
    return {**report, "file": output.relative_to(root).as_posix(), "sha256": file_digest(output)}


def archive_entries(package):
    entries = {}
    names = set()
    data_bytes = 0
    for item in package.infolist():
        name = item.filename.removesuffix("/")
        parts = PurePosixPath(name)
        if (not name or name != parts.as_posix() or parts.is_absolute() or ".." in parts.parts or name == "."
            or any(c in name for c in ("\\", ":")) or any(ord(c) < 32 for c in name)
            or name.casefold() in names or stat.S_ISLNK(item.external_attr >> 16) or item.flag_bits & 1):
            raise ValueError("DAWproject contains an unsafe or duplicate archive path")
        if item.compress_type not in (ZIP_STORED, ZIP_DEFLATED):
            raise ValueError("Use a standard stored or deflated DAWproject ZIP")
        names.add(name.casefold())
        if not item.is_dir():
            entries[name] = item
            data_bytes += item.file_size
    if len(names) > 10000 or data_bytes > MAX_PCM_BYTES + 2 * MAX_XML_BYTES:
        raise ValueError("The archive exceeds the supported DAWproject size")
    if "project.xml" not in entries:
        raise ValueError("DAWproject needs a project.xml entry")
    return entries


def small_member(package, member, limit):
    if member.file_size > limit:
        raise ValueError(f"{member.filename} is too large")
    with package.open(member) as file:
        content = file.read(limit + 1)
    if len(content) > limit:
        raise ValueError(f"{member.filename} is too large")
    return content


def parse_project(content):
    document = content.decode("utf-8-sig")
    if "<!DOCTYPE" in document or "<!ENTITY" in document:
        raise ValueError("DAWproject XML must use plain UTF-8 without a document type")
    tree = ET.fromstring(document)
    if tree.tag != "Project" or tree.get("version") != "1.0" or tree.find("Application") is None:
        raise ValueError("Select a DAWproject 1.0 project")
    return tree


class EmbeddedAudio:
    def __init__(self, package, entries, workspace, ready, rate, ffmpeg_name):
        self.package, self.entries = package, entries
        self.workspace, self.ready, self.rate = workspace, ready, rate
        self.args = argparse.Namespace(ffmpeg=ffmpeg_name)
        self.originals, self.audio = {}, {}
        self.decoded_bytes = 0
        (ready / "stems").mkdir()

    def original(self, member):
        if not isinstance(member, str) or member not in self.entries:
            raise ValueError("Embed all referenced audio in the DAWproject file")
        suffix = PurePosixPath(member).suffix.lower()
        if suffix not in AUDIO_EXTENSIONS:
            raise ValueError("The archive refers to an unsupported audio format")
        if member not in self.originals:
            original = self.workspace / f"audio-{len(self.originals) + 1:02d}{suffix}"
            with self.package.open(self.entries[member]) as source, original.open("xb") as output:
                shutil.copyfileobj(source, output, length=1024**2)
            self.originals[member] = original
        return self.originals[member]

    def prepare(self, member, speed=1.0):
        key = (member, speed)
        if key in self.audio:
            return self.audio[key]
        original = self.prepare(member) if speed != 1 else None
        if len(self.audio) >= MAX_TRACKS:
            raise ValueError(f"Use up to {MAX_TRACKS} distinct audio sources or speeds")
        name = f"stems/{len(self.audio) + 1:02d}.wav"
        target = self.ready / name
        if speed == 1:
            source, channels, length = stage_stem(self.args, self.original(member), self.rate, target)
            if source != target:
                shutil.copyfile(source, target)
        else:
            base, source_frames = original
            length = round(source_frames / speed)
            if not 0 < length <= self.rate * MAX_SECONDS:
                raise ValueError("The tempo-adjusted clip exceeds the audio timeline")
            # Chain modest factors to preserve pitch over a large tempo change.
            passes = max(1, math.ceil(abs(math.log2(speed))))
            ratio = speed ** (1 / passes)
            filters = [f"atempo={ratio:.17g}"] * passes
            filters.extend([f"apad=whole_len={length}", f"atrim=end_sample={length}"])
            ffmpeg(self.args, ["-v", "error", "-n", *input_audio(self.ready / base), "-map", "0:a:0",
                               "-af", ",".join(filters), "-c:a", "pcm_f32le", target], self.workspace)
            if wav_layout(target) is None or wav_layout(target)[2] != length:
                raise ValueError("The tempo-adjusted WAV has an unexpected sample count")
        self.decoded_bytes += target.stat().st_size
        if self.decoded_bytes > MAX_PCM_BYTES:
            raise ValueError("Decoded audio exceeds the 4 GiB interchange budget")
        self.audio[key] = name, length
        return self.audio[key]


def decimal(value, label, low=-1e6, high=1e6):
    try:
        n = float(value)
    except (TypeError, ValueError) as error:
        raise ValueError(f"{label} needs a number") from error
    return numeric(n, low, high, label)


def enabled(element, setting, default=True):
    return element.get(setting, str(default).lower()) in ("true", "1")


def channel_controls(channel):
    if channel is None:
        return {"gain_db": 0, "pan": 0, "mute": False, "solo": False}
    level = channel.find("Volume")
    pan = channel.find("Pan")
    mute = channel.find("Mute")
    value = decimal(level.get("value", "1"), "Channel level") if level is not None else 1
    unit = level.get("unit", "linear") if level is not None else "linear"
    if unit not in ("linear", "decibel") or (unit == "linear" and value < 0):
        raise ValueError("Use linear gain or decibels for channel volume")
    gain = value if unit == "decibel" else 20 * math.log10(max(value, 1e-12))
    if pan is not None and pan.get("unit") != "normalized":
        raise ValueError("Use normalized channel pan")
    balance = decimal(pan.get("value", ".5"), "Channel pan", 0, 1) * 2 - 1 if pan is not None else 0
    return {"gain_db": max(-96, gain), "pan": balance, "mute": (unit == "linear" and value == 0)
            or (mute is not None and enabled(mute, "value", False)), "solo": enabled(channel, "solo", False)}


class Arrangement:
    def __init__(self, project, audio):
        self.project, self.audio, self.rate = project, audio, audio.rate
        self.tracks, self.notices = [], set()
        self.items = {}
        for node in project.iter():
            ident = node.get("id")
            if ident:
                if ident in self.items:
                    raise ValueError("DAWproject contains duplicate IDs")
                self.items[ident] = node
        tempo = project.find("Transport/Tempo")
        self.bpm = decimal(tempo.get("value", "120"), "Tempo", 1, 1000) if tempo is not None else 120
        self.tempo_changes = project.findall(".//TempoAutomation/RealPoint")
        tempo_id = tempo.get("id") if tempo is not None else None
        self.tempo_changes += [point for lane in project.iter("Points")
                               if tempo_id and lane.find("Target") is not None
                               and lane.find("Target").get("parameter") == tempo_id
                               for point in lane.findall("RealPoint")]
        if any(node.tag in {"Devices", "Sends"} and len(node) for node in project.iter()):
            self.notices.add("Imported the embedded audio and channel controls. Devices and sends stay in the source project.")
        if any(node.tag == "Notes" and len(node) for node in project.iter()):
            self.notices.add("The source project has instrument clips. Import their audio prints to add them to the mix.")
        if any(node.tag == "Points" and len(node) for node in project.iter()):
            self.notices.add("The imported balance uses the saved static channel settings.")

    def seconds(self, value, unit, label):
        clock = decimal(value, label)
        if unit == "seconds":
            return clock
        if unit != "beats":
            raise ValueError("DAWproject time must use seconds or beats")
        if any(abs(decimal(point.get("value"), "Tempo automation") - self.bpm) > 1e-7 for point in self.tempo_changes):
            raise ValueError("Save beat-timed audio in seconds before importing a variable-tempo project")
        return clock * 60 / self.bpm

    def channel(self, track_id):
        if track_id is None:
            return channel_controls(None), "Audio"
        track = self.items.get(track_id)
        if track is None or track.tag != "Track":
            raise ValueError("An arrangement lane refers to a missing track")
        channel = track.find("Channel")
        values = channel_controls(channel)
        values["mute"] = values["mute"] or not enabled(track, "loaded")
        destination = channel.get("destination") if channel is not None else None
        seen = set()
        while destination:
            bus = self.items.get(destination)
            if bus is None or bus.tag != "Channel" or destination in seen:
                raise ValueError("The mixer destination is missing or circular")
            if bus.get("role") == "master":
                break
            seen.add(destination)
            controls = channel_controls(bus)
            if controls["pan"]:
                self.notices.add("Group pan stays in the source project.")
            values["gain_db"] += controls["gain_db"]
            values["mute"] |= controls["mute"]
            values["solo"] |= controls["solo"]
            destination = bus.get("destination")
        if channel is not None and channel.get("role") == "master":
            values = channel_controls(None)
        return values, track.get("name", "Audio")

    def leaf(self, audio, origin, view, clip, track, speed=1.0):
        media = audio.find("File")
        if media is None or enabled(media, "external", False):
            raise ValueError("Embed the audio file before importing this project")
        file_name, total = self.audio.prepare(media.get("path"), speed)
        base_start, base_end, fade_in, fade_out, mute, name = clip
        trim_start = max(0, round((base_start - origin) * self.rate))
        trim_end = min(total, round((base_end - origin) * self.rate))
        first = max(trim_start, round((view[0] - origin) * self.rate))
        last = min(trim_end, round((view[1] - origin) * self.rate))
        if first >= last:
            return
        at = round(origin * self.rate) + first
        patch, track_name = self.channel(track)
        patch["mute"] |= mute
        adjusted = {"file": file_name, "name": (name or track_name)[:80], "at_sample": at,
                    "in_sample": trim_start, "out_sample": trim_end,
                    "fade_in_samples": min(trim_end - trim_start, round(fade_in * self.rate)),
                    "fade_out_samples": min(trim_end - trim_start, round(fade_out * self.rate)), **patch}
        if first != trim_start or last != trim_end:
            adjusted["window"] = {"start_sample": first - trim_start, "end_sample": last - trim_start}
        self.tracks.append(adjusted)
        if len(self.tracks) > MAX_TRACKS:
            raise ValueError(f"Import uses up to {MAX_TRACKS} audible or muted clips per GAW session")

    def warped_leaf(self, node, origin, view, clip, track, unit):
        audio = node.find("Audio")
        points = [(self.seconds(point.get("time"), unit, "Warp position"),
                   self.seconds(point.get("contentTime"), node.get("contentTimeUnit", "seconds"), "Source position"))
                  for point in node.findall("Warp")]
        if audio is None or len(points) < 2:
            raise ValueError("A warped audio clip needs embedded audio and at least two warp points")
        first, last = points[0], points[-1]
        if last[0] <= first[0] or last[1] <= first[1]:
            raise ValueError("Audio warp points must advance in both timelines")
        speed = (last[1] - first[1]) / (last[0] - first[0])
        if any(abs((t - first[0]) * speed + first[1] - y) > .5 / self.rate for t, y in points):
            raise ValueError("Consolidate audio with changing stretch rates before importing")
        if abs(speed - 1) < 1e-8:
            speed = 1
        else:
            self.notices.add("Constant-rate warps were printed with pitch-preserving audio stretching.")
        self.leaf(audio, origin + first[0] - first[1] / speed, view, clip, track, speed)

    def walk(self, node, origin, view, unit="beats", track=None, clip=None, depth=0):
        if depth > 32:
            raise ValueError("The arrangement contains deeply nested or circular clips")
        if node.tag != "Clip":
            unit = node.get("timeUnit", unit)
        track = node.get("track", track)
        if node.tag in {"Lanes", "Clips"}:
            for child in node:
                self.walk(child, origin, view, unit, track, clip, depth + 1)
        elif node.tag == "Clip":
            self.walk_clip(node, origin, view, unit, track, clip, depth)
        elif node.tag == "Audio":
            self.leaf(node, origin, view, clip or (*view, 0, 0, False, ""), track)
        elif node.tag == "Warps" and (clip or node.find("Audio") is not None):
            self.warped_leaf(node, origin, view, clip or (*view, 0, 0, False, ""), track, unit)

    def walk_clip(self, node, origin, view, unit, track, parent, depth):
        item = next(iter(node), None)
        if item is None:
            item = self.items.get(node.get("reference"))
            if item is None and node.get("reference"):
                raise ValueError("An audio clip refers to missing timeline content")
        if item is None or item.tag not in {"Audio", "Warps", "Clips", "Lanes"}:
            return
        local_unit = node.get("contentTimeUnit", unit)
        start = origin + self.seconds(node.get("time"), unit, "Clip start")
        offset = self.seconds(node.get("playStart", "0"), local_unit, "Clip source start")
        stop = node.get("playStop")
        usable = None if stop is None else self.seconds(stop, local_unit, "Clip source end") - offset
        if node.get("duration") is not None:
            duration = self.seconds(node.get("duration"), unit, "Clip duration")
        else:
            if usable is None:
                raise ValueError("An audio clip needs a duration or playStop")
            duration = usable
        if usable is not None and node.get("loopEnd") is None:
            duration = min(duration, usable)
        if duration <= 0:
            raise ValueError("Audio clips need a positive duration")
        if parent is None and (abs(start) > MAX_SECONDS or duration > MAX_SECONDS):
            raise ValueError("The audio clip is outside the GAW timeline limit")
        visible = max(start, view[0]), min(start + duration, view[1])
        if visible[0] >= visible[1]:
            return
        if node.get("loopEnd") is not None:
            loop_end = self.seconds(node.get("loopEnd"), local_unit, "Clip loop end")
            if offset + duration > loop_end + .5 / self.rate:
                raise ValueError("Consolidate repeating item loops before importing")
        fade_unit = node.get("fadeTimeUnit", unit)
        fades = [self.seconds(node.get(field, "0"), fade_unit, "Clip fade") for field in ("fadeInTime", "fadeOutTime")]
        if min(fades) < 0 or (any(fades) and item.tag in {"Lanes", "Clips"}):
            raise ValueError("Print crossfades and fades on nested clip groups before importing")
        muted = not enabled(node, "enable") or (parent is not None and parent[4])
        clip = (start, start + duration, *fades, muted, node.get("name") or (parent[5] if parent else ""))
        self.walk(item, start - offset, visible, local_unit, track, clip, depth + 1)

    def session(self):
        arrangement = self.project.find("Arrangement")
        if arrangement is None:
            raise ValueError("The project needs an audio arrangement")
        lanes = arrangement.find("Lanes")
        if lanes is None:
            raise ValueError("The project has no arranged audio")
        self.walk(lanes, 0, (-MAX_SECONDS, 2 * MAX_SECONDS))
        if not self.tracks:
            raise ValueError("The project has no arranged audio clips")
        master_channel = next((node for node in self.project.iter("Channel") if node.get("role") == "master"), None)
        master = channel_controls(master_channel)
        if master["pan"]:
            self.notices.add("Master pan stays in the source project.")
        if master["mute"]:
            for clip in self.tracks:
                clip["mute"] = True
        marks = {}
        for marker_lane in arrangement.findall("Markers"):
            for marker in marker_lane.findall("Marker"):
                name = marker.get("name")
                if name in (*LOOP_MARKERS, END_MARKER):
                    key = LOOP_MARKERS.get(name, "minimum_samples")
                    marks[key] = round(self.seconds(marker.get("time"), marker_lane.get("timeUnit", "beats"),
                                                    "Arrangement marker") * self.rate)
        earliest = min(0, *marks.values(), *(clip["at_sample"] for clip in self.tracks))
        if earliest < 0:
            for clip in self.tracks:
                clip["at_sample"] -= earliest
            marks = {key: position - earliest for key, position in marks.items()}
            self.notices.add(f"The arrangement was shifted {-earliest} samples to retain its pickup before zero.")
        loop = {key: marks[key] for key in LOOP_MARKERS.values() if key in marks}
        if loop and len(loop) != 2:
            raise ValueError("Keep both game-loop markers in the arrangement")
        session = {"schema_version": 1, "sample_rate": self.rate, "tracks": self.tracks, "loop": loop or None,
                   "master": {"gain_db": master["gain_db"]}}
        if "minimum_samples" in marks:
            session["minimum_samples"] = marks["minimum_samples"]
        return session


def read_gaw_state(package, entries):
    if STATE not in entries:
        return None
    saved = json.loads(small_member(package, entries[STATE], MAX_STATE_BYTES))
    return saved if isinstance(saved, dict) and saved.get("schema_version") == 1 else None


def native_state(saved, project_data, rate):
    if saved is None:
        return None
    session = saved.get("session")
    if saved.get("project_sha256") != hashlib.sha256(project_data).hexdigest() or not isinstance(session, dict):
        return None
    if session.get("sample_rate") not in SAMPLE_RATES or rate not in (None, session["sample_rate"]):
        return None
    hashes = saved.get("media_sha256")
    tracks = session.get("tracks")
    if not isinstance(hashes, dict) or not 1 <= len(hashes) <= 2 * MAX_TRACKS:
        raise ValueError("The saved GAW media map is invalid")
    if not isinstance(tracks, list) or not 1 <= len(tracks) <= MAX_TRACKS or any(
        not isinstance(clip, dict) or not isinstance(clip.get("file"), str) or clip["file"] not in hashes for clip in tracks
    ):
        raise ValueError("The saved GAW session has invalid media references")
    return saved


def library_sources(saved):
    if saved is None or "library_sources" not in saved:
        return {}
    rows, hashes = saved["library_sources"], saved.get("media_sha256")
    if not isinstance(rows, dict) or len(rows) > 2 * MAX_TRACKS or not isinstance(hashes, dict):
        raise ValueError("The saved GAW library source map is invalid")
    links = {}
    for member, row in rows.items():
        raw = hashes.get(member)
        if not isinstance(row, dict) or not isinstance(raw, str) or not DIGEST.fullmatch(raw):
            raise ValueError("A library source needs a verified media checksum")
        pcm = row.get("pcm_sha256")
        if pcm is not None and (not isinstance(pcm, str) or not DIGEST.fullmatch(pcm)):
            raise ValueError("Invalid PCM checksum in the GAW library source map")
        lineage = source_lineage(row)
        if "library_sha256" not in lineage:
            raise ValueError("A library source needs the original library checksum")
        links[member] = {"source": lineage, "sha256": raw, "pcm_sha256": pcm}
    return links


def reference_sources(path):
    with ZipFile(path) as package:
        return library_sources(read_gaw_state(package, archive_entries(package)))


def matching_source(member, path, links):
    exact = links.get(member)
    raw = file_digest(path)
    pcm = None
    for kind in ("sha256", "pcm_sha256"):
        if kind == "pcm_sha256":
            pcm = wav_pcm_digest(path) if path.suffix.lower() == ".wav" else None
        digest = raw if kind == "sha256" else pcm
        if digest is None:
            continue
        if exact is not None and exact[kind] == digest:
            return exact["source"]
        matches = [record["source"] for record in links.values() if record[kind] == digest]
        if matches:
            # A renamed member can match only if its origin is unambiguous.
            return matches[0] if all(source == matches[0] for source in matches[1:]) else None
    return None


def imported_library_sources(audio, used_files, links):
    if not links:
        return []
    records = []
    for (member, speed), (name, _) in audio.audio.items():
        if name not in used_files:
            continue
        source = matching_source(member, audio.original(member), links)
        if source is None:
            continue
        record = {**source, "copy": name, "sha256": file_digest(audio.ready / name)}
        if speed != 1:
            record.setdefault("transform", "retimed")
        records.append(record)
    return records


def import_project(project, root, output, ffmpeg_name, rate=None, reference=None, *, source_reaper=None, notices=()):
    source = project_path(root, project, suffix=".dawproject")
    original = project_path(root, reference, suffix=".dawproject") if reference is not None else None
    output = project_path(root, output, new=True)
    digest = file_digest(source)
    with TemporaryDirectory(prefix="gaw-dawproject-", dir=output.parent) as folder, ZipFile(source) as package:
        workspace = Path(folder)
        ready = workspace / "ready"
        ready.mkdir()
        entries = archive_entries(package)
        project_data = small_member(package, entries["project.xml"], MAX_XML_BYTES)
        document = parse_project(project_data)
        state = read_gaw_state(package, entries)
        saved = native_state(state, project_data, rate)
        links = reference_sources(original) if original is not None else library_sources(state)
        target_rate = saved["session"]["sample_rate"] if saved else rate or 48000
        if type(target_rate) is not int or target_rate not in SAMPLE_RATES:
            raise ValueError("Use 44100, 48000, or 96000 Hz for the imported session")
        audio = EmbeddedAudio(package, entries, workspace, ready, target_rate, ffmpeg_name)
        notices = list(notices)
        intact = saved and all(member in entries and file_digest(audio.original(member)) == expected
                              for member, expected in saved["media_sha256"].items())
        if intact:
            session = copy.deepcopy(saved["session"])
            for clip in session["tracks"]:
                clip["file"], _ = audio.prepare(clip["file"])
            mode = "gaw_round_trip"
        else:
            arrangement = Arrangement(document, audio)
            session = arrangement.session()
            notices.extend(sorted(arrangement.notices))
            mode = "dawproject"
        normalized, sources = normalize_session(session, ready)
        validate_known(normalized, sources)
        used = {clip["file"] for clip in normalized["tracks"]}
        records = imported_library_sources(audio, used, links)
        derived = sum("transform" in record for record in records)
        linked = len(records) - derived
        if linked:
            notices.append(f"Linked {linked} library {'source' if linked == 1 else 'sources'}.")
        if derived:
            notices.append(f"Recorded the library origin for {derived} printed or stretched "
                           f"{'source' if derived == 1 else 'sources'}.")
        if links and len(records) < len(used):
            count = len(used) - len(records)
            notices.append(f"{count} {'source did' if count == 1 else 'sources did'} not match a library record.")
        if original is not None and not links:
            notices.append("The reference archive has no GAW library source records.")
        if file_digest(source) != digest:
            raise ValueError("The DAWproject file changed during import")
        base = output.relative_to(root)
        for clip in normalized["tracks"]:
            clip["file"] = (base / clip["file"]).as_posix()
        report = {"mode": mode, "session": (base / "mix-session.json").as_posix(), "sample_rate": target_rate,
                  "tracks": len(normalized["tracks"]), "imported_audio_files": len(audio.audio),
                  "source_sha256": digest, "notices": notices,
                  "linked_library_sources": linked, "derived_library_sources": derived}
        if source_reaper is not None:
            report["source_reaper"] = source_reaper
        (ready / "mix-session.json").write_text(json.dumps(normalized, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        (ready / "dawproject-import.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        if records:
            library_report = {"sources": records, "sample_rate": target_rate, "dawproject_sha256": digest}
            (ready / "import-report.json").write_text(json.dumps(library_report, indent=2, allow_nan=False) + "\n",
                                                     encoding="utf-8")
        if output.exists():
            raise ValueError("Choose a new import folder")
        ready.rename(output)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    exporter = actions.add_parser("export")
    exporter.add_argument("--session", type=Path, required=True)
    exporter.add_argument("--output", type=Path, required=True)
    importer = actions.add_parser("import")
    importer.add_argument("--project", type=Path, required=True)
    importer.add_argument("--out-dir", type=Path, required=True)
    importer.add_argument("--sample-rate", type=int, choices=SAMPLE_RATES)
    importer.add_argument("--reference", type=Path, help="The original GAW DAWproject export")
    for action in (exporter, importer):
        action.add_argument("--project-root", type=Path, default=Path.cwd())
        action.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        if args.action == "export":
            result = export_project(args.session, root, args.output, args.ffmpeg)
        else:
            result = import_project(args.project, root, args.out_dir, args.ffmpeg, args.sample_rate, args.reference)
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, RecursionError, OverflowError, BadZipFile, ET.ParseError,
            TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
