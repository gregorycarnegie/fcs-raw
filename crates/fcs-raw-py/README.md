# fcs-raw for Python

Decodes, edits, reads and exports camera RAW files: the Python interface of the Rust crate
[fcs-raw](https://github.com/gregorycarnegie/fcs-raw).

```sh
pip install fcs-raw        # or: uv pip install fcs-raw
```

There are wheels for Windows, Linux (glibc 2.28 or later) and macOS, x86-64 and ARM64, for Python 3.11 and later.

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

- A recipe is a `dict`, the JSON of one as text, or `None`. The version of its settings is this
  library's if it does not say.
- Other Python threads run while a photo is decoded, rendered or exported. Ctrl+C stops that, as does
  `Cancel.set()` from another thread.
- An `Image` is read-only and holds its own samples; views of it keep it alive.
- What goes wrong is `ValueError` for a mistake of the caller's, and else a `fcs_raw.RawError`:
  `UnrecognizedError`, `UnsupportedError`, `TooLargeError`, `DamagedError`, `CancelledError`, `ChangedError`,
  or `OSError`.

MIT OR Apache-2.0.
