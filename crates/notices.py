"""Writes the licences of what is built into a package of this workspace, which its copies must carry:

    python notices.py fcs-raw-py fcs-raw-py/LICENSE-THIRD-PARTY.txt
"""

import json
import pathlib
import re
import subprocess
import sys

START = """What fcs-raw is built from, and under which licences.

This software is based in part on the work of the Independent JPEG Group.
Its camera colours are worked out from rawtoaces-data, copyright of its contributors, Apache-2.0:
https://github.com/AcademySoftwareFoundation/rawtoaces-data
"""

root, out = sys.argv[1:]
command = ["cargo", "metadata", "--locked", "--format-version", "1"]
told = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
packages = {p["id"]: p for p in told["packages"]}
nodes = {n["id"]: n for n in told["resolve"]["nodes"]}

todo, used = [i for i, p in packages.items() if p["name"] == root], set()
while todo:
    one = todo.pop()
    if one not in used:
        used.add(one)
        # Not what only tests or build scripts need.
        kinds = ((d["pkg"], [k["kind"] for k in d["dep_kinds"]]) for d in nodes[one]["deps"])
        todo += [other for other, kind in kinds if None in kind]

texts, names = {}, []
for p in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    if p["source"] is None:
        # Our own, but for code ported from others, whose notice is in a comment of its file.
        folder = pathlib.Path(p["manifest_path"]).parent
        for file in sorted((folder / "src").rglob("*.rs")):
            comments = re.findall(r"(?:^//(?![/!]).*\n)+", file.read_text(encoding="utf-8"), re.MULTILINE)
            for comment in comments:
                if re.search("^// Copyright", comment, re.MULTILINE):
                    text = re.sub("^// ?", "", comment, flags=re.MULTILINE).strip()
                    texts.setdefault(text, []).append(f"{p['name']}'s {file.relative_to(folder).as_posix()}")
        continue
    name = f"{p['name']} {p['version']}"
    names.append(f"{name}: {p['license']}, {p['repository'] or ', '.join(p['authors'])}")
    for file in sorted(pathlib.Path(p["manifest_path"]).parent.iterdir()):
        if file.is_file() and re.match("licen[cs]e|copying|notice|copyright", file.name, re.IGNORECASE):
            text = file.read_text(encoding="utf-8", errors="replace").strip()
            texts.setdefault(text, []).append(name)
if not names or not any("Kalpanika" in text for text in texts):
    sys.exit(f"not all was found that {root} is built from")

parts = [START, "\n".join(names)]
parts += [f"{'=' * 80}\nOf {', '.join(dict.fromkeys(of))}:\n\n{text}" for text, of in texts.items()]
pathlib.Path(out).write_text("\n\n".join(parts) + "\n", encoding="utf-8", newline="\n")
print(f"{out}: {len(names)} packages, {len(texts)} texts")
