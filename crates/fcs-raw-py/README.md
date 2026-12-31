# fcs-raw for Python

Decodes, edits, reads and exports camera RAW files: the Python interface of the Rust crate
[fcs-raw](https://github.com/gregorycarnegie/fcs-raw).

```sh
pip install fcs-raw        # or: uv pip install fcs-raw
```

There are wheels for Windows, Linux (glibc 2.28 or later) and macOS, x86-64 and ARM64, for Python 3.11 and later. Elsewhere,
as on Alpine Linux, `pip` builds it from source, for which it needs Rust 1.100 or later.

```python
import fcs_raw
import numpy               # if you like: the library does without

photo = fcs_raw.Photo(open("photo.nef", "rb").read())
image = photo.render({"exposure": 0.5}, longest=2048)       # 8-bit sRGB
rows, columns, colours = image.shape
view = memoryview(image)                                     # copies nothing
array = numpy.asarray(image)                                 # nor does this

wide = photo.render(depth=16, space="display_p3", region=(100, 100, 640, 480))
light = photo.render(depth="f32", space="linear_rec2020")

open("photo.jpg", "wb").write(photo.export("jpeg", {"exposure": 0.5}, quality=92, redact=["location"]))

sidecar = fcs_raw.Sidecar("photo.nef")                       # photo.xmp, or photo.nef.xmp
sidecar.change(recipe={"exposure": 0.5}, fields={"rating": 5, "label": None})
sidecar.save()                                               # ChangedError if another program did
```

What an edit needs besides the photo is given to it, and it can say what it was made with:

```python
photo.set_profile(open("Camera Standard.dcp", "rb").read())
photo.set_lens(open("lens.lcp", "rb").read())                # or a file of Lensfun's, with lens="its name"
photo.set_alpha("sky", mask)                                 # rows of 32-bit floats, 0 to 1
edit = photo.recorded({"exposure": 0.5})                     # with fingerprints of them, for another computer
photo.check(edit)["problems"]                                # [] there too, or what is missing

scopes = photo.scopes(edit, longest=1024)                    # histogram, luminance, parade, what clipped
proof, out_of_gamut = photo.proof(open("printer.icc", "rb").read(), edit, longest=1024, paper=True)

photo.export("jpeg", edit, gain_map=1000)                    # Ultra HDR, for a display of 1000 cd/m²
photo.export("tiff", edit, icc=open("printer.icc", "rb").read(), intent="perceptual")
photo.dng(compress=True)

copy = fcs_raw.updated(data, taken="2026-12-31T23:59:59+01:00", fields={"rating": 5}, redact=["location"])
```

`fcs_raw.pyi` has the types of them all.

- A recipe is a `dict`, the JSON of one as text, or `None`. The version of its settings is this
  library's if it does not say.
- Other Python threads run while a photo is decoded, rendered or exported. Ctrl+C stops that, as does
  `Cancel.set()` from another thread.
- An `Image` is read-only and holds its own samples; views of it keep it alive.
- What goes wrong is `ValueError` for a mistake of the caller's, and else a `fcs_raw.RawError`:
  `UnrecognizedError`, `UnsupportedError`, `TooLargeError`, `DamagedError`, `CancelledError`, `ChangedError`,
  or `OSError`.

MIT OR Apache-2.0.
