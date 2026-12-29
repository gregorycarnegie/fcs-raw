# Editing

How `fcs_raw::edit` works, and what was measured to choose what it does. The API is described in
the [module's documentation](../src/edit/mod.rs); colour and lens accuracy in [COLOR.md](COLOR.md).

An edit is a `DevelopParams`, saved as JSON apart from the picture. An `Editor` renders a decoded
`Raw` by it, whole, in part or small, and never changes the `Raw`.

## Coordinates

Four frames follow each other. All count from the top left, across and then down, and a pixel's
middle is half a pixel in.

| Frame | What it is | Counted in | Used by |
|---|---|---|---|
| Sensor | The active area, as stored: neither turned nor corrected | Pixels | `Raw::crop`, `grey_card`, the lens (about the middle of the default crop) |
| Upright | The default crop after lens corrections, turned by the EXIF orientation | 0 to 1 each way | Masks, spots |
| Straightened | As large as the upright frame, put in perspective and then turned about its middle | 0 to 1 each way | `FrameParams::crop` |
| Rendered | The crop, at the size asked for | Pixels | `View::region`, the result |

A mask stays on its subject whatever the crop, angle, perspective or size, as its places are the
upright frame's. `Editor::to_upright` turns a place in the rendered picture, such as a click, into
one of those. The result is always upright: the orientation is applied once, here, and what is saved
from it should say 1.

Everything between the sensor and the rendered picture is one resampling.

## Previews and regions

Of a picture much larger than what is asked for, whole blocks of the colour filter are averaged
before the demosaic, as many as leave at least the size wanted. A region is computed with the pixels
around it that its filters and warps look at, so that it is that part of the whole. The tests hold
tiles to 1 in 50,000 of white; on five photos of 40 to 102 megapixels, with every stage in use, they
were the same to the last bit, at full size and as previews.

## Memory, progress and stopping

An editor keeps the pictures between its stages up to `set_cache_limit`, 512 MiB unless told
otherwise. What does not fit is made 512 rows at a time and forgotten. Rendering 102 megapixels to
8 bits took 1.2 GB at most, of which the file, its samples and the result are 0.7 GB; as 32-bit floats
1.8 GB, of which the result is 1.05 GB.

Work is done on rayon's current pool: call from inside `ThreadPool::install` to use another. A render
may be told to stop by a flag or, for a slider, by taking an `Editor::ticket` for every change: only
the newest ticket's render is finished. A stopped render returns `Error::Cancelled`, and leaves the cache
usable. With 45, 102 and 26-megapixel photos, a change every 3 to 40 ms and exports going on beside it,
overtaken renders stopped 9 ms after the change at the median and 30 ms at most.

Where changes come faster than renders, begin with the newest change whenever a render ends, rather than
stop one for each: in the same session that showed 22 to 38 pictures a second, 34 to 49 ms after the change.
For the editor to render tiles of one picture on several threads, render one of them first, or else each
thread makes the pictures between stages for itself.

## How fast it is

Milliseconds from a changed setting to the finished 8-bit picture: median / 95th percentile of 60
changes in a row, on an AMD Ryzen 9 7950X (16 cores, 32 threads) under Windows 11, and on 4 of its
threads. The proxy is 1280 pixels long and the preview 2560.

| View | Setting | D850, 46 MP | GFX100 II, 102 MP | X-T4, 26 MP X-Trans | D850 on 4 threads |
|---|---|---|---|---|---|
| proxy 1280 | exposure | 5 / 5 | 6 / 8 | 6 / 6 | 14 / 16 |
| proxy 1280 | white balance | 4 / 6 | 6 / 8 | 6 / 6 | 14 / 15 |
| proxy 1280 | shadows and clarity | 7 / 8 | 10 / 11 | 8 / 8 | 34 / 36 |
| proxy 1280 | dehaze | 6 / 7 | 9 / 11 | 8 / 8 | 31 / 32 |
| proxy 1280 | colour mixer | 8 / 9 | 12 / 14 | 10 / 11 | 42 / 43 |
| proxy 1280 | a mask's place | 6 / 7 | 9 / 10 | 8 / 8 | 30 / 30 |
| proxy 1280 | straightening | 8 / 9 | 18 / 22 | 16 / 17 | 40 / 42 |
| proxy 1280 | noise | 12 / 14 | 21 / 24 | 21 / 22 | 44 / 46 |
| preview 2560 | exposure | 12 / 14 | 25 / 28 | 21 / 22 | 53 / 54 |
| preview 2560 | white balance | 11 / 13 | 25 / 28 | 21 / 22 | 53 / 55 |
| preview 2560 | shadows and clarity | 24 / 25 | 36 / 39 | 31 / 33 | 135 / 138 |
| preview 2560 | dehaze | 22 / 24 | 34 / 36 | 29 / 30 | 122 / 125 |
| preview 2560 | colour mixer | 29 / 30 | 43 / 46 | 41 / 45 | 168 / 171 |
| preview 2560 | a mask's place | 21 / 22 | 32 / 34 | 29 / 32 | 117 / 120 |
| preview 2560 | straightening | 30 / 33 | 65 / 70 | 100 / 104 | 157 / 160 |
| preview 2560 | noise | 45 / 48 | 71 / 75 | 277 / 296 | 215 / 224 |
| 100% 1920 x 1280 | exposure | 7 / 8 | 13 / 14 | 13 / 14 | 29 / 30 |
| 100% 1920 x 1280 | white balance | 7 / 8 | 13 / 14 | 13 / 13 | 30 / 31 |
| 100% 1920 x 1280 | shadows and clarity | 14 / 15 | 18 / 19 | 18 / 18 | 76 / 77 |
| 100% 1920 x 1280 | dehaze | 13 / 14 | 17 / 18 | 17 / 18 | 68 / 70 |
| 100% 1920 x 1280 | colour mixer | 17 / 18 | 23 / 25 | 23 / 24 | 94 / 95 |
| 100% 1920 x 1280 | a mask's place | 13 / 14 | 17 / 18 | 17 / 18 | 65 / 73 |
| 100% 1920 x 1280 | straightening | 22 / 27 | 32 / 37 | 33 / 38 | 71 / 75 |
| 100% 1920 x 1280 | noise | 29 / 34 | 40 / 47 | 41 / 45 | 68 / 71 |

From bytes in memory to the first 2560-pixel preview: D850 132 ms, GFX100 II 210 ms, X-T4 261 ms.

At 60 frames a second there are 16.7 ms to each. On 16 cores every setting of light, colour and
masks keeps to that on the proxy. Noise reduction takes 14 to 24 ms, where version 0.2 took 70 to 120:
it works on tiles that stay in the processor's own memory, and a small picture is not searched for
noise as coarse as the full size is. Straightening is slower too on cameras whose files bring a lens
profile, and so is noise reduction on 2560-pixel previews of X-Trans files, which are made of the whole
sensor. On 4 threads only exposure and white balance keep to it: an app for small machines should drag
on a smaller proxy and render the preview when the slider rests.

    cargo run --release --example latency -- <file>...

### Large photos and a small cache

Milliseconds for the first 2560-pixel preview from the file's bytes, for an edit after that (median of 40), and for the
full size in 8 bits; and the most memory of the whole process, its file and result included. On a
Ryzen 9 7950X, December 2026.

| Photo | Threads | Cache | Open | Edit | Full size | Kept | Process |
|---|---|---|---|---|---|---|---|
| GFX100 II, 103 MP | 32 | 512 MiB | 150 | 29 | 1603 | 130 MiB | 1072 MB |
| | 32 | 64 MiB | 183 | 152 | 1626 | 14 MiB | 902 MB |
| | 4 | 512 MiB | 629 | 161 | 6603 | 130 MiB | 994 MB |
| | 4 | 64 MiB | 639 | 588 | 6536 | 14 MiB | 850 MB |
| H6D-100c, 105 MP | 32 | 512 MiB | 172 | 20 | 1011 | 131 MiB | 997 MB |
| | 32 | 64 MiB | 227 | 110 | 951 | 14 MiB | 822 MB |
| | 4 | 512 MiB | 656 | 79 | 2962 | 131 MiB | 923 MB |
| | 4 | 64 MiB | 672 | 370 | 2922 | 14 MiB | 787 MB |
| IQ3 100MP, 106 MP | 32 | 512 MiB | 109 | 20 | 1036 | 132 MiB | 966 MB |
| | 32 | 64 MiB | 148 | 114 | 971 | 14 MiB | 788 MB |
| | 4 | 512 MiB | 509 | 79 | 2980 | 132 MiB | 897 MB |
| | 4 | 64 MiB | 546 | 370 | 2925 | 14 MiB | 750 MB |
| D850, 45 MP | 32 | 512 MiB | 107 | 18 | 454 | 180 MiB | 657 MB |
| | 32 | 64 MiB | 141 | 112 | 414 | 13 MiB | 461 MB |
| | 4 | 512 MiB | 312 | 69 | 1326 | 180 MiB | 608 MB |
| | 4 | 64 MiB | 330 | 280 | 1297 | 13 MiB | 419 MB |
| X-H2, 40 MP | 32 | 512 MiB | 98 | 24 | 743 | 102 MiB | 529 MB |
| | 32 | 64 MiB | 142 | 96 | 744 | 10 MiB | 428 MB |
| | 4 | 512 MiB | 389 | 142 | 2727 | 102 MiB | 462 MB |
| | 4 | 64 MiB | 395 | 329 | 2718 | 10 MiB | 360 MB |

The pictures are the same with either cache and either number of threads. A cache too small for a photo's
pictures between stages has each edit make them again, and saves 100 to 200 MB: give the editor a tenth
of a gigabyte or more for each photo it holds.

A batch is faster with a few photos at once, as making a JPEG and parts of decoding take one thread. Here
335 photos from 62 makers' folders, 20 MP at the mean, are opened, rendered at full size and made JPEGs:

| Threads | Photos at once | Photos a second | MP a second | Process |
|---|---|---|---|---|
| 32 | 1 | 2.2 | 43 | 1076 MB |
| 32 | 4 | 4.8 | 93 | 2067 MB |
| 4 | 1 | 1.0 | 20 | 944 MB |
| 4 | 2 | 1.4 | 26 | 1470 MB |
| 4 | 4 | 1.5 | 29 | 1931 MB |

The threads are rayon's; each photo at once has one of its own beside them.

### Would a GPU help?

Yes, for large previews on small processors. `fcs-raw-gpu`, a crate of its own that is
[not published yet](BINDINGS.md#graphics-card), does colour, tone, curves, local edits and display on a
card: a 2560-pixel preview takes 3 to 4 ms on a GeForce RTX 4090, where 4 threads take 52 to 262, at most one
8-bit level apart. On the graphics built into a processor it is about as fast as 32 threads.

## Masks from elsewhere

A mask that another program made, of a face, the sky or a subject, is given to the editor by name with
`Editor::set_alpha`, as an `Alpha` of any size laid over the whole upright frame. A local edit uses it
by `Kind::Alpha { name }`, together with ranges of brightness and hue if it has them. The mask itself is
not saved with the edit: `Editor::recorded` keeps its fingerprint, and a render without it, or with
another of that name, is an error.

## Spots

`DevelopParams::spots` are round places shown as another part of the picture is, for dust on the sensor and
blemishes. With `blend` the part's light and colour are fitted to a ring around the spot: per channel, the
ratio of the two is carried inwards by Poisson's integral, the smoothest change there is, so that no edge
shows. Without, it is a plain copy. Each spot is looked up on the sensor before any resizing or turning,
so previews, tiles, crops and full-size renders agree. All of them copy from the picture as it was
without spots.

On light that changes evenly, a speck that dims it by 30% is gone to within 0.006 of white. Where the part
copied has shadows or texture of its own, that shows, so choose one like the spot's surroundings.

## Scopes and proofs

`Editor::render_scopes` gives the picture of `render_rgb8` with a histogram, brightness, an RGB parade and
two masks. `display_clipped` has the pixels at the display's ends; `sensor_clipped` those whose sensor
samples were at white, which no lower exposure brings back. `Editor::render_proof` gives the picture
through an `IccTransform`, and which pixels have a colour the device cannot show; `Proof::paint` marks
them.

## Demosaics

Five photos, of a Canon EOS R5, Nikon D850, Sony A7R III, Phase One IQ3 100MP and Fujifilm GFX100 II,
were rendered at a third of their size, put under a colour filter again, and compared with what was
made of them; and grey rings that grow as fine as pixels go. *Detail* is the signal to noise ratio
of brightness (more is better) and *false colour* the colour error in thousandths of white (less is
better), which on the rings is moiré alone. The time is for 24 megapixels, rendered whole.

| Filter | Demosaic | Photos: detail | false colour | Rings: detail | false colour | 24 MP |
|---|---|---|---|---|---|---|
| Bayer | `Fast` | 43.0 dB | 11.0 | 46.6 dB | 3.3 | 295 ms |
| Bayer | `Detail` | 43.3 dB | 9.5 | 39.6 dB | 9.0 | 436 ms |
| X-Trans | `Fast` | 41.7 dB | 12.2 | 20.8 dB | 74.9 | 321 ms |
| X-Trans | `Detail` | 44.5 dB | 9.1 | 24.2 dB | 62.2 | 719 ms |
| X-Trans | `DetailThreePass` | 43.8 dB | 9.1 | 32.2 dB | 27.7 | 1241 ms |

- **Bayer.** `Detail` is LMMSE (Zhang and Wu, 2005). On photos it has slightly more detail and 15%
  less false colour than the directional `Fast`. On the grey rings it is worse at both, though both do
  well there. It takes about half as long again. `Fast` stays the default.
- **Why the rings.** Where both ways are nearly as fine as pixels, each way's estimate of green less red
  is wrong by a slow wave, which LMMSE cannot tell from colour. 28 other ways to weigh the two were tried:
  the best had 40.0 dB, and choosing the better way at each pixel, knowing the answer, 44.0. So it is not
  mended by weighing, and `Detail` is as it was. For cloth and screens take `Fast`.
- **X-Trans.** `Detail`, one pass of directions chosen by homogeneity, is 2.8 dB better on photos.
  `DetailThreePass` is a little behind it there, but has less than half its moiré: it is for cloth,
  roofs and the like.
- **RCD and AMaZE** were not written: their known implementations are under the GPL, and neither has a
  paper that says all of it, which a clean-room version would have to be written from. LMMSE has one.
- **Memory** hardly differs, as the sensor is worked on in tiles. In version 0.2, 26 megapixels of
  X-Trans rendered in 343 MB by `Fast` and 525 to 539 MB by the others, and 46 of Bayer in 541 and 584.

    cargo run --release --example demosaics -- <file>...

## Display mappings

`Display::Rendering`, the default, is the profile's own look and tone curve. The others start from the
scene's light. How far each turns the hue of eight colours (red, orange, yellow, green, cyan, blue,
magenta and skin) as they get up to 5 EV brighter, in Oklab, while they still have any colour:

| Mapping | White, over middle grey | Most turned | Skin |
|---|---|---|---|
| `Rendering` | About 2.5 EV, rolled off | 78° (red to yellow) | 4° |
| `Filmic` | 4 EV; can be set | 15° (blue) | 9° |
| `Agx` | 6.5 EV | 42° (orange to yellow) | 8° |
| `Aces` | About 6 EV | 52° (orange to yellow) | 12° |

`Agx` was compared with B. Wrensch's published fit of AgX's default look, which turns orange by 37°
and the others by up to 13° at the same light; `Aces` with S. Hill's fit of the ACES sRGB rendering, which
turns orange by 48° and blue by 36°. On five portraits, daylight, tungsten and studio, `Filmic` keeps
colours nearest to the scene's, and so shows red light on skin as red; `Agx` has the least contrast and
holds the most in lamps and bright walls; `Aces` has the most contrast and the strongest colour.
