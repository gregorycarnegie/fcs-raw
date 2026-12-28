# C and Python bindings: an evaluation

**Recommendation.** Make both, as two crates of their own, when there is a program to use them:
`fcs-raw-capi` and `fcs-raw-py`. Neither belongs in this crate, which forbids unsafe code. Small
prototypes of both, built in December 2026, worked, and are where the figures below come from. They are
not published.

## Why separate crates

A C interface has to take pointers, which is unsafe code. In a crate of its own that code is about a
hundred lines at the border, and this crate keeps `#![forbid(unsafe_code)]`. The Python crate needs
none: PyO3 0.29 has it, and the prototype compiles with `#![forbid(unsafe_code)]` too.

Each has its own version, and says which `fcs-raw` it is built on.

## The C interface

```c
typedef struct { uint8_t *data; size_t len; } fcs_buffer;
uint32_t fcs_abi(void);
int  fcs_open(uint32_t abi, const uint8_t *bytes, size_t len, fcs_editor **out, fcs_buffer *message);
int  fcs_render_rgb8(const fcs_editor *, const uint8_t *recipe, size_t recipe_len, size_t longest,
                     const fcs_cancel *, size_t *width, size_t *height, fcs_buffer *out, fcs_buffer *message);
void fcs_close(fcs_editor *);
void fcs_free(fcs_buffer);
fcs_cancel *fcs_cancel_new(void);
void fcs_cancel(const fcs_cancel *);
void fcs_cancel_free(fcs_cancel *);
```

### Who owns what

- **Bytes given** are borrowed for the call only, and never written to. The caller may free them when it
  returns.
- **Bytes returned**, pictures and messages alike, belong to the library. The caller gives each back once
  to `fcs_free`, never to its own `free`.
- **Handles** are opaque, and each has its own function to free it. `NULL` may be freed. A handle must not
  be freed while another thread is in a call with it.
- An editor may be used from several threads at once, as `Editor` is `Sync`.

### Errors

Every call that can fail returns a number and, if `message` is not `NULL`, sets it to UTF-8 text for
people. On an error nothing else is set.

| Number | Meaning |
|---|---|
| 0 | Done |
| 1 to 8 | `Unrecognized`, `Unsupported`, `TooLarge`, `Damaged`, `Inconsistent`, `Cancelled`, `Io`, `Changed` |
| 99 | A kind of `Error` added since |
| 100 | A bug: a panic was caught at the border |

A panic must not cross into C, so each function catches it. Hence the crate must be built with
`panic = "unwind"`.

### Versions

`abi` is `major << 16 | minor` of the header the caller was compiled with. `fcs_open` refuses another
major, and a minor later than its own. Within a major, functions are only added. No struct but
`fcs_buffer` crosses the border: settings go as the JSON of a recipe, which has its own version and
[its own rules](GUIDE.md#recipes-over-time), so a new setting changes no function.

## The Python interface

- `Photo(bytes)` borrows the `bytes` object while it decodes. `render` returns width, height and a new
  `bytes`, which Python owns. A `memoryview` or `numpy.frombuffer` over it copies nothing.
- `Inconsistent` becomes `ValueError`; the others `RawError` and classes derived from it.
- The interpreter's lock is let go while decoding and rendering, so other threads run.
- Built for the stable ABI (`abi3`), one wheel serves Python 3.11 and later.
- `Control::cancel` should be tied to `KeyboardInterrupt`; the prototype does not do that.

## What the prototypes showed

A 1280-pixel render of one photo, called from Python, on a Ryzen 9 7950X:

| | C, by `ctypes` | Python, by PyO3 |
|---|---|---|
| Open | 19 ms | 17 ms |
| First render | 36 ms | 36 ms |
| Next renders | 8 ms | 8 to 9 ms |

Those are the times of the Rust calls themselves, so neither border costs anything that counts. Tried
through C as well: another major refused, a later minor refused, a file that is no photo (1), a recipe of
a later version (2), a recipe that is not UTF-8 (5), and a render stopped from another thread, which
returned after 74 ms (6).

## Still to do before publishing either

- A header made by `cbindgen`, compared in CI with the one checked in.
- Tests of the border under AddressSanitizer: every buffer freed once, and calls from several threads.
- Wheels and libraries for Windows, Linux and macOS, x86-64 and ARM.
- The rest of the interface: inspection, metadata, sidecars, 16-bit renders and export.
