//! What a file says of its photo, beyond [`Shot`]: typed fields, the maker note's,
//! and every tag as it is stored.
//!
//! ```no_run
//! let bytes = std::fs::read("photo.nef")?;
//! let metadata = fcs_raw::metadata::read(&bytes)?;
//! println!("{:?} mm, {:?} frames", metadata.focal_length, metadata.camera.shutter_count);
//! for tag in &metadata.tags {
//!     println!("{} {:#06x} {:?}", tag.directory, tag.id, tag.value);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A field is `None` where the file does not say, or says it in a way this crate does not read:
//! never a zero in place of that. The tags are always there to look at.

mod carry;
mod editorial;
mod iptc;
mod maker;
mod sidecar;
mod tags;
#[cfg(test)]
pub(crate) mod tests;
mod update;
pub mod xmp;

pub use carry::Keep;
pub(crate) use carry::{Rendered, resolution};
pub use editorial::{Conflict, Editorial, Field, FieldValue, Origin, Place};
pub use iptc::IptcRecord;
pub use maker::{
    CameraNotes, Correction, Focus, FocusArea, FocusMode, LensId, LensSystem, Level, Style,
    ToneSetting,
};
pub use sidecar::Sidecar;
pub use tags::{Namespace, Tag, Value, Vendor};
pub use update::{Redact, updated};
pub use xmp::Xmp;

use crate::camera::canon::cr3;
use crate::camera::{fuji, phaseone, sigma};
use crate::codecs::bzip2;
use crate::edit::LensProfile;
use crate::inspect::{self, Format};
use crate::jpeg_file;
use crate::shot::date;
use crate::{MAX_PIXELS, Result, Shot};
use std::fmt;
use std::io::{Read, Seek};
pub(crate) use tags::latin;
use tags::{Directory, Role};
use xmp::ns;

/// All a file says of its photo: [`read`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Metadata {
    /// The summary: camera, lens, exposure and time.
    pub shot: Shot,
    /// The lens's focal length in millimetres.
    pub focal_length: Option<f64>,
    /// The focal length that gives the same view on 36 x 24 mm film, in millimetres.
    pub focal_length_35mm: Option<f64>,
    /// How many stops the photographer asked for over what the camera measured.
    pub exposure_bias: Option<f64>,
    /// Who chose the exposure.
    pub program: Option<ExposureProgram>,
    /// What part of the picture the exposure was measured on.
    pub metering: Option<Metering>,
    /// What the flash did.
    pub flash: Option<Flash>,
    /// How the white balance was chosen.
    pub white_balance: Option<BalanceMode>,
    /// How far the subject was.
    pub subject_distance: Option<Distance>,
    /// When the photo was taken.
    pub taken: Option<Moment>,
    /// When it became a file: for a digital camera, when it was taken.
    pub digitized: Option<Moment>,
    /// When the file was last changed.
    pub modified: Option<Moment>,
    /// Where it was taken.
    pub gps: Option<Gps>,
    /// Who took it.
    pub artist: Option<String>,
    /// Whose it is, and by what terms.
    pub copyright: Option<String>,
    /// What it shows. Some cameras write their own name here.
    pub description: Option<String>,
    /// What wrote the file: the camera's firmware, or a program.
    pub software: Option<String>,
    /// The camera body's serial number.
    pub body_serial: Option<String>,
    /// The lens's serial number.
    pub lens_serial: Option<String>,
    /// What people say of it: its rating, keywords, caption, rights and places. Where a file has
    /// that in more than one way, its XMP comes before legacy IPTC records, and those before
    /// EXIF; a sidecar given to [`Metadata::add_sidecar`] comes before all.
    pub editorial: Editorial,
    /// Where [`Metadata::sources`] say different things.
    pub conflicts: Vec<Conflict>,
    /// What each part says that says anything, in the order they come before each other in.
    pub sources: Vec<(Origin, Editorial)>,
    /// All of the XMP in the file; `None` too if it does not read.
    pub xmp: Option<Xmp>,
    /// The legacy IPTC records in the file.
    pub iptc: Vec<IptcRecord>,
    /// The ICC profile the file holds: a finished picture's colours.
    pub icc: Option<Vec<u8>>,
    /// What only the maker note says.
    pub camera: CameraNotes,
    /// Every tag of the file, in its directories' order.
    pub tags: Vec<Tag>,
}

