//! What a picture made from a photo says of it: EXIF and XMP of the photo's own, without what is
//! no longer so once it has been rendered.

use super::revise::degrees;
use super::update::{IDENTIFIERS, KNOWN, redacted};
use super::xmp::{Xmp, ns};
use super::{Editorial, Field, FieldValue, Metadata, Namespace, Redact, Regions, Tag, Value};
use crate::Result;
use crate::inspect::GPS_IFD;
use crate::tiff::tags::{EXIF_IFD, ORIENTATION};
use crate::tiff::write::Directory;

/// How much of what a photo's file says its export says too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Keep {
    /// How it was taken and what people say of it. Not the maker note, whose parts are in places
    /// nothing else may move, nor what a program was to make of the raw file.
    #[default]
    All,
    /// Only who made it, whose it is and by what terms, and whether it is of a camera.
    Rights,
    /// Nothing.
    Nothing,
}

/// The fields [`Keep::Rights`] keeps.
const RIGHTS: [Field; 11] = [
    Field::Creators,
    Field::CreatorTitle,
    Field::Rights,
    Field::UsageTerms,
    Field::RightsUrl,
    Field::Credit,
    Field::SourceType,
    Field::Owners,
    Field::Licensors,
    Field::DataMining,
    Field::Constraints,
];

/// IFD0's: make, model, software and date.
const MAIN: [u16; 4] = [0x010F, 0x0110, 0x0131, 0x0132];
/// EXIF's that are still so of a rendered picture. Not where on the sensor something is, nor how
/// strong the camera's own rendering was; and nothing that gives a place in the old file.
const EXIF: [std::ops::RangeInclusive<u16>; 13] = [
    0x829A..=0x829D,
    0x8822..=0x8824,
    0x8827..=0x8827,
    0x8830..=0x8835,
    0x9003..=0x9012,
    0x9201..=0x920A,
    0x9286..=0x9286,
    0x9290..=0x9292,
    0x9400..=0x9405,
    0xA20B..=0xA20B,
    0xA215..=0xA217,
    0xA402..=0xA406,
    0xA420..=0xA435,
];
/// The longest value worth taking along: a JPEG's EXIF has 64 KiB for all.
const LONGEST: usize = 8 << 10;

const EXIF_VERSION: u16 = 0x9000;
const COLOR_SPACE: u16 = 0xA001;
const PIXEL_X: u16 = 0xA002;
const PIXEL_Y: u16 = 0xA003;

/// XMP's names for what a picture's own file says better, or that was so of the raw file only.
const STALE: [&str; 22] = [
    "Orientation",
    "ImageWidth",
    "ImageLength",
    "BitsPerSample",
    "SamplesPerPixel",
    "PhotometricInterpretation",
    "Compression",
    "PlanarConfiguration",
    "XResolution",
    "YResolution",
    "ResolutionUnit",
    "NativeDigest",
    "PixelXDimension",
    "PixelYDimension",
    "ColorSpace",
    "MakerNote",
    "ExifVersion",
    "CFAPattern",
    "SubjectArea",
    "SubjectLocation",
    "Thumbnails",
    "ICCProfile",
];

/// 72 pixels to the inch: EXIF's way to say that it is not known.
pub(crate) fn resolution(directory: &mut Directory) {
    directory.set(0x011A, Value::Rational(vec![(72, 1)]));
    directory.set(0x011B, Value::Rational(vec![(72, 1)]));
    directory.short(0x0128, &[2]);
}

fn fraction(v: f64) -> (u32, u32) {
    // Most exposure times are one over a whole number, but for their rounding.
    let over = (1.0 / v).round();
    match v < 0.3 && (1.0 / v - over).abs() < 0.005 * over {
        true => (1, over as u32),
        false => ((v * 1e4).round() as u32, 10_000),
    }
}

