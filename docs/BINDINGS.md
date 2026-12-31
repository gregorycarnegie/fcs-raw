# From C, Python and on a graphics card

Four crates in [`crates/`](https://github.com/gregorycarnegie/fcs-raw/tree/main/crates) stand on this
one. They are a workspace of their own, so what they depend on is not in this crate's builds or lock file.

The Python wheels are [on PyPI](https://pypi.org/project/fcs-raw/), and the C libraries in the
[releases](https://github.com/gregorycarnegie/fcs-raw/releases) called `companions-v…`. A tag of that name puts
them there, by
[`publish-companions.yml`](https://github.com/gregorycarnegie/fcs-raw/blob/main/.github/workflows/publish-companions.yml).
[`fcs-raw-gpu`](https://crates.io/crates/fcs-raw-gpu) and
[`fcs-raw-codecs`](https://crates.io/crates/fcs-raw-codecs) are on crates.io.

| Crate | What | Unsafe code |
|---|---|---|
| `fcs-raw-capi` | A C interface: a shared and a static library, and a header | At the border: pointers |
| `fcs-raw-py` | A Python module, `fcs_raw` | None of its own: PyO3 has it |
| `fcs-raw-gpu` | Renders on a graphics card, by `wgpu` | None of its own |
| `fcs-raw-codecs` | AVIF, lossy JPEG XL and WebP: [Export](EXPORT.md#lossy-jpeg-xl-avif-and-webp) | None of its own: its encoders have it |

This crate keeps `#![forbid(unsafe_code)]`. Each companion has its own version and says which `fcs-raw`
it is built on.

## What each can do

| | Rust | C | Python |
|---|---|---|---|
| Version | `fcs-raw` 0.4 | Interface 1.1 | 0.2 |
| What a file holds and says, and what can be done with it | `inspect`, `metadata::read`, `metadata::capabilities` | `fcs_inspect`, `fcs_metadata`, `fcs_capabilities` | `inspect`, `metadata`, `capabilities` |
| Decoded samples | `decode` | `fcs_open`, `fcs_samples` | `Photo`, `samples` |
| Renders of 8 and 16 bits and floats, whole or in part | `render_rgb8`, `render_rgb16`, `render` | `fcs_render`, `fcs_size` | `render`, `size` |
| Stopping them | `Control`, `ticket` | `fcs_cancel_set`, `fcs_ticket` | `Cancel`, `ticket`, Ctrl+C |
| Camera profiles (DCP) | `set_profile` | `fcs_set_profile` | `set_profile` |
| Lens profiles (LCP, Lensfun) | `set_lens` | `fcs_set_lens` | `set_lens` |
| Lookup tables (`.cube`) | `set_lut` | `fcs_set_lut` | `set_lut` |
| Masks from elsewhere | `set_alpha` | `fcs_set_alpha` | `set_alpha` |
| Recording what an edit was made with, checking and finding it | `recorded`, `problems`, `profile_used`, `Resource::find_*`, `find_named` | `fcs_recorded`, `fcs_check`, `fcs_find` | `recorded`, `check`, `find` |
| Places, light and a grey card | `to_upright`, `as_shot`, `grey_card` | `fcs_to_upright`, `fcs_as_shot`, `fcs_grey_card` | `to_upright`, `as_shot`, `grey_card` |
| Histograms, parade and what clipped | `render_scopes` | `fcs_scopes` | `scopes` |
| A device's proof, and what is out of its gamut | `render_proof`, `IccTransform::proof` | `fcs_proof` | `proof` |
| JPEG, PNG, TIFF, JPEG XL, OpenEXR; a gain map | `Export`, `Picture::hdr` | `fcs_export` | `export` |
| The same in a device's colours, by an ICC profile | `Picture::device` | `fcs_export_device` | `export(icc=...)` |
| DNG | `Dng` | `fcs_dng` | `dng` |
| Copies with other metadata, or redacted | `metadata::Update` | `fcs_updated` | `updated` |
| Sidecars | `Sidecar` | `fcs_sidecar_*` | `Sidecar` |
| Regions, history, own noise reduction, finding lines, fringes and what to copy, masks as pictures | Yes | No | No |

A recipe has every setting in all three. To give an editor something waits for the renders under way, so stop
those that are out of date first.

## C

[`fcs_raw.h`](https://github.com/gregorycarnegie/fcs-raw/blob/main/crates/fcs-raw-capi/include/fcs_raw.h)
is the reference.
[`client.c`](https://github.com/gregorycarnegie/fcs-raw/blob/main/crates/fcs-raw-capi/tests/client.c)
uses all of it.

```c
fcs_editor *photo;
fcs_buffer message = {0}, pixels = {0};
size_t width, height;
const char *recipe = "{\"exposure\": 0.5}", *view = "{\"longest\": 1280}";

if (fcs_open(FCS_ABI, bytes, len, &photo, &message) == FCS_OK) {
    if (fcs_render(photo, (const uint8_t *)recipe, strlen(recipe), (const uint8_t *)view, strlen(view),
                   8, NULL, 0, &width, &height, &pixels, &message) == FCS_OK) {
        /* width * height * 3 bytes at pixels.data */
        fcs_free(pixels);
    }
    fcs_close(photo);
}
fcs_free(message);
```

**Who owns what.**

- Bytes given are borrowed for the call only, and never written to.
- Bytes returned, messages too, belong to the library. Give each back once to `fcs_free`, never to `free`.
- Handles are opaque and have each a function to free them, which takes `NULL`. Do not free one that another
  thread is in a call with.
- Several threads may use one editor at once, to give it a profile or a mask too. A sidecar is for one thread at a time.

**Errors.** Every call that can fail returns a number and sets `message`, if it is not `NULL`, to text for
people. On an error nothing else is set. 1 to 8 are the kinds of `Error`, 99 a kind added since, 100 a
panic that was caught at the border. So the crate must be built with `panic = "unwind"`.

**Versions.** `fcs_open` is given the header's `FCS_ABI`, and refuses another major or a later minor than
its own. Within a major, functions are only added. Settings go as the JSON of a recipe, which has
[rules of its own](GUIDE.md#recipes-over-time), so a new setting changes no function.

## Python

[Its README](https://github.com/gregorycarnegie/fcs-raw/blob/main/crates/fcs-raw-py/README.md) shows its
use. One wheel for the stable ABI serves Python 3.11 and later.

- An `Image` lends its samples by the buffer protocol: `memoryview` and `numpy.asarray` copy nothing.
- Other Python threads run while it decodes, renders or exports. Ctrl+C stops that within about 50 ms.
- Mistakes of the caller's are `ValueError`; the rest `RawError` and classes derived from it, or `OSError`.

- A mask for `set_alpha` is rows of 32-bit floats by the same protocol, such as a numpy array.

To build it: `maturin build --release` in `crates/fcs-raw-py`. From version 0.2 there is a source distribution on
PyPI too, for systems without a wheel, such as Alpine Linux: `pip` builds that with Rust 1.100 or later.

## Graphics card

`fcs_raw_gpu::Gpu::render_rgb8` gives what `Editor::render_rgb8` does, at most one 8-bit level apart. The
editor still decodes and does detail, lens and frame; colour, tone, curves, local edits and display go to
the card. [`Editor::stage`](https://docs.rs/fcs-raw/latest/fcs_raw/edit/struct.Editor.html) is what it is
made with, for programs that have a device of their own: buffers, numbers and the shader's text, in WGSL.

`Gpu::render_rgb16` and `Gpu::render` give 16 bits and linear floats, within a ten-thousandth of white. For
those, output sharpening and the HDR colour spaces the card gives light and the editor's own code finishes it.

What a card cannot do, the editor does, and `Rendered::fallback` says why: there is none, it has too little
memory or stopped working, or the edit has something the shader does not: a DNG's gain tables and late
corrections, calibration, a lookup table, black and white, a vignette or grain, and a local edit's curve, hue or
detail. `Gpu::name` is the card's name and what it is run by, and `Gpu::named` opens one by a part of that. Cards are opened one
at a time, as some Vulkan loaders crash otherwise. They can still if your program opens one by itself meanwhile.

A card rounds more than a processor does. Where settings make thousands of times of a dark pixel, or take most
of its light as haze, that can be seen: up to 7 levels in tests. The editor's own picture moves there too when a
setting does by a hundred-thousandth, which is what the test below compares it with.

2560-pixel previews, exposure, tone, colour and masks changed in turn, read back into memory, on a Ryzen 9
7950X. Milliseconds, the medians of the settings, then the range of their 95th percentiles:

| | 32 threads | 4 threads |
|---|---|---|
| Processor alone | 11–42 | 52–262 |
| GeForce RTX 4090, Vulkan | about 4; 5–6 | 3; 4–17 |
| The processor's own Radeon graphics | 13–27; 14–30 | |
| Windows' software renderer | 80–102 | |

- **A fast card keeps to 60 frames a second (16.7 ms) even with 4 threads**, but for single frames of up to
  23 ms. The small one inside the processor does not, and is no faster than 32 threads.
- Starting takes 0.25 to 0.5 s with Vulkan and 1.8 s with DirectX 12, so do it early on another thread. The
  first render takes 41 to 170 ms, as about 50 MB go to the card: 5 to 17 ms of that. Reading 17 MB back
  takes 7 ms.
- One 45-megapixel photo took 645 MB of memory at most, and 424 MB on the card.

## How they are tested

| Test | Result, December 2026 |
|---|---|
| C client: every function, on Linux x86-64: 14 renders, files and maps, and mistakes, sidecar conflict, cancelling, threads | As Rust's, to the sample and the byte |
| The same under AddressSanitizer and ThreadSanitizer, on Linux x86-64 | Nothing found. A use after free and a race put in on purpose were found |
| Header compared with the source | Same |
| Fuzzing the C interface, under AddressSanitizer: `fuzz/fuzz_targets/capi.rs` | 99,815 inputs in 2 minutes, nothing found |
| Python: 20 tests, on Windows x86-64, the same 14 among them, and 3,000 calls with values of any kind | Pass, as Rust's to the byte |
| The whole C client on macOS and Linux, x86-64 and ARM64, and the 20 Python tests on those and on Windows, x86-64 and ARM64, by [`companions.yml`](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52969823032) | Pass, as Rust's, none skipped |
| The C library as packed for each of the six systems: `render.c` built with the shared and the static one | Same picture |
| Card compared with the editor: 30 settings, 4 views each, on Vulkan and DirectX 12, an NVIDIA and an AMD card and two software renderers | At most 1 level apart; light within 7 millionths of white |
| The same with 200 settings drawn at random, as far as they go, and sizes from 1 pixel | As near, but for 20 to 33 of the 200, up to 7 levels: the editor's own picture moves with them too when they change by a hundred-thousandth |
| 600 starts with several cards opened at once, on Linux: Vulkan loader 1.4.341, Mesa 26.0.3 | None crashed; 5 of 100 did before cards were opened one at a time |
| The source distribution built by `pip` on Alpine Linux x86-64, and Python's tests there | Pass |
| No card, or a render stopped | The editor's picture, or its error |

**Not tried yet:** the whole C client on Windows, whose own C has no POSIX threads; and, as far as is known, a card
through Metal: the card's tests pass on macOS, but would without a card too.

Before publishing: release the `fcs-raw` they need, 0.4.0, which `crates/Cargo.toml` names.
