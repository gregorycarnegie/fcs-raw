# fcs-raw-codecs

Saves the pictures of [fcs-raw](https://github.com/gregorycarnegie/fcs-raw) as AVIF, lossy JPEG XL and WebP. Its
own exporters do not write these, as their encoders have `unsafe` code or C, which fcs-raw is kept free of.

```rust
let export = Export::new(Codec::Png).metadata(&about); // the codec here is passed over
let avif = fcs_raw_codecs::encode(&export, &Picture::rgb16(&image, view.space), Lossy::avif(80))?;
```

| | AVIF | JPEG XL | WebP |
|---|---|---|---|
| Encoder | `rav1e` | `jixel` | libwebp, through `webp` |
| Bits | 10, 12 | As given: 8 or 16 | 8 |
| Colours | Grey, RGB, any space or profile | Grey, RGB in sRGB, Display P3 or BT.2020 | RGB, any profile |
| HDR | PQ, HLG | PQ, HLG | No |
| Named by | CICP and ICC | JPEG XL's own names | ICC |
| EXIF and XMP | Yes, by `Export::keep` and `redact` | Yes, the same | Yes, the same |
| Feature | `avif` | `jxl` | `webp` |

- `decode_webp` opens a WebP for an editor. fcs-raw reads JPEG XL itself, but not for HDR displays, and an AVIF
  is not read.
- AVIF is several times as fast with the feature `asm`, for which x86 needs NASM to build.
- WebP needs a C compiler. The other two are Rust.

[Sizes, times and what read the files back](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/EXPORT.md#lossy-jpeg-xl-avif-and-webp).
To try your own: `cargo run --release --example save -- PHOTO 80 photo.avif photo.jxl photo.webp`

MIT OR Apache-2.0.