/// Who chose the exposure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExposureProgram {
    /// The photographer.
    Manual,
    /// The camera.
    Program,
    /// The photographer the f-number, the camera the time.
    AperturePriority,
    /// The photographer the time, the camera the f-number.
    ShutterPriority,
    /// The camera, for depth of field.
    Creative,
    /// The camera, for a fast shutter.
    Action,
    /// The camera, for a close subject before a blurred background.
    Portrait,
    /// The camera, for a sharp background.
    Landscape,
    /// The photographer, by holding the shutter open.
    Bulb,
    /// A number EXIF gives no meaning.
    Other(u16),
}

/// What part of the picture an exposure was measured on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Metering {
    /// All of it alike.
    Average,
    /// The middle more than the rest.
    CenterWeighted,
    /// One spot.
    Spot,
    /// Several spots.
    MultiSpot,
    /// Many parts, weighed by a pattern: matrix, evaluative or multi-segment metering.
    Pattern,
    /// A part of the middle.
    Partial,
    /// A number EXIF gives no meaning.
    Other(u16),
}

/// How the white balance was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BalanceMode {
    /// By the camera.
    Auto,
    /// By the photographer: a preset, a temperature or a measured grey.
    Manual,
}

/// What the flash did, as EXIF's number for it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flash(pub u16);

impl Flash {
    /// Whether it went off.
    pub fn fired(self) -> bool {
        self.0 & 1 != 0
    }

    /// Whether its light was seen to come back; `None` where the camera cannot tell.
    pub fn returned(self) -> Option<bool> {
        match self.0 >> 1 & 3 {
            2 => Some(false),
            3 => Some(true),
            _ => None,
        }
    }

    /// Whether the camera was to decide by itself; `None` where the file does not say.
    pub fn automatic(self) -> Option<bool> {
        match self.0 >> 3 & 3 {
            0 => None,
            mode => Some(mode == 3),
        }
    }

    /// Whether the camera has one.
    pub fn present(self) -> bool {
        self.0 >> 5 & 1 == 0
    }

    /// Whether it was to keep eyes from turning red.
    pub fn red_eye(self) -> bool {
        self.0 >> 6 & 1 != 0
    }
}

/// How far a subject was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Distance {
    /// In metres.
    Metres(f64),
    /// As far as the lens can focus.
    Infinity,
}

/// A time by the camera's clock.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Moment {
    /// The date and time where the clock was set: `2026-12-31T23:59:59`.
    pub local: String,
    /// The digits after the second's decimal point, as many as the camera wrote.
    pub subsecond: Option<String>,
    /// How many minutes the clock was ahead of UTC; `None` where the file does not say.
    pub offset: Option<i32>,
}

/// As ISO 8601 has it, without the parts that are not known: `2026-12-31T23:59:59.25+01:00`.
impl fmt::Display for Moment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.local)?;
        if let Some(subsecond) = &self.subsecond {
            write!(f, ".{subsecond}")?;
        }
        if let Some(offset) = self.offset {
            let sign = if offset < 0 { '-' } else { '+' };
            let minutes = offset.unsigned_abs();
            write!(f, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)?;
        }
        Ok(())
    }
}

/// Where a photo was taken.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Gps {
    /// Whether the receiver had a fix when it wrote the rest; `None` where the file does not say.
    /// Without one it may be where the camera last was.
    pub fix: Option<bool>,
    /// Degrees north of the equator, and with a minus south of it.
    pub latitude: Option<f64>,
    /// Degrees east of Greenwich, and with a minus west of it.
    pub longitude: Option<f64>,
    /// Metres above the sea, and with a minus below it.
    pub altitude: Option<f64>,
    /// Where the camera pointed.
    pub direction: Option<Direction>,
    /// The date in UTC, as the satellites say it: `2026-12-31`.
    pub date: Option<String>,
    /// The time in UTC: `23:59:59`, with a fraction where the file has one.
    pub time: Option<String>,
}

/// Which way the camera pointed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Direction {
    /// Degrees clockwise from north, from 0 to 360.
    pub degrees: f64,
    /// Whether that is the compass's north, not the map's; `None` where the file does not say.
    pub magnetic: Option<bool>,
}

