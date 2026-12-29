"""Run by `python -m unittest` where the module is installed, with the photo that
`cargo run -p fcs-raw-capi --example photo -- <file>` writes in FCS_RAW_PHOTO, and in FCS_RAW_PARITY what
`--example parity` prints of it."""

import _thread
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

import fcs_raw

PHOTO = pathlib.Path(os.environ["FCS_RAW_PHOTO"])
DATA = PHOTO.read_bytes()
RECIPE = {"exposure": 0.5}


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
        self.assertEqual(" ".join(map(hashed, found)), os.environ["FCS_RAW_PARITY"])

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