/// The picture that metadata is to go with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rendered<'a> {
    pub size: (usize, usize),
    /// Whether that is what its samples are of.
    pub srgb: bool,
    /// Whether it is a raw file's still, for which settings to render it by are good.
    pub raw: bool,
    /// What is where in it.
    pub regions: Option<&'a Regions>,
}

impl Metadata {
    /// The EXIF (IFD0, with its directories) and the XMP packet for a picture.
    pub(crate) fn carried(
        &self,
        keep: Keep,
        redact: Redact,
        Rendered {
            size,
            srgb,
            raw,
            regions,
        }: Rendered,
    ) -> Result<(Directory<'static>, Option<String>)> {
        let mut main = Directory::default();
        if keep == Keep::Nothing {
            return Ok((main, None));
        }
        let mut exif = Directory::default();
        let mut said = self.editorial.clone();
        let mut xmp = Xmp::default();
        if keep == Keep::Rights {
            let gone = Field::ALL.iter().copied().filter(|f| !RIGHTS.contains(f));
            gone.for_each(|f| said.remove(f));
        } else {
            xmp.properties = (self.xmp.iter().flat_map(|x| &x.properties))
                .filter(|p| {
                    // What is not known may be of parts of the old file that are not in this one.
                    let settings = [ns::CAMERA_RAW, ns::FCS_RAW].contains(&p.space.as_str());
                    let known = KNOWN.contains(&p.space.as_str()) && (raw || !settings);
                    known && !STALE.contains(&p.name.as_str())
                })
                .cloned()
                .collect();
            self.shot_tags(&mut main, &mut exif, redact);
        }
        if redact.location {
            let places = Field::ALL.iter().copied().filter(|f| f.is_place());
            places.for_each(|f| said.remove(f));
        }
        said.write_to(&mut xmp)?;
        if keep == Keep::All
            && let Some(regions) = regions
        {
            regions.write_to(&mut xmp);
        }
        redacted(&mut xmp, redact);
        if keep == Keep::All && !redact.location {
            self.place(&mut main, &said);
        }

        let mut text = |tag, field| {
            let texts = said.get(field).map(|v| v.texts().join("; "));
            if let Some(text) = texts.filter(|t| !t.is_empty()) {
                main.text(tag, &text);
            }
        };
        text(0x010E, Field::Caption);
        text(0x013B, Field::Creators);
        text(0x8298, Field::Rights);
        main.short(ORIENTATION, &[1]);
        resolution(&mut main);
        // What EXIF asks for of every file: samples in the middle of those they stand for, and
        // luma before its two colours.
        main.short(0x0213, &[1]);
        exif.set(0x9101, Value::Undefined(vec![1, 2, 3, 0]));
        exif.set(0xA000, Value::Undefined(b"0100".to_vec()));
        exif.set(EXIF_VERSION, Value::Undefined(b"0232".to_vec()));
        exif.short(COLOR_SPACE, &[if srgb { 1 } else { u16::MAX }]);
        exif.long(PIXEL_X, &[size.0])?;
        exif.long(PIXEL_Y, &[size.1])?;
        main.directory(EXIF_IFD, exif);
        let packet = (!xmp.properties.is_empty()).then(|| xmp.to_packet());
        Ok((main, packet.transpose()?))
    }

