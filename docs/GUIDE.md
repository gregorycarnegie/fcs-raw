# Building an application on fcs-raw

What a photo program needs, in the order it needs it, and what the crate promises. Every example
named here is a program in [`examples/`](../examples), and all are run by
[`tests/end_to_end.rs`](../tests/end_to_end.rs), which CI runs on Windows, Linux and macOS.

| To | Call | Example |
|---|---|---|
| List a folder without decoding it | `inspect_from`, `Preview::picture_from` | [`folder.rs`](../examples/folder.rs) |
| Choose the picture to show first | `Inspection::previews`, largest first | [`folder.rs`](../examples/folder.rs) |
| Edit a photo | `decode`, `edit::Editor`, `edit::DevelopParams` | [`edit.rs`](../examples/edit.rs) |
| Keep settings, rating and keywords beside the photo | `metadata::Sidecar` | [`edit.rs`](../examples/edit.rs) |
| Export a folder, and stop half-way | `export::Export`, `edit::Control::cancel` | [`batch.rs`](../examples/batch.rs) |
| Save a DNG | `export::Dng` | [`edit.rs`](../examples/edit.rs) |

```text
cargo run --release --example folder -- <folder> [<folder for the pictures>]
cargo run --release --example edit   -- <photo> <out: .jpg .png .tif .jxl .dng> [<stops>]
cargo run --release --example batch  -- <folder> <out folder> [<longest side>]
```

