"""Run by `python -m unittest` where the module is installed, with the photo that
`cargo run -p fcs-raw-capi --example photo -- <file>` writes in FCS_RAW_PHOTO, and in FCS_RAW_PARITY what
`--example parity` prints of it."""

import _thread
import array
import datetime
import gc
import itertools
import json
import os
import pathlib
import shutil
import tempfile
import threading
import time
import unittest
from random import Random

import fcs_raw

PHOTO = pathlib.Path(os.environ["FCS_RAW_PHOTO"])
DATA = PHOTO.read_bytes()
PARITY = os.environ["FCS_RAW_PARITY"].split()
DCP, LENS, CUBE, ICC = (pathlib.Path(f"{PHOTO}{e}").read_bytes() for e in (".dcp", ".xml", ".cube", ".icc"))
RECIPE = {"exposure": 0.5}
# Of what a photo has to be given.
ALL = {
    **RECIPE,
    "profile": "House",
    "color": {"lut": {"name": "look", "amount": 0.5}},
    "local": [{"mask": {"shapes": [{"kind": {"alpha": {"name": "sky"}}}]}, "exposure": 1}],
}
ZOOM = {"lens": "Zoom", "focal_length": 35, "aperture": 4, "distance": 10, "crop_factor": 1}
MASK = memoryview(array.array("f", [0, 0.5, 1, 1, 0.25, 0])).cast("B").cast("f", (2, 3))


def hashed(data):
    h = 0xCBF29CE484222325
    for b in bytes(data):
        h = (h ^ b) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return f"{h:016x}"


class Reading(unittest.TestCase):
    def test_what_a_file_holds(self):
        found = fcs_raw.inspect(DATA)
        self.assertEqual((found["width"], found["height"]), (301, 200))
        self.assertEqual(found["shot"]["model"], "One")
        self.assertEqual(fcs_raw.metadata(DATA)["shot"]["make"], "Acme")
        can = fcs_raw.capabilities(DATA)
        self.assertEqual((can["opens"], can["sensor"], can["dng"], can["metadata"]), (True, True, True, "copy"))

    def test_a_copy_has_other_metadata(self):
        when = datetime.datetime.fromisoformat("2026-12-31T23:59:59+01:00")
        copy = fcs_raw.updated(DATA, fields={"rating": 4}, taken=when)
        self.assertEqual(hashed(copy), PARITY[13])
        self.assertEqual(fcs_raw.metadata(copy)["taken"], when.isoformat())
        self.assertIsNone(fcs_raw.metadata(fcs_raw.updated(copy, taken=None))["taken"])
        moved = fcs_raw.updated(copy, shift=1, gps={"latitude": 10.5, "longitude": -20.25})
        found = fcs_raw.metadata(moved)
        self.assertEqual(found["taken"], "2027-01-01T00:00:00+01:00")
        self.assertAlmostEqual(found["gps"]["longitude"], -20.25, 5)
        self.assertIsNone(fcs_raw.metadata(fcs_raw.updated(moved, redact=["location"]))["gps"])
        for wrong in ({"taken": "noon"}, {"shift": 1, "taken": None}, {"redact": ["all"]}, {"nonsense": 1}):
            with self.assertRaises((ValueError, fcs_raw.RawError)):
                fcs_raw.updated(DATA, **wrong)

    def test_errors_are_of_their_kind(self):
        with self.assertRaises(fcs_raw.UnrecognizedError):
            fcs_raw.inspect(b"no photo at all")
        with self.assertRaises(fcs_raw.RawError):
            fcs_raw.Photo(DATA[:900])
        with self.assertRaises(TypeError):
            fcs_raw.Photo("a path")