    /// How the photo was taken: from the summary, for the formats that are no TIFFs, then as the
    /// file's own tags have it.
    fn shot_tags(&self, main: &mut Directory, exif: &mut Directory, redact: Redact) {
        let shot = &self.shot;
        for (tag, text) in [
            (0x010F, &shot.make),
            (0x0110, &shot.model),
            (0x0131, &self.software),
        ] {
            if let Some(text) = text {
                main.text(tag, text);
            }
        }
        for (tag, value) in [
            (0x829A, shot.shutter),
            (0x829D, shot.aperture),
            (0x920A, self.focal_length),
        ] {
            if let Some(v) = value.filter(|v| v.is_finite() && *v > 0.0) {
                exif.set(tag, Value::Rational(vec![fraction(v)]));
            }
        }
        if let Some(iso) = shot.iso {
            exif.short(0x8827, &[iso.min(65535) as u16]);
        }
        if let Some(bias) = self.exposure_bias {
            let bias = Value::SignedRational(vec![((bias * 100.0).round() as i32, 100)]);
            exif.set(0x9204, bias);
        }
        if let Some(taken) = &shot.taken {
            exif.text(0x9003, &taken.replacen('-', ":", 2).replacen('T', " ", 1));
        }
        if let Some(lens) = &shot.lens {
            exif.text(0xA434, lens);
        }
        if !redact.identifiers {
            for (tag, text) in [(0xA431, &self.body_serial), (0xA435, &self.lens_serial)] {
                if let Some(text) = text {
                    exif.text(tag, text);
                }
            }
        }
        // The first of a number is the photo's, before any of a preview's; and EXIF's own
        // directory comes before copies elsewhere.
        let own = |t: &&Tag| t.directory.ends_with("/Exif");
        let others = self.tags.iter().rev().filter(|t| !own(t));
        for tag in others.chain(self.tags.iter().rev().filter(own)) {
            let Ok(id) = u16::try_from(tag.id) else {
                continue;
            };
            let own = tag.namespace == Namespace::Tiff && (1..=LONGEST).contains(&tag.value.len());
            let secret = redact.identifiers && IDENTIFIERS.contains(&id);
            if !own || secret {
                continue;
            }
            // A blank says less than the summary, which may have found it elsewhere.
            // UTF-16 is in the old file's byte order, which this one need not have.
            let blank = match &tag.value {
                Value::Ascii(text) => super::words(text).is_none(),
                Value::Undefined(bytes) => bytes.starts_with(b"UNICODE\0"),
                _ => false,
            };
            if MAIN.contains(&id) && !blank {
                main.set(id, tag.value.clone());
            } else if EXIF.iter().any(|r| r.contains(&id)) && !blank {
                exif.set(id, tag.value.clone());
            }
        }
        // Two bytes end at 65,535, which stands for more; this tag has room for it.
        if let Some(iso) = shot.iso.filter(|iso| *iso > 65535) {
            exif.short(0x8827, &[u16::MAX]);
            exif.short(0x8830, &[2]);
            exif.set(0x8832, Value::Long(vec![iso]));
        }
    }

    /// Where it was taken: as the file's tags have it, or where people have said since.
    fn place(&self, main: &mut Directory, said: &Editorial) {
        let mut gps = Directory::default();
        let file = self.gps.as_ref();
        let measured = file.and_then(|g| Some((g.latitude?, g.longitude?)));
        let stated = self.tags.iter().any(|t| t.namespace == Namespace::Gps);
        match said.get(Field::Position) {
            Some(&FieldValue::Point(north, east))
                if !stated
                    || measured
                        .is_none_or(|(n, e)| (n - north).abs().max((e - east).abs()) > 1e-5) =>
            {
                gps.text(1, if north < 0.0 { "S" } else { "N" });
                gps.set(2, degrees(north));
                gps.text(3, if east < 0.0 { "W" } else { "E" });
                gps.set(4, degrees(east));
            }
            _ => {
                for tag in self.tags.iter().rev() {
                    let own = tag.namespace == Namespace::Gps && tag.value.len() <= LONGEST;
                    if own && (1..=0x1F).contains(&tag.id) {
                        gps.set(tag.id as u16, tag.value.clone());
                    }
                }
            }
        }
        // Cameras without a receiver write the version alone.
        if gps.0.keys().any(|&id| id != 0) {
            gps.set(0, Value::Byte(vec![2, 3, 0, 0]));
            main.directory(GPS_IFD, gps);
        }
    }
}

#[cfg(test)]
#[cfg(feature = "metadata")]
mod tests;
