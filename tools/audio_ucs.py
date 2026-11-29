"""Read Universal Category System codes from audio filenames and WAV metadata."""

import csv
from functools import cache
from pathlib import Path
from struct import unpack
from xml.etree.ElementTree import ParseError, fromstring


VERSION = "8.2.1"
UNCLASSIFIED = "UNTAGGED"
CSV = Path(__file__).resolve().parent / "vendor" / f"ucs-{VERSION}.csv"


@cache
def taxonomy():
    with CSV.open(encoding="utf-8-sig", newline="") as stream:
        return {row["CatID"].casefold(): {
            "cat_id": row["CatID"], "category": row["Category"], "subcategory": row["SubCategory"],
            "synonyms": row["Synonyms"],
        } for row in csv.DictReader(stream)}


@cache
def categories():
    return sorted({row["category"] for row in taxonomy().values()})


def category_filter(value):
    value = value.strip().upper()
    if value and value != UNCLASSIFIED and value not in categories():
        raise ValueError("Choose a UCS category or Untagged")
    return value


def canonical_id(value):
    if not isinstance(value, str):
        return None
    row = taxonomy().get(value.strip().casefold())
    return row["cat_id"] if row else None


@cache
def keywords(cat_id):
    return " ".join(taxonomy()[cat_id.casefold()].values()).casefold()


def filename_tag(filename):
    prefix, separator, _ = filename.rsplit("/", 1)[-1].partition("_")
    cat_id = canonical_id(prefix) if separator else None
    return {"cat_id": cat_id, "source": "filename"} if cat_id else None


def riff_chunks(stream, end):
    for _ in range(4096):
        if stream.tell() + 8 > end or len(header := stream.read(8)) != 8:
            return
        kind, length = unpack("<4sI", header)
        start = stream.tell()
        if start + length > end:
            return
        yield kind, length
        stream.seek(start + length + length % 2)


def ixml_cat_id(payload):
    try:
        xml = payload.rstrip(b"\0").decode("utf-8-sig")
        if "<!DOCTYPE" in xml:
            return None
        for element in fromstring(xml).iter():
            if element.tag.rsplit("}", 1)[-1].casefold() == "catid":
                if cat_id := canonical_id(element.text):
                    return cat_id
    except (ParseError, UnicodeError):
        return None
    return None


def wave_cat_id(path):
    size = path.stat().st_size
    with path.open("rb") as stream:
        header = stream.read(12)
        if header[:4] != b"RIFF" or header[8:] != b"WAVE":
            return None
        for kind, length in riff_chunks(stream, min(size, 8 + int.from_bytes(header[4:8], "little"))):
            if kind == b"iXML" and length <= 1024**2:
                if cat_id := ixml_cat_id(stream.read(length)):
                    return cat_id
            elif kind == b"LIST" and length >= 4:
                end = stream.tell() + length
                if stream.read(4) != b"INFO":
                    continue
                for field, count in riff_chunks(stream, end):
                    if field == b"ICAT" and count <= 64:
                        if cat_id := canonical_id(stream.read(count).rstrip(b"\0").decode("latin-1")):
                            return cat_id
    return None


def detect(path):
    if path.suffix.lower() == ".wav" and (cat_id := wave_cat_id(path)):
        return {"cat_id": cat_id, "source": "metadata"}
    return filename_tag(path.name)