class Rendering(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.photo = fcs_raw.Photo(DATA)

    def test_the_samples_are_rusts(self):
        view = {"region": (10, 20, 101, 77), "space": "display_p3"}
        found = [self.photo.render(RECIPE, depth=d, **view) for d in (8, 16, "f32")]
        found.append(self.photo.samples())
        self.assertEqual([f.shape for f in found], [(77, 101, 3)] * 3 + [(200, 301, 3)])
        options = {"keep": "rights", "redact": ["location"]}
        found.append(self.photo.export("png", RECIPE, **view, **options))
        self.assertEqual([hashed(f) for f in found], PARITY[:5])

    def test_a_view_is_of_the_samples_themselves_and_keeps_them(self):
        image = self.photo.render(depth=16, longest=60)
        one, two = memoryview(image), memoryview(image)
        self.assertEqual((one.format, one.shape, one.readonly), ("H", image.shape, True))
        self.assertEqual(one.strides, (image.width * 6, 6, 2))
        self.assertTrue(one.contiguous)
        before = one.tobytes()
        del image, two
        gc.collect()
        again = [self.photo.render(depth=16, longest=60) for _ in range(20)]
        self.assertEqual(one.tobytes(), before)
        self.assertEqual(memoryview(again[-1])[0, 0, 0], one[0, 0, 0])
        with self.assertRaises(TypeError):
            one[0, 0, 0] = 1

    def test_numpy_copies_nothing(self):
        try:
            import numpy
        except ImportError:
            self.skipTest("no numpy")
        image = self.photo.render(depth="f32")
        one, two = numpy.asarray(image), numpy.asarray(image)
        self.assertEqual((one.shape, one.dtype), (image.shape, numpy.float32))
        self.assertTrue(numpy.shares_memory(one, two))
        self.assertFalse(one.flags.writeable)

    def test_recipes_are_dictionaries_or_text(self):
        text = json.dumps({"version": 2, **RECIPE})
        one, two = self.photo.render(RECIPE), self.photo.render(text)
        self.assertEqual(bytes(one), bytes(two))
        self.assertNotEqual(bytes(one), bytes(self.photo.render()))
        self.assertEqual(self.photo.size(longest=100), (100, 66))
        for wrong in ({"nonsense": 1}, {"version": 999}):
            with self.assertRaises((ValueError, fcs_raw.RawError)):
                self.photo.render(wrong)
        with self.assertRaises(ValueError):
            self.photo.render(space="nowhere")
        with self.assertRaises(ValueError):
            self.photo.render(depth=9)
        with self.assertRaises(ValueError):
            self.photo.export("gif")

    def test_a_file_is_of_the_kind_asked_for(self):
        kinds = {"jpeg": b"\xff\xd8", "png": b"\x89PNG", "tiff": b"II*\0", "jxl": b"\0\0\0\x0cJXL ", "exr": b"v/1\x01"}
        for name, start in kinds.items():
            self.assertTrue(self.photo.export(name, longest=60).startswith(start), name)
        half, full = (self.photo.export("jpeg", chroma=c, progressive=True) for c in ("half", "full"))
        self.assertLess(len(half), len(full))
        self.assertGreater(len(self.photo.export("tiff", bits=32, compress=False)), 301 * 200 * 12)
        for wrong in ({"chroma": "none"}, {"bits": 12}, {"icc": ICC, "gain_map": 1000}, {"icc": b"no"}):
            with self.assertRaises((ValueError, fcs_raw.RawError)):
                self.photo.export("jpeg", **wrong)

    def test_a_render_is_stopped(self):
        cancel = fcs_raw.Cancel()
        cancel.set()
        with self.assertRaises(fcs_raw.CancelledError):
            self.photo.render(cancel=cancel)
        cancel.clear()
        self.photo.render(cancel=cancel)
        old, new = self.photo.ticket(), self.photo.ticket()
        with self.assertRaises(fcs_raw.CancelledError):
            self.photo.render(ticket=old)
        self.photo.render(ticket=new)

    def test_threads_share_a_photo(self):
        want, wrong = bytes(self.photo.render(RECIPE)), []

        def work():
            for _ in range(5):
                if bytes(self.photo.render(RECIPE)) != want:
                    wrong.append(1)

        threads = [threading.Thread(target=work) for _ in range(6)]
        [t.start() for t in threads]
        [t.join() for t in threads]
        self.assertEqual(wrong, [])


class Given(unittest.TestCase):
    """A photo with a camera's profile, a lens's, a lookup table and a mask."""

    def setUp(self):
        self.photo = fcs_raw.Photo(DATA)
        self.photo.set_profile(DCP)
        self.photo.set_lens(LENS, **ZOOM)
        self.photo.set_lut(CUBE, "look")
        self.photo.set_alpha("sky", MASK)

    def test_the_pictures_and_files_are_rusts(self):
        found = [self.photo.render(ALL, longest=150)]
        scopes = self.photo.scopes(ALL, longest=150)
        found += [scopes["display_clipped"], scopes["sensor_clipped"]]
        found += self.photo.proof(ICC, ALL, longest=150)
        found.append(self.photo.export("png", ALL, longest=150, icc=ICC))
        found.append(self.photo.export("jpeg", ALL, longest=150, gain_map=1000))
        found.append(self.photo.dng(compress=True))
        self.assertEqual([hashed(f) for f in found], PARITY[5:13])
        h, w, _ = found[0].shape
        self.assertEqual([f.shape for f in found[1:5]], [(h, w, 1)] * 2 + [(h, w, 3), (h, w, 1)])
        self.assertEqual([sum(c) for c in scopes["histogram"]], [w * h] * 3)
        self.assertEqual((sum(scopes["luminance"]), scopes["columns"]), (w * h, w))
        self.assertEqual(fcs_raw.inspect(found[7])["format"], "Dng")

    def test_what_is_missing_is_said(self):
        plain = fcs_raw.Photo(DATA)
        with self.assertRaises(ValueError):
            plain.render(ALL)
        problems = plain.check(ALL)["problems"]
        self.assertEqual({p["kind"] for p in problems}, {"profile", "lut", "alpha"})
        self.assertEqual({p["problem"] for p in problems}, {"missing"})
        said = self.photo.check(ALL)
        self.assertEqual((said["problems"], said["colors"]["name"]), ([], "House"))
        self.photo.set_profile(None)
        self.photo.set_lens(None)
        self.photo.set_lut(None)
        self.photo.set_alpha("sky", None)
        self.assertEqual(self.photo.check(ALL)["problems"], problems)

    def test_a_record_finds_what_it_was_made_with(self):
        record = self.photo.recorded(ALL)
        other = CUBE.replace(b"1 1 1", b"1 1 0.5")
        self.assertEqual(self.photo.find(record, "lut", [other, CUBE]), {"index": 1})
        self.assertEqual(self.photo.find(record, "lut", [other]), {"problem": "changed"})
        self.assertEqual(self.photo.find(record, "lens", [LENS], **ZOOM), {"index": 0})
        self.assertEqual(self.photo.find(record, "profile", [DCP]), {"index": 0})
        self.assertEqual(self.photo.find(record, "profile", []), {"problem": "missing"})
        with self.assertRaises(ValueError):
            self.photo.find(RECIPE, "lens", [])

    def test_places_and_light(self):
        half = {"frame": {"crop": (0.5, 0, 0.5, 1)}}
        self.assertEqual(self.photo.to_upright((0.25, 0.5)), (0.25, 0.5))
        x, y = self.photo.to_upright((0.25, 0.5), half)
        self.assertAlmostEqual(x, 0.625, 2)
        self.assertEqual(y, 0.5)
        light = self.photo.as_shot()
        self.assertTrue(1000 < light["temperature"] < 40000)
        balance = self.photo.grey_card((0.5, 0.01, 0.01, 0.08))
        self.assertNotEqual(bytes(self.photo.render({"white_balance": balance})), bytes(self.photo.render()))
        with self.assertRaises(ValueError):
            self.photo.grey_card((0.5, 0.5, 0.6, 0.1))

    def test_a_mask_is_rows_of_floats(self):
        for wrong in (b"abc", array.array("f", [0, 1]), array.array("f", [2]), [[0.0]]):
            with self.assertRaises((ValueError, TypeError)):
                self.photo.set_alpha("sky", wrong)
        with self.assertRaises(ValueError):
            self.photo.set_alpha("sky", memoryview(array.array("f", [0, 2])).cast("B").cast("f", (1, 2)))
        try:
            import numpy
        except ImportError:
            return
        want = bytes(self.photo.render(ALL))
        # Not next to each other in memory.
        self.photo.set_alpha("sky", numpy.asarray(MASK).T.copy(order="C").T)
        self.assertEqual(bytes(self.photo.render(ALL)), want)

    def test_any_value_is_taken_or_refused(self):
        random = Random(7)
        names = ["exposure", "version", "local", "kind", "lens", "keep", "bits", "format", "gps", "taken", "far"]

        def value(depth=0):
            kinds = [None, True, -1, 2**70, 0.5, float("nan"), "", "\0\ud800", "house", b"\xff", MASK, object(), 1j]
            if depth < 3 and random.random() < 0.4:
                some = [value(depth + 1) for _ in range(random.randrange(4))]
                return random.choice([some, tuple(some), {random.choice(names): v for v in some}, {3: some}])
            return random.choice(kinds)

        p = self.photo
        calls = [
            p.size, p.check, p.recorded, p.set_profile, p.set_lens, p.set_lut, p.to_upright, p.grey_card, p.dng, p.proof,
            p.ticket, fcs_raw.updated, fcs_raw.inspect, fcs_raw.capabilities,
            lambda *a, **o: p.set_alpha("sky", *a, **o), lambda *a, **o: p.find(ALL, *a, **o),
            lambda *a, **o: p.render(*a, longest=20, **o), lambda *a, **o: p.export("png", *a, longest=20, **o),
        ]
        taken = 0
        for _ in range(3000):
            given = [value() for _ in range(random.randrange(3))]
            options = {random.choice(names): value() for _ in range(random.randrange(2))}
            try:
                random.choice(calls)(*given, **options)
                taken += 1
            except (TypeError, ValueError, OverflowError, fcs_raw.RawError):
                pass
            except NotImplementedError:
                pass  # Python's own, of what a memoryview of rows is asked for.
        self.assertGreater(taken, 100)

    def test_it_is_given_things_while_it_renders(self):
        want, wrong = bytes(self.photo.render(ALL)), []

        def work():
            for _ in range(10):
                if bytes(self.photo.render(ALL)) != want:
                    wrong.append(1)

        threads = [threading.Thread(target=work) for _ in range(4)]
        [t.start() for t in threads]
        for _ in range(20):
            self.photo.set_alpha("sky", MASK)
        [t.join() for t in threads]
        self.assertEqual(wrong, [])


@unittest.skipUnless("FCS_RAW_LARGE" in os.environ, "FCS_RAW_LARGE names no large photo")
class Waiting(unittest.TestCase):
    """What only shows when a render takes a while."""

    def setUp(self):
        self.photo = fcs_raw.Photo(pathlib.Path(os.environ["FCS_RAW_LARGE"]).read_bytes())
        # Full size and slow.
        self.recipe = {"detail": {"luminance_noise": 0.8}, "sensor": {"demosaic": "detail"}}

    def test_other_threads_run_meanwhile(self):
        ticks, done = [], threading.Event()

        def tick():
            while not done.is_set():
                ticks.append(time.perf_counter())
                time.sleep(0.001)

        thread = threading.Thread(target=tick)
        thread.start()
        start = time.perf_counter()
        self.photo.render(self.recipe)
        took = time.perf_counter() - start
        done.set()
        thread.join()
        longest = max(b - a for a, b in itertools.pairwise(ticks))
        print(f"\nrendered in {took:.2f} s, another thread waited {longest * 1000:.0f} ms at most")
        self.assertGreater(took, 0.2)
        self.assertLess(longest, took / 2)

    def test_an_interrupt_stops_it(self):
        start = time.perf_counter()
        self.photo.render(self.recipe)
        whole = time.perf_counter() - start
        photo = fcs_raw.Photo(pathlib.Path(os.environ["FCS_RAW_LARGE"]).read_bytes())
        threading.Timer(0.1, _thread.interrupt_main).start()
        start = time.perf_counter()
        with self.assertRaises(KeyboardInterrupt):
            photo.render(self.recipe)
        took = time.perf_counter() - start
        print(f"\ninterrupted after 0.1 s, it ended at {took:.2f} s, not {whole:.2f} s")
        self.assertLess(took, whole)


class Sidecars(unittest.TestCase):
    def test_two_programs_change_one(self):
        with tempfile.TemporaryDirectory() as folder:
            photo = pathlib.Path(folder, "photo.dng")
            shutil.copy(PHOTO, photo)
            mine, theirs = fcs_raw.Sidecar(photo), fcs_raw.Sidecar(str(photo))
            self.assertEqual(mine.read(), {"recipe": None, "fields": {}})
            theirs.change(fields={"rating": 2, "keywords": ["sea"], "label": "Red"})
            theirs.save()
            mine.change(recipe=RECIPE, fields={"rating": 5})
            with self.assertRaises(fcs_raw.ChangedError):
                mine.save()
            mine = fcs_raw.Sidecar(photo)
            with self.assertRaises(ValueError):
                mine.change(fields={"nonsense": 1})
            mine.change(recipe=RECIPE, fields={"rating": 5, "label": None})
            mine.save()
            said = fcs_raw.Sidecar(photo).read()
            self.assertEqual(said["recipe"]["exposure"], 0.5)
            self.assertEqual(said["fields"], {"rating": 5, "keywords": ["sea"]})
            self.assertEqual(photo.read_bytes(), DATA)


if __name__ == "__main__":
    unittest.main()
