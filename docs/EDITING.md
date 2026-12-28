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
| Upright | The default crop after lens corrections, turned by the EXIF orientation | 0 to 1 each way | Masks |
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
the newest ticket's render is finished. On the large photos a render that was overtaken stopped within
22 to 53 ms. A stopped render returns `Error::Cancelled`, and leaves the cache usable.

## How fast it is

Milliseconds from a changed setting to the finished 8-bit picture: median / 95th percentile of 60
changes in a row, on an AMD Ryzen 9 7950X (16 cores, 32 threads) under Windows 11, and on 4 of its
threads. The proxy is 1280 pixels long and the preview 2560.

| View | Setting | D850, 46 MP | GFX100 II, 102 MP | X-T4, 26 MP X-Trans | D850 on 4 threads |
|---|---|---|---|---|---|
| proxy 1280 | exposure | 4 / 4 | 8 / 10 | 6 / 6 | 14 / 14 |
| proxy 1280 | white balance | 4 / 4 | 7 / 10 | 6 / 6 | 14 / 14 |
| proxy 1280 | shadows and clarity | 7 / 8 | 9 / 12 | 8 / 8 | 35 / 36 |
| proxy 1280 | dehaze | 7 / 7 | 8 / 11 | 8 / 8 | 32 / 33 |
| proxy 1280 | colour mixer | 8 / 8 | 10 / 12 | 10 / 10 | 43 / 44 |
| proxy 1280 | a mask's place | 6 / 7 | 8 / 8 | 7 / 8 | 30 / 31 |
| proxy 1280 | straightening | 9 / 10 | 20 / 28 | 19 / 19 | 42 / 44 |
| proxy 1280 | noise | 66 / 70 | 113 / 120 | 68 / 72 | 159 / 173 |
| preview 2560 | exposure | 10 / 12 | 24 / 27 | 22 / 22 | 53 / 54 |
| preview 2560 | white balance | 11 / 12 | 23 / 28 | 22 / 23 | 53 / 54 |
| preview 2560 | shadows and clarity | 24 / 25 | 32 / 36 | 32 / 35 | 138 / 141 |
| preview 2560 | dehaze | 22 / 23 | 31 / 33 | 30 / 31 | 125 / 129 |
| preview 2560 | colour mixer | 29 / 32 | 41 / 44 | 40 / 43 | 166 / 171 |
| preview 2560 | a mask's place | 21 / 22 | 30 / 32 | 29 / 30 | 114 / 120 |
| preview 2560 | straightening | 33 / 34 | 75 / 79 | 128 / 133 | 166 / 172 |
| preview 2560 | noise | 237 / 249 | 200 / 210 | 525 / 556 | 443 / 462 |
| 100% 1920 x 1280 | exposure | 7 / 8 | 16 / 16 | 15 / 16 | 29 / 29 |
| 100% 1920 x 1280 | white balance | 7 / 8 | 15 / 16 | 15 / 16 | 29 / 30 |
| 100% 1920 x 1280 | shadows and clarity | 17 / 17 | 23 / 23 | 22 / 22 | 78 / 80 |
| 100% 1920 x 1280 | dehaze | 15 / 16 | 22 / 22 | 21 / 22 | 70 / 72 |
| 100% 1920 x 1280 | colour mixer | 20 / 21 | 30 / 30 | 28 / 29 | 93 / 94 |
| 100% 1920 x 1280 | a mask's place | 15 / 16 | 21 / 23 | 21 / 22 | 65 / 73 |
| 100% 1920 x 1280 | straightening | 26 / 29 | 46 / 49 | 47 / 52 | 76 / 80 |
| 100% 1920 x 1280 | noise | 50 / 52 | 72 / 76 | 73 / 76 | 89 / 93 |

From bytes in memory to the first 2560-pixel preview: D850 103 ms, GFX100 II 154 ms, X-T4 263 ms.

At 60 frames a second there are 16.7 ms to each. On 16 cores every setting of light, colour and
masks keeps to that on the proxy. Noise reduction does not, and straightening does not on
cameras whose files bring a lens profile. On 4 threads only exposure and white balance do: an app for
small machines should drag on a smaller proxy and render the preview when the slider rests.

    cargo run --release --example latency -- <file>...

### Would a GPU help?

A prototype of the colour stage in `wgpu` 31 (matrix, tone, Oklab saturation, sRGB) on a GeForce RTX
4090 made a 2560 x 1707 picture in 6 ms, reading it back included, against 16 ms for the same
arithmetic on 32 threads and 114 ms on 4. One 8-bit sample in 25,000 was a level off. Starting the
device took 0.5 to 1.8 s, and 137 crates came with it, with much `unsafe` code.

So it is worth having for large previews on small processors, and not in this crate: a GPU backend
belongs in a crate of its own, taking what the *Place* stage makes and held to this one's result.

## Demosaics

Five photos, of a Canon EOS R5, Nikon D850, Sony A7R III, Phase One IQ3 100MP and Fujifilm GFX100 II,
were rendered at a third of their size, put under a colour filter again, and compared with what was
made of them; and grey rings that grow as fine as pixels go. *Detail* is the signal to noise ratio
of brightness (more is better) and *false colour* the colour error in thousandths of white (less is
better), which on the rings is moiré alone. The time is for 24 megapixels, rendered whole.

| Filter | Demosaic | Photos: detail | false colour | Rings: detail | false colour | 24 MP |
|---|---|---|---|---|---|---|
| Bayer | `Fast` | 43.1 dB | 11.0 | 46.6 dB | 3.3 | 378 ms |
| Bayer | `Detail` | 43.4 dB | 9.4 | 39.6 dB | 9.0 | 586 ms |
| X-Trans | `Fast` | 41.8 dB | 12.1 | 20.8 dB | 74.9 | 332 ms |
| X-Trans | `Detail` | 44.6 dB | 9.0 | 24.2 dB | 62.2 | 862 ms |
| X-Trans | `DetailThreePass` | 43.8 dB | 9.1 | 32.2 dB | 27.7 | 1407 ms |

- **Bayer.** `Detail` is LMMSE (Zhang and Wu, 2005). On photos it has slightly more detail and 15%
  less false colour than the directional `Fast`. On the grey rings it is worse at both, though both do
  well there. It takes about half as long again. `Fast` stays the default.
- **X-Trans.** `Detail`, one pass of directions chosen by homogeneity, is 2.8 dB better on photos.
  `DetailThreePass` is a little behind it there, but has less than half its moiré: it is for cloth,
  roofs and the like.
- **RCD and AMaZE** were not written: their known implementations are under the GPL, and neither has a
  paper that says all of it, which a clean-room version would have to be written from. LMMSE has one.
- **Memory** hardly differs, as the sensor is worked on in tiles of 384 pixels: 26 megapixels of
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