/// All that `bytes` says of its photo. An error is for a file that is not a photo's at all; what
/// is damaged or missing in one is `None`, or a tag that is [`Value::Unread`].
pub fn read(bytes: &[u8]) -> Result<Metadata> {
    if bzip2::is_bzip2(bytes) {
        return read(&crate::unzipped(bytes, MAX_PIXELS)?);
    }
    let format = Format::of(bytes);
    let directories = tags::directories(bytes, format);
    let fields = Fields(&directories);
    let mut out = Metadata {
        shot: Shot::of(bytes),
        tags: tags::all(bytes, format, &directories),
        camera: maker::read(&fields),
        ..fields.metadata()
    };
    match format {
        Format::Iiq => out.phase_one(bytes),
        Format::X3f => out.x3f(bytes),
        _ => {}
    }
    if out.taken.is_none() {
        out.taken = out.shot.taken.clone().map(|local| Moment {
            local,
            subsecond: None,
            offset: None,
        });
    }
    let held = Held::of(bytes, format, &directories);
    out.icc = held.icc;
    out.iptc = held.iptc.map(iptc::read).unwrap_or_default();
    out.xmp = held.xmp;
    if let Some(xmp) = &out.xmp {
        let length = xmp.text(ns::EXIF, "FocalLength").and_then(ratio);
        out.focal_length = out.focal_length.or(length.filter(|v| *v > 0.0));
        out.sources.push((Origin::Xmp, Editorial::from_xmp(xmp)));
    }
    out.sources.push((Origin::Iptc, iptc::editorial(&out.iptc)));
    out.sources.push((Origin::Exif, out.exif(&fields)));
    out.sources.retain(|(_, e)| !e.is_empty());
    out.reconcile();
    Ok(out)
}

/// The metadata a file holds as blocks of other standards.
#[derive(Default)]
struct Held<'a> {
    xmp: Option<Xmp>,
    iptc: Option<&'a [u8]>,
    icc: Option<Vec<u8>>,
}

const XMP_PACKET: u16 = 0x02BC;
const IPTC_RECORDS: u16 = 0x83BB;
const PHOTOSHOP_BLOCKS: u16 = 0x8649;
const ICC_PROFILE: u16 = 0x8773;

impl<'a> Held<'a> {
    fn of(bytes: &'a [u8], format: Format, directories: &[Directory<'a>]) -> Self {
        match format {
            Format::Jpeg => {
                let blocks = jpeg_file::named(bytes, jpeg_file::APP13, jpeg_file::PHOTOSHOP);
                Self {
                    xmp: Xmp::of_jpeg(bytes),
                    iptc: blocks.into_iter().find_map(iptc::in_blocks),
                    icc: jpeg_file::icc(bytes),
                }
            }
            Format::Raf | Format::X3f => {
                let jpegs = match format {
                    Format::Raf => fuji::preview(bytes).into_iter().collect(),
                    _ => sigma::jpegs(bytes),
                };
                Self {
                    xmp: jpegs.into_iter().find_map(Xmp::of_jpeg),
                    ..Self::default()
                }
            }
            Format::Cr3 => Self {
                xmp: cr3::xmp(bytes).and_then(|b| Xmp::parse(b).ok()),
                ..Self::default()
            },
            _ => {
                // The picture's own directory first, then those a DNG's raw image has.
                let find = |tag| {
                    let of = |role| directories.iter().filter(move |d| d.role == role);
                    let mut all = of(Role::Main).chain(of(Role::Image));
                    all.find_map(|d| d.data(tag)).filter(|b| !b.is_empty())
                };
                Self {
                    xmp: find(XMP_PACKET).and_then(|b| Xmp::parse(b).ok()),
                    iptc: find(IPTC_RECORDS)
                        .filter(|b| b[0] == 0x1C)
                        .or_else(|| iptc::in_blocks(find(PHOTOSHOP_BLOCKS)?)),
                    icc: find(ICC_PROFILE).map(<[u8]>::to_vec),
                }
            }
        }
    }
}

/// A number as XMP writes EXIF's: `48/6`, or as it is.
pub(crate) fn ratio(text: &str) -> Option<f64> {
    let (a, b) = text.split_once('/').unwrap_or((text, "1"));
    let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    Some(a / b).filter(|v| v.is_finite())
}

/// The corrections a camera's own raw file holds for its lens, as a profile.
pub(crate) fn lens(bytes: &[u8], format: Format) -> Option<LensProfile> {
    if !matches!(format, Format::Tiff | Format::Raf) {
        return None;
    }
    let directories = tags::directories(bytes, format);
    maker::correction(&Fields(&directories)).profile("")
}

