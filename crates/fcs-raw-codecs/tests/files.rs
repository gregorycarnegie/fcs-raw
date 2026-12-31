//! Every kind of file, read back by decoders other than those that wrote it.

#[path = "../../photo.rs"]
#[allow(dead_code)]
mod photo;

use fcs_raw::export::{Chroma, Codec, Export, Picture};
use fcs_raw::metadata::{Keep, Redact};
use fcs_raw::{ColorSpace, Rgb8, Rgb16, RgbF32};
use fcs_raw_codecs::{Lossy, encode};
use jxl_oxide::{JxlImage, color::ColourEncoding};
use re_rav1d::dav1d::{Decoder, PixelLayout, PlanarImageComponent as Plane, Settings};
use std::ops::Range;

const W: usize = 131;
const H: usize = 97;

/// Colours that change smoothly, in linear light.
fn light(space: ColorSpace) -> RgbF32 {
    let pixels = (0..W * H).flat_map(|i| {
        let (x, y) = ((i % W) as f32 / W as f32, (i / W) as f32 / H as f32);
        [0.05 + 0.8 * x, 0.1 + 0.6 * y, 0.6 - 0.4 * x * y]
    });
    RgbF32 {
        width: W,
        height: H,
        pixels: pixels.collect(),
        space,
    }
}

fn eight(space: ColorSpace) -> Rgb8 {
    light(space).to_rgb8()
}

fn sixteen(space: ColorSpace) -> Rgb16 {
    light(space).to_rgb16()
}

fn plain() -> Export<'static> {
    Export::new(Codec::Png)
}

/// The boxes from `at` on: name, and where what is in them is.
fn boxes(file: &[u8], at: Range<usize>) -> Vec<([u8; 4], Range<usize>)> {
    let mut found = Vec::new();
    let mut from = at.start;
    while from < at.end {
        let size = u32::from_be_bytes(file[from..from + 4].try_into().unwrap()) as usize;
        let name = file[from + 4..from + 8].try_into().unwrap();
        assert!(size >= 8 && from + size <= at.end, "{name:?}");
        found.push((name, from + 8..from + size));
        from += size;
    }
    assert_eq!(from, at.end);
    found
}

/// An AVIF: its items by their type, and its properties.
struct Avif {
    items: Vec<([u8; 4], Vec<u8>)>,
    properties: Vec<([u8; 4], Vec<u8>)>,
}

impl Avif {
    fn read(file: &[u8]) -> Self {
        let whole = boxes(file, 0..file.len());
        let names: Vec<_> = whole.iter().map(|(n, _)| n).collect();
        assert_eq!(names, [b"ftyp", b"meta", b"mdat"]);
        let meta = whole[1].1.clone();
        let meta = boxes(file, meta.start + 4..meta.end);
        let of = |boxes: &[([u8; 4], Range<usize>)], name: &[u8; 4]| {
            let found = boxes.iter().find(|(n, _)| n == name);
            found.map(|(_, at)| at.clone()).unwrap()
        };
        let named = of(&meta, b"iinf");
        let named = boxes(file, named.start + 6..named.end);
        let places = &file[of(&meta, b"iloc")][8..];
        let items = named.iter().zip(places.chunks(14)).map(|((_, at), place)| {
            let kind = file[at.start + 8..at.start + 12].try_into().unwrap();
            assert_eq!(file[at.start + 4..at.start + 6], place[..2]);
            let number =
                |at: usize| u32::from_be_bytes(place[at..at + 4].try_into().unwrap()) as usize;
            (kind, file[number(6)..][..number(10)].to_vec())
        });
        let held = of(&meta, b"iprp");
        let held = of(&boxes(file, held), b"ipco");
        let properties = boxes(file, held).into_iter();
        Self {
            items: items.collect(),
            properties: properties.map(|(n, at)| (n, file[at].to_vec())).collect(),
        }
    }