A program that needs only some of this can leave the rest out: see the README's
[features](../README.md#features).

More on [editing](EDITING.md), [metadata](METADATA.md), [export](EXPORT.md) and
[colour](COLOR.md).

## Limits

A file is untrusted. What it claims is held to these, and beyond them it is refused or, where that is
harmless, the rest is not read.

| What | At most | Over it |
|---|---|---|
| Pixels of an image | `MAX_PIXELS`, 600 million; `decode_within` takes your own | `TooLarge` |
| A file read by `inspect_from` or `metadata::read_from` | `MAX_FILE`, 4 GiB | `TooLarge` |
| A sidecar, or XMP in a file | 64 MiB, nested 64 deep, 1,048,576 elements and attributes | `TooLarge` |
| XML with a document type, so with entities of its own | None is read | `Unsupported` |
| Directories of a TIFF; entries of one | 256; 1024 | Further directories, or that one, are not read |
| Metadata tags; their values together | 65,536; 64 MiB | The rest is not read |
| Shapes of a mask; points of its strokes | 256; 65,536 | `Inconsistent` |
| A JPEG's side | 65,535 pixels | `Unsupported` |
| A TIFF or DNG written | 4 GiB | `TooLarge` |

A directory that leads back to itself is read once. Memory: decoding needs about the file and twice
its pixels in bytes, and an `Editor` what [EDITING.md](EDITING.md#memory-progress-and-stopping) says.

## Errors

Every fallible call returns `fcs_raw::Error`. Its message is for people; match on its kind.

| Kind | What happened | What a program can do |
|---|---|---|
| `Unrecognized` | Not a photo | Skip the file |
| `Unsupported` | Known, but not read, or not possible to write | Say so; `inspect` may still find a preview |
| `TooLarge` | Over a limit | Ask, then `decode_within` more |
| `Damaged` | Cut short or corrupt | Show a preview, if `inspect` finds one |
| `Inconsistent` | Settings, or a changed `Raw`, that make no sense | Fix the caller |
| `Cancelled` | It was asked to stop | Nothing |
| `Io` | The system refused to read or write | Tell the user |
| `Changed` | Another program saved the sidecar since it was opened | Open it again, make the change again |

A damaged file of which part can be read is not an error: `Raw::partial` is set, and the missing part
is black. Show that before saving anything made from it; a DNG of one is refused.

The enum may gain kinds, so a `match` on it needs a `_` arm. No input should make the crate panic; one
that does is a bug to report.

## Stopping and progress

Rendering takes a `Control`. `cancel` is a flag any thread can set. `ticket` is for a slider: take
`Editor::ticket` for each change, and only the newest one's render is finished, the others return
`Cancelled`. `progress` is called from the working threads, so it must be quick and `Sync`.

Decoding, inspecting and encoding do not stop half-way. The longest decode of a file the tests have
is a fraction of a second; check your flag between files, as `batch.rs` does.

## Threads

Everything parallel runs on rayon's current pool: the global one, or that of the `ThreadPool::install`
it is called in. The crate starts no threads of its own, so a program that decodes many files on a pool
does not end up with more threads than the pool has.

- Every call blocks until it is done. Call from a worker, not from the thread that draws.
- One photo already uses all threads. Work on files one after the other, unless they are many and
  small.
- `Editor`, `Raw`, `Metadata` and the others are `Send` and `Sync`. An `Editor` renders for several
  threads at once and shares its cache between them.

## What stays the same

The crate follows [Semantic Versioning](https://semver.org). Before 1.0, a release that breaks the API
raises the second number. Types that are likely to grow are `#[non_exhaustive]`: build them from their
`Default` and set fields, and give a `match` a `_` arm. Those without it are complete as they are, such as `Rgb8`,
`Mix` and `Join`. `cargo semver-checks` compares each release with the last.

| What | Promise |
|---|---|
| Samples of a `Raw` | Exact: they change only to fix a wrong decode, which the changelog says |
| A saved recipe | Opens in every later release, and keeps its look, within 2 of 65535: [those of 0.2.0, 0.3.0 and 0.4.0](../tests/recipes) are rendered in each test run on Windows, Linux and macOS |
| A render, whole or in parts, by any cache size | The same, within 1/50,000 of white. A `Control` changes nothing but when it ends |
| A render on a [graphics card](BINDINGS.md#graphics-card) | Within one 8-bit level, or 1/10,000 of white |
| JPEG, PNG, TIFF, JPEG XL and OpenEXR files | The picture and its metadata. Not the bytes: an encoder may improve |
| `Raw::develop`'s picture | May improve between releases; the changelog says when it does |
| Sidecars and changed copies | What this crate does not know in them is kept |
| Oldest Rust | In `Cargo.toml`; raising it raises the second number |
| The [C interface](BINDINGS.md#c) | Has a version of its own, `FCS_ABI`: within a major, functions are only added |
| The [Python module](BINDINGS.md#python) | Its package's version, by the same rules as this crate's. Python 3.11 and later by one stable ABI |
| Recipes, in C and Python too | `PARAMS_VERSION`, whichever release wrote them. It is of the settings, not of any of the interfaces |

Every combination of the features `edit`, `export`, `icc`, `jxl` and `metadata` builds, and none changes what
another part does: without `jxl`, a DNG compressed that way is `Unsupported`.

## Recipes over time

`DevelopParams::to_json` writes the version of its settings, `PARAMS_VERSION`. `from_json`:

- brings settings of an earlier version up to date, one version at a time;
- refuses those of a later version (`Unsupported`) and names it does not know (`Damaged`), rather than
  show a picture without them. Leave such a recipe as it is: do not write over it;
- reads settings that name no version as the current one's, for presets written by hand.

`with_preset` puts part of a recipe over another.

### Recipes on another computer

A recipe names what it needs besides the photo, but does not hold it. Before saving, pass the settings
through `Editor::recorded`, which adds `made_with`:

| Recorded | What it is |
|---|---|
| `profile`, `lens` | Name and fingerprint of the camera and lens profile the editor was given |
| `file_lens` | The same of the lens data in the photo's own file, when no profile was given |
| `colors` | The matrix the crate looked up, when there was no camera profile. It is used again as it is, whatever a later release would look up |

No path is recorded. Your program keeps the profiles where it likes, and asks which of those it has is
the one: `Resource::find_profile` and `Resource::find_lens`. A lens profile must first be read for the
photo's focal length, aperture and size, as its fingerprint is of the numbers for those. `version` is
yours to fill in, such as the release of a lens database; neither kind of file says.

`Editor::problems` lists what is in the way, and a render with any of it is `Inconsistent`:

| Problem | What happened |
|---|---|
| `Missing` | No such profile was given |
| `Changed` | One of that name is another, or one was given and the edit was made without |
| `Ambiguous` | Several have the name, and none the fingerprint |
| `Incompatible` | It is for another camera |

To render with what there is instead, set `made_with` of a copy to `None`. The recipe itself stays as it
was until you save it.

**Recipes of version 0.2** have no `made_with`, and render as they did: any camera profile of the name
they say will do, and nothing is said of a lens. For those `find_named` looks among your profiles, and
says `Ambiguous` where the name is not enough. Nothing can tell afterwards which lens profile such an
edit was made with: when one opens, let the user confirm the picture, then save it with
`Editor::recorded`. Version 0.2 itself refuses recipes that have `made_with` (`Damaged`), rather than show
them without.
 
The lens data of Olympus, Panasonic and Nikon Z cameras was not read by version 0.2. Its recipes are
opened with `optics.lens_data` at 1, which leaves that data out, and so keep their look; set it to 2
to have it. New recipes have 2. In the same way `measured_colors` is 0 in them, and 1 in new ones: the
calibrated and neutral renderings then use this crate's own profile of the camera, for the models it has.
Set it to 2 for the same with [skin put right in warm light](COLOR.md#skin-in-warm-light). That is not yet
what new recipes have, as it has not been judged on portraits. Version 0.3.0 refuses recipes with 2.

Likewise, those that take noise out are opened with `detail.coarse_previews`, and look in small
pictures as they did. New recipes go without: their small pictures are nearer to the full size, and
come sooner.

For contributors: a new setting whose default changes
nothing needs no new version. Renaming one, or changing what a value looks like, raises
`PARAMS_VERSION` and adds a step to `MIGRATIONS` in [`params.rs`](../src/edit/params.rs).