/// [`read`], reading only the parts of a file that hold metadata: see
/// [`inspect_from`](crate::inspect_from). The tags that hold pictures, or other large tables,
/// come as [`Value::Unread`].
pub fn read_from<R: Read + Seek>(reader: R) -> Result<Metadata> {
    let file = inspect::load(reader)?;
    let mut out = read(&file.bytes)?;
    if !bzip2::is_bzip2(&file.bytes) {
        for tag in &mut out.tags {
            if !file.has(tag.offset, tag.value.len()) {
                tag.value = Value::Unread;
            }
        }
    }
    Ok(out)
}

/// A file's directories, asked by what they are for.
pub(crate) struct Fields<'a>(pub &'a [Directory<'a>]);

impl<'a> Fields<'a> {
    pub fn all(&self, role: Role) -> impl Iterator<Item = &'a Directory<'a>> {
        self.0.iter().filter(move |d| d.role == role)
    }

    /// The bytes of the first of `role`'s to have `tag`.
    pub fn bytes(&self, role: Role, tag: u16) -> Option<&'a [u8]> {
        self.all(role)
            .find_map(|d| d.tiff.bytes_of(&d.ifd, tag).ok()?)
    }

    /// `tag`'s text, unless it is blank.
    pub fn text(&self, role: Role, tag: u16) -> Option<String> {
        words(self.bytes(role, tag)?)
    }

    pub fn numbers(&self, role: Role, tag: u16) -> Option<Vec<f64>> {
        self.all(role).find_map(|d| d.tiff.get(&d.ifd, tag).ok()?)
    }

    pub fn number(&self, role: Role, tag: u16) -> Option<f64> {
        let first = self.numbers(role, tag)?.first().copied();
        first.filter(|v| v.is_finite())
    }

    /// A tag's first rational, unreduced.
    fn rational(&self, role: Role, tag: u16) -> Option<(u32, u32)> {
        self.all(role)
            .find_map(|d| match tags::value(&d.tiff, d.ifd.find(tag)?, 1024).0 {
                Value::Rational(v) => v.first().copied(),
                _ => None,
            })
    }

    fn metadata(&self) -> Metadata {
        // Older files have EXIF's tags in IFD0.
        let either = |tag| {
            self.number(Role::Exif, tag)
                .or_else(|| self.number(Role::Main, tag))
        };
        let words = |tag| {
            self.text(Role::Main, tag)
                .or_else(|| self.text(Role::Exif, tag))
        };
        let positive = |v: &f64| *v > 0.0;
        let code = |tag| either(tag).map(|v| v as u16);
        let moment = |date: u16, fraction: u16, offset: u16| {
            let own = words(date).and_then(|t| crate::shot::date(&t));
            Some(Moment {
                local: own?,
                subsecond: words(fraction).filter(|s| s.bytes().all(|b| b.is_ascii_digit())),
                offset: words(offset).and_then(|t| minutes(&t)),
            })
        };
        let mut taken = moment(0x9003, 0x9291, 0x9011);
        if let Some(taken) = &mut taken {
            // TIFF/EP's whole hours.
            let hours = either(0x882A).filter(|h| h.abs() <= 14.0);
            taken.offset = taken.offset.or(hours.map(|h| (h * 60.0) as i32));
        }
        Metadata {
            focal_length: either(0x920A).filter(positive),
            focal_length_35mm: either(0xA405).filter(positive),
            exposure_bias: either(0x9204).filter(|v| v.abs() < 100.0),
            program: code(0x8822).and_then(|v| {
                use ExposureProgram::*;
                Some(match v {
                    0 => return None,
                    1 => Manual,
                    2 => Program,
                    3 => AperturePriority,
                    4 => ShutterPriority,
                    5 => Creative,
                    6 => Action,
                    7 => Portrait,
                    8 => Landscape,
                    9 => Bulb,
                    v => Other(v),
                })
            }),
            metering: code(0x9207).and_then(|v| {
                use Metering::*;
                Some(match v {
                    0 => return None,
                    1 => Average,
                    2 => CenterWeighted,
                    3 => Spot,
                    4 => MultiSpot,
                    5 => Pattern,
                    6 => Partial,
                    v => Other(v),
                })
            }),
            flash: code(0x9209).map(Flash),
            white_balance: code(0xA403).and_then(|v| match v {
                0 => Some(BalanceMode::Auto),
                1 => Some(BalanceMode::Manual),
                _ => None,
            }),
            subject_distance: self
                .rational(Role::Exif, 0x9206)
                .or_else(|| self.rational(Role::Main, 0x9206))
                .and_then(|(n, d)| match (n, d) {
                    (0, _) | (_, 0) => None,
                    (u32::MAX, _) => Some(Distance::Infinity),
                    (n, d) => Some(Distance::Metres(f64::from(n) / f64::from(d))),
                }),
            taken,
            digitized: moment(0x9004, 0x9292, 0x9012),
            modified: moment(0x0132, 0x9290, 0x9010),
            gps: self.gps(),
            artist: words(0x013B),
            // A photographer's and an editor's, a zero between.
            copyright: words(0x8298),
            description: words(0x010E),
            software: words(0x0131),
            body_serial: words(0xA431)
                .or_else(|| words(0xC62F))
                .or_else(|| words(0xFDE9)),
            lens_serial: words(0xA435).filter(|s| s.chars().any(|c| c != '0')),
            ..Metadata::default()
        }
    }

    fn gps(&self) -> Option<Gps> {
        let gps = Role::Gps;
        let letter = |tag| self.text(gps, tag).and_then(|s| s.chars().next());
        let angle = |tag: u16, letters: [char; 2], most: f64| {
            let parts = self.numbers(gps, tag)?;
            let [degrees, rest @ ..] = parts.as_slice() else {
                return None;
            };
            let part = |i: usize| {
                rest.get(i)
                    .copied()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0)
            };
            let angle = degrees + part(0) / 60.0 + part(1) / 3600.0;
            // Without its letter there is no telling which side it is.
            let sign = match letter(tag - 1)?.to_ascii_uppercase() {
                c if c == letters[0] => 1.0,
                c if c == letters[1] => -1.0,
                _ => return None,
            };
            Some(sign * angle).filter(|v| v.abs() <= most)
        };
        let clock = self.numbers(gps, 0x07).and_then(|t| {
            let [h, m, s] = t.first_chunk().copied()?;
            let valid = (0.0..24.0).contains(&h) && (0.0..60.0).contains(&m);
            let whole = format!("{h:02.0}:{m:02.0}:{:02.0}", s.floor());
            let fraction = format!("{:.3}", s.fract());
            let fraction = fraction
                .trim_start_matches('0')
                .trim_end_matches(['0', '.']);
            (valid && (0.0..61.0).contains(&s)).then(|| whole + fraction)
        });
        let date = self.text(gps, 0x1D).and_then(|d| {
            let whole = date(&format!("{d} 00:00:00"))?;
            whole.get(..10).filter(|d| *d > "1970").map(str::to_owned)
        });
        let found = Gps {
            fix: None,
            latitude: angle(2, ['N', 'S'], 90.0),
            longitude: angle(4, ['E', 'W'], 180.0),
            altitude: self.number(gps, 0x06).map(|metres| {
                match self.number(gps, 0x05) {
                    // 3 is EXIF 3.0's, below the ellipsoid.
                    Some(1.0 | 3.0) => -metres,
                    _ => metres,
                }
            }),
            direction: self
                .number(gps, 0x11)
                .filter(|d| (0.0..=360.0).contains(d))
                .map(|degrees| Direction {
                    degrees,
                    magnetic: match letter(0x10) {
                        Some('M') => Some(true),
                        Some('T') => Some(false),
                        _ => None,
                    },
                }),
            // Unset receivers give a time without a date, or midnight on the epoch.
            time: clock.filter(|_| date.is_some()),
            date,
        };
        let fix = match letter(0x09) {
            Some('A') => Some(true),
            Some('V') => Some(false),
            _ => None,
        };
        (found != Gps::default()).then_some(Gps { fix, ..found })
    }
}

