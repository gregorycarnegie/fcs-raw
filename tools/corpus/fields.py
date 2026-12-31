"""What fcs-raw and ExifTool say of the same photos, field by field.

    cargo run --release --example fields -- <folder> > fields.tsv
    python tools/corpus/fields.py fields.tsv <folder> <exiftool> [<exiftool's own>.json]

<exiftool> is the program, or `perl <its script>`. What it says is kept in the JSON file, if one is
named, and read from there the next time. Prints a table for docs/METADATA.md, then every file on
which the two differ: that is for people to look at, not to be published, as it names files.
"""

import csv
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

# Ours, theirs in the order they are looked at, and how close two numbers are to be the same.
FIELDS = [
    ("Model", ["Model"], None),
    ("ISO", ["ISO"], 0.006),
    ("Shutter", ["ExposureTime"], 0.02),
    ("Aperture", ["FNumber"], 0.02),
    ("FocalLength", ["FocalLength"], 0.02),
    ("FocalLength35", ["FocalLengthIn35mmFormat"], 0.02),
    ("Bias", ["ExposureCompensation"], 0.02),
    ("Taken", ["DateTimeOriginal"], None),
    ("Subsecond", ["SubSecTimeOriginal"], None),
    ("Offset", ["OffsetTimeOriginal"], None),
    ("Orientation", ["Orientation"], None),
    ("Lens", ["LensModel"], None),
    ("ShutterCount", ["ShutterCount", "FujiFilm:ImageCount"], 0),
    ("MechanicalCount", ["MechanicalShutterCount"], 0),
    ("Program", ["ExposureProgram"], 0),
    ("Metering", ["MeteringMode"], 0),
    ("Flash", ["Flash"], 0),
    ("Artist", ["Artist"], None),
    ("Copyright", ["Copyright"], None),
    ("BodySerial", ["SerialNumber"], None),
    ("LensSerial", ["LensSerialNumber"], None),
    ("Latitude", ["GPSLatitude"], 1e-6),
    ("Longitude", ["GPSLongitude"], 1e-6),
]
# EXIF's own directory first, then the rest: the maker note's words for a field are not EXIF's.
GROUPS = ["ExifIFD", "IFD0", "GPS", "Composite"]


def ask(tool, folder, names):
    tags = sorted({t for _, theirs, _ in FIELDS for t in theirs})
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False, encoding="utf-8") as f:
        f.write("\n".join(names))
    try:
        run = [*tool, "-fast", "-n", "-json", "-a", "-G1", "-s", "-charset", "filename=utf8"]
        run += [f"-{t}" for t in tags] + ["-@", f.name]
        out = subprocess.run(run, cwd=folder, capture_output=True, check=False)
        return json.loads(out.stdout or b"[]")
    finally:
        os.unlink(f.name)


# Of these, nought is how a camera says that it does not know.
NEVER_NOUGHT = {"ISO", "Shutter", "Aperture", "FocalLength", "FocalLength35", "Program"}
NEVER_NOUGHT |= {"Metering", "Orientation", "ShutterCount", "MechanicalCount", "BodySerial"}


def is_blank(v, field):
    text = str(v).strip()
    if field in ("Latitude", "Longitude"):
        return text in ("", "0") or abs(float(text)) > 180
    if field in ("ISO", "Aperture") and text.startswith("0 "):
        return is_blank(text[2:], field)
    if text.lower() in ("", "n/a", "undef", "inf"):
        return True
    return not text.strip(" 0.:-+/") and (field in NEVER_NOUGHT or text not in ("0", "+00:00"))


def candidates(row, tags, field):
    """What ExifTool gives for the first of `tags`, each value that differs once."""
    out = []
    for tag in tags:
        found = [(k.split(":")[0], v) for k, v in row.items() if f":{k}".endswith(f":{tag}")]
        order = lambda kv: GROUPS.index(kv[0]) if kv[0] in GROUPS else len(GROUPS)
        out += [v for _, v in sorted(found, key=order) if not is_blank(v, field)]
    return out


def is_same(ours, theirs, near, field):
    if field == "Taken":
        return ours == re.sub(r"^(\d+)[:-](\d+)[:-](\d+) ", r"\1-\2-\3T", str(theirs))[:19]
    if field == "Offset":
        found = re.fullmatch(r"([+-]?)(\d\d):(\d\d)", str(theirs).strip())
        if not found:
            return str(theirs).strip() == "Z" and int(ours) == 0
        sign, hours, minutes = found.groups()
        return int(ours) == (-1 if sign == "-" else 1) * (int(hours) * 60 + int(minutes))
    if near is None:
        plain = lambda v: " ".join(str(v).replace("\0", " ").split()).strip(" .").lower()
        a, b = plain(ours), plain(theirs)
        if a.isdigit() and b.isdigit():
            return int(a) == int(b)
        return a == b
    try:
        # Nikon writes two numbers for the sensitivity: the second is the one.
        a, b = float(ours), float(str(theirs).split()[-1])
    except ValueError:
        return False
    return abs(a - b) <= near * (max(abs(a), abs(b)) if near < 1e-3 or field != "Bias" else 1) + 1e-9


def main():
    ours_path, folder, tool, *kept = sys.argv[1:]
    with open(ours_path, encoding="utf-8", newline="") as f:
        ours = {r["File"]: r for r in csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE)}
    if kept and os.path.exists(kept[0]):
        with open(kept[0], encoding="utf-8") as f:
            rows = json.load(f)
    else:
        names = sorted(ours)
        with ThreadPoolExecutor(8) as pool:
            parts = pool.map(lambda i: ask(shlex.split(tool), folder, names[i::8]), range(8))
            rows = [row for part in parts for row in part]
        if kept:
            with open(kept[0], "w", encoding="utf-8") as f:
                json.dump(rows, f)
    theirs = {r["SourceFile"].replace("\\", "/"): r for r in rows}
    both = sorted(set(ours) & set(theirs))
    models = {ours[n]["Model"] for n in both}
    print(f"{len(both)} files of {len(models)} models\n")
    print("| Field | The same | Another of its values | Different | Only here | Only ExifTool |")
    print("|---|---|---|---|---|---|")
    apart = []
    for field, tags, near in FIELDS:
        counts = [0] * 5
        for name in both:
            own, found = ours[name][field], candidates(theirs[name], tags, field)
            if own == "" and not found:
                continue
            if own == "" or not found:
                kind = 4 if own == "" else 3
            elif is_same(own, found[0], near, field):
                kind = 0
            else:
                kind = 1 if any(is_same(own, v, near, field) for v in found) else 2
            counts[kind] += 1
            if kind in (2, 4):
                apart.append((field, name, own, found[:4]))
        print(f"| {field} | " + " | ".join(f"{n:,}" for n in counts) + " |")
    print()
    for line in apart:
        print(*line, sep="\t")


if __name__ == "__main__":
    main()