    fn item(&self, name: &[u8; 4]) -> Option<&[u8]> {
        let found = self.items.iter().find(|(n, _)| n == name);
        found.map(|(_, data)| &data[..])
    }

    fn colours(&self) -> Vec<&[u8]> {
        let colours = self.properties.iter().filter(|(n, _)| n == b"colr");
        colours.map(|(_, data)| &data[..]).collect()
    }

    /// Red, green and blue, 0 to 1, by dav1d.
    fn pixels(&self) -> Vec<f32> {
        let mut settings = Settings::new();
        settings.set_n_threads(1);
        settings.set_max_frame_delay(1);
        let mut decoder = Decoder::with_settings(&settings).unwrap();
        let stream = self.item(b"av01").unwrap().to_vec();
        decoder.send_data(stream, None, None, None).unwrap();
        let picture = decoder.get_picture().unwrap();
        assert_eq!((picture.width(), picture.height()), (W as u32, H as u32));
        let most = ((1u32 << picture.bit_depth()) - 1) as f32;
        let sample = |plane: Plane, x: usize, y: usize| {
            let at = y * picture.stride(plane) as usize + 2 * x;
            let data = picture.plane(plane);
            f32::from(u16::from_le_bytes([data[at], data[at + 1]])) / most
        };
        let (across, down) = match picture.pixel_layout() {
            PixelLayout::I444 => (1, 1),
            PixelLayout::I422 => (2, 1),
            _ => (2, 2),
        };
        // The matrix is in what the colours are named by.
        let (red, blue) = match self.colours()[0][9] {
            9 => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        let middle = ((most + 1.0) / 2.0) / most;
        let pixels = (0..W * H).flat_map(|i| {
            let (x, y) = (i % W, i / W);
            let light = sample(Plane::Y, x, y);
            let [b, r] = [Plane::U, Plane::V].map(|p| sample(p, x / across, y / down) - middle);
            let (r, b) = (
                light + r * 2.0 * (1.0 - red),
                light + b * 2.0 * (1.0 - blue),
            );
            [r, (light - red * r - blue * b) / (1.0 - red - blue), b]
        });
        pixels.collect()
    }
}

/// The largest difference.
fn apart(a: impl IntoIterator<Item = f32>, b: impl IntoIterator<Item = f32>) -> f32 {
    a.into_iter()
        .zip(b)
        .fold(0.0, |most, (a, b)| most.max((a - b).abs()))
}

fn of_8(all: &[u8]) -> impl Iterator<Item = f32> {
    all.iter().map(|&v| f32::from(v) / 255.0)
}

fn of_16(all: &[u16]) -> impl Iterator<Item = f32> {
    all.iter().map(|&v| f32::from(v) / 65535.0)
}

#[test]
fn an_avif_has_the_colours_it_was_given() {
    use ColorSpace::*;
    let spaces = [
        (Srgb, [1, 13, 6]),
        (DisplayP3, [12, 13, 6]),
        (Rec2100Pq, [9, 16, 9]),
        (Rec2100Hlg, [9, 18, 9]),
        (AdobeRgb, [2, 2, 6]),
    ];
    for (space, [primaries, curve, matrix]) in spaces {
        let image = sixteen(space);
        for bits in [10, 12] {
            let lossy = Lossy::Avif {
                quality: 97,
                bits,
                speed: 9,
            };
            let file = encode(&plain(), &Picture::rgb16(&image, space), lossy).unwrap();
            let avif = Avif::read(&file);
            let most = apart(avif.pixels(), of_16(&image.pixels));
            assert!(most < 0.02, "{space:?} {bits}: {most}");
            let colours = avif.colours();
            let named = [0, primaries, 0, curve, 0, matrix, 0x80];
            assert_eq!(colours[0], [&b"nclx"[..], &named].concat());
            let icc = fcs_raw::IccProfile::of(space);
            assert_eq!(colours[1], [b"prof", icc.bytes()].concat());
            let light = avif.properties.iter().any(|(n, _)| n == b"clli");
            assert_eq!(light, space == Rec2100Pq);
        }
    }
}

#[test]
fn an_avif_keeps_colour_as_finely_as_told() {
    let image = eight(ColorSpace::Srgb);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    for chroma in [Chroma::Full, Chroma::HalfWidth, Chroma::Half] {
        let file = encode(&plain().chroma(chroma), &picture, Lossy::avif(95)).unwrap();
        let avif = Avif::read(&file);
        // Profile, and what is halved.
        let shape = &avif.properties[0].1;
        let expected = match chroma {
            Chroma::Full => (1, 0),
            Chroma::HalfWidth => (2, 0b10),
            _ => (0, 0b11),
        };
        assert_eq!((shape[1] >> 5, shape[2] >> 2 & 3), expected);
        let most = apart(avif.pixels(), of_8(&image.pixels));
        assert!(most < 0.03, "{chroma:?}: {most}");
    }
}

#[test]
fn a_jpeg_xl_has_the_colours_it_was_given() {
    use ColorSpace::*;
    for space in [Srgb, DisplayP3, LinearRec2020, Rec2100Pq, Rec2100Hlg] {
        // Colours of sRGB alone: jxl-oxide leaves out others as it makes those the file names.
        let image = light(Srgb).into_space(space).to_rgb16();
        let lossy = Lossy::JpegXl { quality: 97 };
        let file = encode(&plain(), &Picture::rgb16(&image, space), lossy).unwrap();
        let read = JxlImage::builder().read(&file[..]).unwrap();
        let named = match &read.image_header().metadata.colour_encoding {
            ColourEncoding::Enum(named) => format!("{:?} {:?}", named.primaries, named.tf),
            other => panic!("{other:?}"),
        };
        let expected = match space {
            Srgb => "Srgb Srgb",
            DisplayP3 => "P3 Srgb",
            LinearRec2020 => "Bt2100 Linear",
            Rec2100Pq => "Bt2100 Pq",
            _ => "Bt2100 Hlg",
        };
        assert_eq!(named, expected);
        let read = read.render_frame(0).unwrap().image_all_channels();
        let most = apart(read.buf().iter().copied(), of_16(&image.pixels));
        assert!(most < 0.03, "{space:?}: {most}");
    }
    // An editor goes on from it, in all of its colours.
    for space in [Srgb, DisplayP3, LinearRec2020] {
        let image = sixteen(space);
        let lossy = Lossy::JpegXl { quality: 97 };
        let file = encode(&plain(), &Picture::rgb16(&image, space), lossy).unwrap();
        let raw = fcs_raw::decode(&file).unwrap();
        let read = RgbF32 {
            width: W,
            height: H,
            pixels: raw.floats.unwrap().iter().map(|v| v / 65535.0).collect(),
            space: LinearSrgb,
        };
        let read = read.into_space(space).to_rgb16();
        let most = apart(of_16(&read.pixels), of_16(&image.pixels));
        assert!(most < 0.03, "{space:?}: {most}");
    }
}

#[test]
fn a_webp_comes_back_as_it_was() {
    let image = eight(ColorSpace::Srgb);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let read = |quality| {
        let file = encode(&plain(), &picture, Lossy::WebP { quality }).unwrap();
        let size = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        assert_eq!(size + 8, file.len());
        let raw = fcs_raw_codecs::decode_webp(&file, 1 << 20).unwrap();
        raw.develop().unwrap()
    };
    assert_eq!(read(None).pixels, image.pixels);
    let most = apart(of_8(&read(Some(95)).pixels), of_8(&image.pixels));
    assert!(most < 0.06, "{most}");

    // In another space's colours, and turned as its EXIF says.
    let image = eight(ColorSpace::DisplayP3);
    let picture = Picture::rgb8(&image, ColorSpace::DisplayP3);
    let file = encode(&plain(), &picture, Lossy::WebP { quality: None }).unwrap();
    let raw = fcs_raw_codecs::decode_webp(&file, 1 << 20).unwrap();
    let floats = raw.floats.as_ref().unwrap();
    let expected = light(ColorSpace::DisplayP3).into_space(ColorSpace::LinearSrgb);
    let most = apart(floats.iter().map(|v| v / 65535.0), expected.pixels);
    assert!(most < 0.01, "{most}");
    assert!(fcs_raw_codecs::decode_webp(&file, W * H - 1).is_err());
    assert!(fcs_raw_codecs::decode_webp(&file[..200], 1 << 20).is_err());
}

fn has(file: &[u8], text: &str) -> bool {
    file.windows(text.len()).any(|w| w == text.as_bytes())
}

#[test]
fn metadata_goes_along_as_far_as_told() {
    let text = |tag: u16, text: &str| (tag, 2, text.len() + 1, format!("{text}\0").into_bytes());
    // An artist, and a camera's serial number.
    let bytes = photo::dng_with(vec![text(315, "Ada Example"), text(0xC62F, "SN-7788")]);
    let about = fcs_raw::metadata::read(&bytes).unwrap();
    let image = eight(ColorSpace::Srgb);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let kinds = [
        Lossy::avif(70),
        Lossy::JpegXl { quality: 70 },
        Lossy::WebP { quality: Some(70) },
    ];
    for lossy in kinds {
        let with = |export: Export| encode(&export, &picture, lossy).unwrap();
        let all = with(plain().metadata(&about));
        assert!(
            has(&all, "Ada Example") && has(&all, "SN-7788"),
            "{lossy:?}"
        );
        assert!(has(&all, "x:xmpmeta") || has(&all, "rdf:RDF"), "{lossy:?}");
        let mut redact = Redact::default();
        redact.identifiers = true;
        let less = with(plain().metadata(&about).redact(redact));
        assert!(has(&less, "Ada Example") && !has(&less, "SN-7788"));
        let none = with(plain().metadata(&about).keep(Keep::Nothing));
        assert!(!has(&none, "Ada Example") && !has(&none, "rdf:RDF"));
    }
    let file = encode(&plain().metadata(&about), &picture, Lossy::avif(70)).unwrap();
    let avif = Avif::read(&file);
    let exif = avif.item(b"Exif").unwrap();
    assert_eq!(exif[..4], [0; 4]);
    let read = fcs_raw::metadata::read(&exif[4..]).unwrap();
    assert_eq!(read.artist.as_deref(), Some("Ada Example"));
    assert!(has(avif.item(b"mime").unwrap(), "Ada Example"));
}

#[test]
fn what_a_file_cannot_hold_is_refused() {
    let (image, deep) = (eight(ColorSpace::Srgb), sixteen(ColorSpace::AdobeRgb));
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let refused = |picture: &Picture, lossy| encode(&plain(), picture, lossy).is_err();
    assert!(refused(&picture, Lossy::avif(0)));
    assert!(refused(&picture, Lossy::JpegXl { quality: 101 }));
    let odd = |bits, speed| Lossy::Avif {
        quality: 80,
        bits,
        speed,
    };
    assert!(refused(&picture, odd(8, 6)));
    assert!(refused(&picture, odd(10, 11)));
    let adobe = Picture::rgb16(&deep, ColorSpace::AdobeRgb);
    assert!(refused(&adobe, Lossy::JpegXl { quality: 80 }));
    assert!(refused(&adobe, Lossy::WebP { quality: None }));
    // Without its profile nothing says what its colours are.
    assert!(encode(&plain().profile(false), &adobe, Lossy::avif(80)).is_err());
    let light = light(ColorSpace::LinearSrgb);
    assert!(refused(&Picture::linear(&light), Lossy::avif(80)));
}