/// `bytes` as text, unless it is blank or a stand-in for that (`----`).
pub(crate) fn words(bytes: &[u8]) -> Option<String> {
    let text = latin(bytes);
    let text = text.trim();
    let some = text.chars().any(char::is_alphanumeric);
    some.then(|| text.to_owned())
}

/// The minutes of an offset from UTC as EXIF writes it, `+01:00` or `Z`.
pub(crate) fn minutes(text: &str) -> Option<i32> {
    let text = text.trim();
    if text == "Z" {
        return Some(0);
    }
    let (sign, rest) = match text.split_at_checked(1)? {
        ("+", rest) => (1, rest),
        ("-", rest) => (-1, rest),
        _ => return None,
    };
    let (hours, minutes) = rest.split_once(':')?;
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    ((0..=14).contains(&hours) && (0..60).contains(&minutes))
        .then_some(sign * (hours * 60 + minutes))
}

impl Metadata {
    /// Takes in what a sidecar says, before all that the file does. Another given later takes
    /// the first's place.
    pub fn add_sidecar(&mut self, sidecar: &Xmp) {
        self.sources
            .retain(|(origin, _)| *origin != Origin::Sidecar);
        let said = Editorial::from_xmp(sidecar);
        if !said.is_empty() {
            self.sources.insert(0, (Origin::Sidecar, said));
        }
        self.reconcile();
    }

