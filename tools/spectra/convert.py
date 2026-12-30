"""Makes the folder that FCS_RAW_SPECTRA names, for the test of skin tones, from what others have measured.

    python convert.py <sources> <out>

docs/COLOR.md says where each source comes from. In <sources>:
    rawtoaces-data/      a clone, for the cameras, the observer and the training reflectances
    nist-skin.csv        NIST's skin of 100 people
    issa.csv             optional: the data sheet of the International Skin Spectra Archive, as CSV
    nature.csv           Reflectance_v1-2.csv of Morimoto et al.'s natural objects
    urban.csv            LUMA_SLUM_SW.csv of the Spectral Library of Impervious Urban Materials
    cie-lamps.csv        the CIE's lamps, already as this script writes them: D50, D65, FL2, FL4, FL11,
                         FL12, FL3.1, FL3.4, FL3.12, LED-B1 to B4, LED-BH1, LED-RGB1 and LED-V1

Every file written has a row for each spectrum: its name, then 81 values from 380 to 780 nm by 5.
"""
import csv
import json
import math
import sys
from pathlib import Path

NM = range(380, 781, 5)


def at(points, nm):
    """The value at `nm` between `points`, held at the ends."""
    if nm <= points[0][0]:
        return points[0][1]
    for (a, one), (b, two) in zip(points, points[1:]):
        if nm <= b:
            return one + (two - one) * (nm - a) / (b - a)
    return points[-1][1]


def write(path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", newline="", encoding="utf-8") as f:
        csv.writer(f).writerows([name, *(f"{v:.6g}" for v in values)] for name, values in rows)
    print(path, len(rows))


def table(path, encoding="utf-8-sig"):
    return list(csv.reader(open(path, encoding=encoding)))


def main(src, out):
    data = src / "rawtoaces-data" / "data"

    def read(path):
        file = json.load(open(path, encoding="utf-8"))
        rows = file["spectral_data"]["data"]["main"]
        return file["header"], list(zip(*(rows[str(nm)] for nm in NM)))

    write(out / "observer.csv", list(zip("xyz", read(data / "cmf" / "cmf_1931.json")[1])))
    cameras = []
    for path in sorted((data / "camera").iterdir()):
        header, channels = read(path)
        name = f"{header['manufacturer']}|{header['model']}"
        cameras += [(f"{name}|{c}", v) for c, v in zip("rgb", channels)]
    write(out / "cameras.csv", cameras)

    nist = table(src / "nist-skin.csv", "latin-1")
    head = next(i for i, row in enumerate(nist) if row[0].startswith("Wavelength"))
    body = [row for row in nist[head + 1 :] if row[0].strip()]
    people = [i for i, name in enumerate(nist[head]) if name.strip() == "Average"]
    spectra = [[(float(row[0]), float(row[i])) for row in body] for i in people]
    write(out / "skin" / "nist.csv", [(f"{n + 1}", [at(s, nm) for nm in NM]) for n, s in enumerate(spectra)])

    if (src / "issa.csv").exists():
        # Each person's cheeks and forehead, as one.
        faces = {}
        for row in table(src / "issa.csv")[12:]:
            if not row[0].strip() or not row[6].strip() or int(float(row[6])) not in (2, 3, 6):
                continue
            points = [(360 + 10 * i, float(v) / 100) for i, v in enumerate(row[13:52]) if v.strip()]
            if len(points) >= 31:
                faces.setdefault("|".join(row[1:4]), []).append([at(points, nm) for nm in NM])
        mean = [(name, [sum(v) / len(v) for v in zip(*all_)]) for name, all_ in faces.items()]
        write(out / "skin" / "issa.csv", mean)

    training = read(data / "training" / "training_spectral.json")[1]
    write(out / "things" / "training.csv", [(f"{n}", v) for n, v in enumerate(training)])
    nature = [row for row in table(src / "nature.csv", "latin-1")[1:] if row[2].strip().upper() == "TRUE"]
    write(out / "things" / "nature.csv", [(f"{r[0]} {r[1]}", [float(v) for v in r[4:85]]) for r in nature])
    urban = table(src / "urban.csv")
    body = [[float(v) for v in row] for row in urban[1:] if float(row[0]) < 800]
    columns = [(name, [(row[0], row[i] / 100) for row in body]) for i, name in enumerate(urban[0]) if i]
    write(out / "things" / "urban.csv", [(name, [at(p, nm) for nm in NM]) for name, p in columns])

    def black(kelvin):
        light = [nm**-5.0 / (math.exp(1.435e7 / (kelvin * nm)) - 1) for nm in NM]
        return [v / light[36] for v in light]

    lamps = [(f"bulb {k} K", black(k)) for k in (2200, 2450, 2700, 2848, 3000, 3200)]
    lamps += [(row[0], [float(v) for v in row[1:]]) for row in table(src / "cie-lamps.csv")]
    write(out / "lamps.csv", lamps)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