    fn reconcile(&mut self) {
        let sources: Vec<_> = self.sources.iter().map(|(o, e)| (*o, e)).collect();
        (self.editorial, self.conflicts) = editorial::reconciled(&sources);
    }

    /// What EXIF says as people would, with Windows's own tags for what it has none for.
    fn exif(&self, fields: &Fields) -> Editorial {
        let mut out = Editorial::default();
        let mut put = |field: Field, text: Option<String>| {
            let texts: Vec<String> = match field {
                Field::Creators | Field::Keywords => {
                    let text = text.unwrap_or_default();
                    let parts = text.split(';').map(str::trim).filter(|t| !t.is_empty());
                    parts.map(str::to_owned).collect()
                }
                _ => text.into_iter().collect(),
            };
            if !texts.is_empty() {
                out.put(field, FieldValue::from_texts(field.kind(), texts));
            }
        };
        let wide = |tag| {
            let (words, _) = fields.bytes(Role::Main, tag)?.as_chunks::<2>();
            let words: Vec<u16> = words.iter().map(|w| u16::from_le_bytes(*w)).collect();
            let text = String::from_utf16_lossy(&words);
            Some(text.trim_end_matches('\0').to_owned())
        };
        put(Field::Caption, self.description.clone());
        put(Field::Creators, self.artist.clone());
        put(Field::Rights, self.copyright.clone());
        put(Field::Title, wide(0x9C9B));
        put(Field::Keywords, wide(0x9C9E));
        put(Field::Created, self.taken.as_ref().map(Moment::to_string));
        let stars = fields.number(Role::Main, 0x4746);
        if let Some(stars) = stars.filter(|r| (0.0..=5.0).contains(r)) {
            out.put(Field::Rating, FieldValue::Number(stars as i32));
        }
        if let Some(Gps {
            fix: None | Some(true),
            latitude: Some(north),
            longitude: Some(east),
            ..
        }) = self.gps
        {
            out.put(Field::Position, FieldValue::Point(north, east));
        }
        out
    }

    /// Fills in what a Phase One's own directory says.
    fn phase_one(&mut self, bytes: &[u8]) {
        let Some(dir) = phaseone::Directory::read(bytes) else {
            return;
        };
        let float = |tag| dir.value(tag).map(f32::from_bits).map(f64::from);
        let text = |tag| dir.data(tag).and_then(words);
        let positive = |v: &f64| v.is_finite() && *v > 0.0;
        self.focal_length = self.focal_length.or(float(0x0403).filter(positive));
        let bias = float(0x0402).filter(|v| v.abs() < 100.0);
        self.exposure_bias = self.exposure_bias.or(bias);
        self.body_serial = self.body_serial.take().or_else(|| text(0x0102));
        self.software = self.software.take().or_else(|| text(0x0203));
        self.camera.firmware = text(0x0301);
    }

    /// Fills in what an X3F's properties say, for the cameras whose JPEG has no EXIF.
    fn x3f(&mut self, bytes: &[u8]) {
        let list = sigma::properties(bytes);
        let text = |name: &str| {
            let found = list.iter().find(|p| p.0 == name).map(|p| p.1.trim());
            found.filter(|v| !v.is_empty()).map(str::to_owned)
        };
        let number = |name| text(name)?.parse::<f64>().ok().filter(|v| v.is_finite());
        let positive = |v: &f64| *v > 0.0;
        self.focal_length = self.focal_length.or(number("FLENGTH").filter(positive));
        let film = number("FLEQ35MM").filter(positive);
        self.focal_length_35mm = self.focal_length_35mm.or(film);
        self.exposure_bias = self.exposure_bias.or(number("EXPCOMP"));
        self.body_serial = self.body_serial.take().or_else(|| text("CAMSERIAL"));
        self.camera.firmware = self.camera.firmware.take().or_else(|| text("FIRMVERS"));
    }
}
