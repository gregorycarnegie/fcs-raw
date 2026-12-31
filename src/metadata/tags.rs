//! Every tag a file holds, as it holds it.

use crate::camera::canon::{cr3, crw};
use crate::camera::{self, fuji, minolta, olympus, phaseone, sigma};
use crate::inspect::{Format, GPS_IFD, INTEROP_IFD};
use crate::jpeg_file;
use crate::raster;
use crate::tiff::tags::{EXIF_IFD, KDC_IFD, MAKER_NOTE, SUB_IFDS};
use crate::tiff::{Entry, Ifd, Tiff, reads};

/// More tags than any camera writes; the rest of a file's are left out.
const MAX_TAGS: usize = 1 << 16;
/// The bytes of values kept, all tags together: a file can have many tags share the same ones.
const MAX_VALUES: usize = 64 << 20;
/// More entries than any camera writes: what has them is no directory.
const MAX_ENTRIES: usize = 1024;

/// Adobe's own part of a DNG, where its converter keeps the original's maker note.
const DNG_PRIVATE_DATA: u16 = 0xC634;
const NIKON_PREVIEW: u16 = 0x11;
/// Equipment, CameraSettings, RawDevelopment and its second, ImageProcessing, FocusInfo, RawInfo.
const OLYMPUS_DIRECTORIES: [u16; 7] = [0x2010, 0x2020, 0x2030, 0x2031, 0x2040, 0x2050, 0x3000];

/// Whose numbers a tag's ID is one of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Namespace {
    /// TIFF's and EXIF's, DNG's among them.
    Tiff,
    /// EXIF's of where the photo was taken.
    Gps,
    /// EXIF's of which files go together.
    Interoperability,
    /// A maker's own, in its maker note.
    Maker(Vendor),
    /// Canon's CIFF: a CRW's records.
    Ciff,
    /// Fujifilm's: the table of a RAF's header.
    Raf,
    /// Phase One's: an IIQ's own directory.
    PhaseOne,
    /// Sigma's: an X3F's properties, which have a [`Tag::name`] and are numbered as they come.
    X3f,
}

/// Whose maker note a tag is in: the maker of its layout, which another's camera may use (a
/// Samsung GX's is Pentax's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum Vendor {
    Apple,
    Canon,
    Fujifilm,
    Leica,
    Minolta,
    Nikon,
    Olympus,
    Panasonic,
    Pentax,
    Ricoh,
    Samsung,
    Sigma,
    Sony,
    /// None of these.
    Other,
}

/// A tag's values, exactly as the file has them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// BYTE.
    Byte(Vec<u8>),
    /// ASCII, or EXIF 3.0's UTF-8, with its ending zeros: see [`Tag::text`].
    Ascii(Vec<u8>),
    /// SHORT.
    Short(Vec<u16>),
    /// LONG, or IFD.
    Long(Vec<u32>),
    /// RATIONAL: numerators and denominators, not reduced.
    Rational(Vec<(u32, u32)>),
    /// SBYTE.
    SignedByte(Vec<i8>),
    /// UNDEFINED, or bytes of a record that has no type.
    Undefined(Vec<u8>),
    /// SSHORT.
    SignedShort(Vec<i16>),
    /// SLONG.
    SignedLong(Vec<i32>),
    /// SRATIONAL.
    SignedRational(Vec<(i32, i32)>),
    /// FLOAT.
    Float(Vec<f32>),
    /// DOUBLE.
    Double(Vec<f64>),
    /// Not read: of no type there is, outside the file, or more than is kept of one file.
    Unread,
}

impl Value {
    /// The bytes its values take in the file.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Byte(v) | Self::Ascii(v) | Self::Undefined(v) => v.len(),
            Self::SignedByte(v) => v.len(),
            Self::Short(v) => v.len() * 2,
            Self::SignedShort(v) => v.len() * 2,
            Self::Long(v) => v.len() * 4,
            Self::SignedLong(v) => v.len() * 4,
            Self::Float(v) => v.len() * 4,
            Self::Rational(v) => v.len() * 8,
            Self::SignedRational(v) => v.len() * 8,
            Self::Double(v) => v.len() * 8,
            Self::Unread => 0,
        }
    }
}

/// One tag of a file, known to this crate or not.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Tag {
    /// The directory it is in, by the way there: `IFD0`, `IFD0/Exif/MakerNote`. A directory in
    /// a JPEG or a box inside the file starts with that: `JPEG/IFD0`, `CMT2`.
    pub directory: String,
    /// Whose number [`Tag::id`] is.
    pub namespace: Namespace,
    /// Its number.
    pub id: u32,
    /// Its name, where the file gives names instead of numbers.
    pub name: Option<String>,
    /// TIFF's number for its type; 0 where the format has no types.
    pub kind: u16,
    /// How many values the file says it has.
    pub count: usize,
    /// They themselves.
    pub value: Value,
    /// Where in the file its values start.
    pub offset: usize,
}

impl Tag {
    /// Its text, without what follows the first zero; `None` for a tag of another type. Bytes
    /// that are not UTF-8 are read as Latin-1, which many cameras and programs write.
    pub fn text(&self) -> Option<String> {
        match &self.value {
            Value::Ascii(b) => Some(latin(b)),
            _ => None,
        }
    }

    /// Its values as numbers, a rational one's divided out; `None` for text and what was not
    /// read.
    pub fn numbers(&self) -> Option<Vec<f64>> {
        Some(match &self.value {
            Value::Byte(v) | Value::Undefined(v) => v.iter().map(|&v| v.into()).collect(),
            Value::Short(v) => v.iter().map(|&v| v.into()).collect(),
            Value::Long(v) => v.iter().map(|&v| v.into()).collect(),
            Value::Rational(v) => v.iter().map(|v| f64::from(v.0) / f64::from(v.1)).collect(),
            Value::SignedByte(v) => v.iter().map(|&v| v.into()).collect(),
            Value::SignedShort(v) => v.iter().map(|&v| v.into()).collect(),
            Value::SignedLong(v) => v.iter().map(|&v| v.into()).collect(),
            Value::SignedRational(v) => v.iter().map(|v| f64::from(v.0) / f64::from(v.1)).collect(),
            Value::Float(v) => v.iter().map(|&v| v.into()).collect(),
            Value::Double(v) => v.clone(),
            Value::Ascii(_) | Value::Unread => return None,
        })
    }
}

/// `bytes` up to the first zero as text: UTF-8, or else Latin-1.
pub(crate) fn latin(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let bytes = &bytes[..end];
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// What a directory is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// IFD0: the photo's own.
    Main,
    /// Another image's.
    Image,
    Exif,
    Gps,
    Interoperability,
    Maker(Vendor),
    /// One that the maker note places, by the tag that does.
    MakerSub(Vendor, u16),
}

/// Canon's tag for what the camera was at, whose layout changes with the model.
pub(crate) const CANON_STATE: u16 = 0x0D;

/// A directory of a file, and the TIFF its offsets count in.
#[derive(Clone)]
pub(crate) struct Directory<'a> {
    pub path: String,
    pub role: Role,
    pub tiff: Tiff<'a>,
    pub ifd: Ifd,
}

/// The vendor's own directory in the maker note of `make`'s camera, `note` at `at` in `tiff`,
/// whose offsets count from the note's start or from `tiff`'s.
fn vendor_note<'a>(
    tiff: &Tiff<'a>,
    at: usize,
    note: &'a [u8],
    make: &str,
) -> Option<(Vendor, Tiff<'a>, Ifd)> {
    let order = |at: usize| match note.get(at..at + 2)? {
        b"II" => Some(true),
        b"MM" => Some(false),
        _ => None,
    };
    let from_file = |vendor, little, skip: usize| Some((vendor, tiff.bytes, little, at + skip));
    let from_note = |vendor, little, first| Some((vendor, note, little, first));
    let starts = |s: &[u8]| note.starts_with(s);
    let makes = |s: &str| make.to_ascii_uppercase().starts_with(s);
    if starts(b"Nikon\0") && order(10).is_some() {
        let inner = Tiff::new(&note[10..])?;
        return Some((Vendor::Nikon, inner, inner.ifd(inner.first_ifd).ok()?));
    }
    let (vendor, bytes, little, first_ifd) = if starts(b"Nikon\0") {
        from_file(Vendor::Nikon, tiff.little, 8)
    } else if starts(b"OLYMPUS\0") {
        from_note(Vendor::Olympus, order(8)?, 12)
    } else if starts(b"OM SYSTEM\0") {
        from_note(Vendor::Olympus, order(12)?, 16)
    } else if starts(b"OLYMP\0") || starts(b"EPSON\0") {
        from_file(Vendor::Olympus, tiff.little, 8)
    } else if starts(b"FUJIFILM") {
        let first = u32::from_le_bytes(*note.get(8..)?.first_chunk()?);
        from_note(Vendor::Fujifilm, true, first as usize)
    } else if starts(b"Panasonic\0") {
        from_file(Vendor::Panasonic, tiff.little, 12)
    } else if starts(b"SONY") {
        from_file(Vendor::Sony, tiff.little, 12)
    } else if starts(b"PENTAX \0") {
        from_note(Vendor::Pentax, order(8)?, 10)
    } else if starts(b"SAMSUNG\0") && order(8).is_some() {
        // Pentax's, in the DNGs of the cameras it made for Samsung and of Ricoh's GRs.
        from_note(Vendor::Pentax, order(8)?, 10)
    } else if starts(b"RICOH\0") && order(6).is_some() {
        from_note(Vendor::Pentax, order(6)?, 8)
    } else if starts(b"AOC\0") {
        from_file(Vendor::Pentax, order(4).unwrap_or(tiff.little), 6)
    } else if starts(b"Apple iOS\0") {
        from_note(Vendor::Apple, order(12)?, 14)
    } else if starts(b"LEICA\0") {
        // The two bytes after the name say which layout; 0 is Panasonic's.
        match note.get(6..8)? {
            [0, 0] => from_file(Vendor::Panasonic, tiff.little, 8),
            _ => from_note(Vendor::Leica, tiff.little, 8),
        }
    } else if starts(b"Ricoh") || starts(b"RICOH") {
        from_file(Vendor::Ricoh, tiff.little, 8)
    } else if starts(b"SIGMA\0") || starts(b"FOVEON\0") {
        from_file(Vendor::Sigma, tiff.little, 10)
    } else if makes("CANON") {
        from_file(Vendor::Canon, tiff.little, 0)
    } else if makes("SAMSUNG") {
        from_note(Vendor::Samsung, tiff.little, 0)
    } else if makes("MINOLTA") || makes("KONICA") {
        from_file(Vendor::Minolta, tiff.little, 0)
    } else if makes("NIKON") {
        from_file(Vendor::Nikon, tiff.little, 0)
    } else if makes("SONY") {
        from_file(Vendor::Sony, tiff.little, 0)
    } else if makes("LEICA") {
        from_file(Vendor::Leica, tiff.little, 0)
    } else {
        from_file(Vendor::Other, tiff.little, 0)
    }?;
    let shift = if std::ptr::eq(bytes, note) {
        0
    } else {
        tiff.shift
    };
    let inner = Tiff {
        bytes,
        little,
        first_ifd,
        shift,
    };
    // The other byte order too: Adobe's converter does not say whose the note is in.
    let turned = Tiff {
        little: !little,
        ..inner
    };
    [inner, turned].into_iter().find_map(|tiff| {
        let ifd = tiff.ifd(first_ifd).ok()?;
        let n = ifd.entries().len();
        // What only happens to be laid out like a directory has types TIFF has not.
        let known = ifd.entries().iter().filter(|e| e.size().is_some()).count();
        let sane = (1..=MAX_ENTRIES).contains(&n) && known * 8 >= n * 7;
        (sane && (vendor != Vendor::Other || known == n)).then_some((vendor, tiff, ifd))
    })
}

/// The original's maker note in what Adobe's converter keeps, `data` at `at` in the DNG: where it
/// is, and what its offsets have moved by.
fn adobe_note<'a>(
    data: &'a [u8],
    at: usize,
    tiff: &Tiff<'a>,
) -> Option<(usize, &'a [u8], Tiff<'a>)> {
    let mut next = data.starts_with(b"Adobe\0").then_some(6)?;
    loop {
        let head = data.get(next..next + 8)?;
        let size = u32::from_be_bytes(*head.last_chunk()?) as usize;
        let body = data.get(next + 8..(next + 8).checked_add(size)?)?;
        if &head[..4] == b"MakN" {
            let little = body.get(..2)? == b"II";
            let was = u32::from_be_bytes(*body.get(2..)?.first_chunk()?);
            let place = at + next + 8 + 6;
            let moved = Tiff {
                little,
                shift: place as i64 - i64::from(was),
                ..*tiff
            };
            return Some((place, &body[6..], moved));
        }
        // Each starts at an even place.
        next += 8 + size + size % 2;
    }
}

/// `tiff`'s directories, each path after `prefix`.
pub(crate) fn of_tiff<'a>(tiff: Tiff<'a>, prefix: &str, out: &mut Vec<Directory<'a>>) {
    let Ok(chain) = camera::chain(&tiff) else {
        return;
    };
    let make = camera::text(&tiff, &chain[0], camera::MAKE).unwrap_or_default();
    let mut add = |path: String, role, tiff: Tiff<'a>, ifd: Ifd| {
        if ifd.entries().len() <= MAX_ENTRIES && out.len() < 256 {
            out.push(Directory {
                path,
                role,
                tiff,
                ifd,
            });
        }
    };
    for (i, ifd) in chain.into_iter().enumerate() {
        let path = format!("{prefix}IFD{i}");
        let role = if i == 0 { Role::Main } else { Role::Image };
        add(path.clone(), role, tiff, ifd.clone());
        let places = |tag| tiff.get(&ifd, tag).ok().flatten().unwrap_or_default();
        for (j, at) in places(SUB_IFDS).into_iter().take(16).enumerate() {
            if let Ok(sub) = tiff.ifd(at as usize) {
                add(format!("{path}/SubIFD{j}"), Role::Image, tiff, sub);
            }
        }
        let placed = |ifd: &Ifd, tag| tiff.ifd(tiff.uint(ifd, tag).ok()? as usize).ok();
        if let Some(gps) = placed(&ifd, GPS_IFD) {
            add(format!("{path}/GPS"), Role::Gps, tiff, gps);
        }
        if let Some(kdc) = placed(&ifd, KDC_IFD) {
            add(format!("{path}/KDC"), Role::Image, tiff, kdc);
        }
        if let Some(raf) = placed(&ifd, fuji::RAF_DIRECTORY) {
            add(format!("{path}/RAF"), Role::Image, tiff, raf);
        }
        let exif = placed(&ifd, EXIF_IFD);
        let own = exif.as_ref().and_then(|exif| {
            let (at, note) = tiff.bytes_at(exif, MAKER_NOTE).ok()??;
            Some((at, note, tiff, format!("{path}/Exif/MakerNote")))
        });
        if let Some(exif) = exif {
            if let Some(other) = placed(&exif, INTEROP_IFD) {
                let role = Role::Interoperability;
                add(format!("{path}/Exif/Interoperability"), role, tiff, other);
            }
            add(format!("{path}/Exif"), Role::Exif, tiff, exif);
        }
        let kept = || {
            let (at, data) = tiff.bytes_at(&ifd, DNG_PRIVATE_DATA).ok()??;
            let path = format!("{path}/DNGPrivateData/MakerNote");
            // Pentax's DNGs keep the note there as it is.
            let names: [&[u8]; 4] = [b"PENTAX \0", b"AOC\0", b"SAMSUNG\0", b"RICOH\0"];
            if names.iter().any(|name| data.starts_with(name)) {
                return Some((at, data, tiff, path));
            }
            let (at, note, moved) = adobe_note(data, at, &tiff)?;
            Some((at, note, moved, path))
        };
        let Some((at, note, base, path)) = own.or_else(kept) else {
            continue;
        };
        let Some((vendor, inner, ifd)) = vendor_note(&base, at, note, &make) else {
            continue;
        };
        let subs: &[u16] = match vendor {
            Vendor::Olympus => &OLYMPUS_DIRECTORIES,
            Vendor::Nikon => &[NIKON_PREVIEW],
            _ => &[],
        };
        for &tag in subs {
            if let Some(sub) = olympus::sub_directory(&inner, &ifd, tag) {
                let role = Role::MakerSub(vendor, tag);
                add(format!("{path}/{tag:#06x}"), role, inner, sub);
            }
        }
        add(path, Role::Maker(vendor), inner, ifd);
    }
}

/// Every directory of the file.
pub(crate) fn directories(bytes: &[u8], format: Format) -> Vec<Directory<'_>> {
    let mut out = Vec::new();
    match format {
        Format::Dng | Format::Tiff | Format::Iiq => {
            if let Some(tiff) = Tiff::new(bytes) {
                of_tiff(tiff, "", &mut out);
                // Panasonic's EXIF is in the picture its raw directory holds.
                let main = out.first().map(|d| d.ifd.clone()).unwrap_or_default();
                if let Ok(Some(jpeg)) = tiff.bytes_of(&main, camera::PANA_JPEG)
                    && let Some(inner) = Tiff::of_jpeg(jpeg)
                {
                    of_tiff(inner, "JPEG/", &mut out);
                }
            }
        }
        Format::Raf => {
            if let Some(tiff) = fuji::exif(bytes) {
                of_tiff(tiff, "JPEG/", &mut out);
            }
            let raw = jpeg_file::be32(bytes, 100).filter(|&at| at > 0);
            if let Some(tiff) = raw.and_then(|at| Tiff::new(bytes.get(at..)?)) {
                let from = out.len();
                of_tiff(tiff, "RAF/", &mut out);
                for d in &mut out[from..] {
                    d.role = Role::Image; // the sensor's, which says nothing of the shot
                }
            }
        }
        Format::Jpeg => {
            if let Some(tiff) = Tiff::of_jpeg(bytes) {
                of_tiff(tiff, "", &mut out);
            }
        }
        Format::Png | Format::Jxl => {
            if let Some(tiff) = raster::exif(bytes) {
                of_tiff(tiff, "", &mut out);
            }
        }
        Format::Mrw => {
            if let Some(tiff) = minolta::exif(bytes) {
                of_tiff(tiff, "TTW/", &mut out);
            }
        }
        Format::X3f => {
            if let Some(tiff) = sigma::jpegs(bytes).into_iter().find_map(Tiff::of_jpeg) {
                of_tiff(tiff, "JPEG/", &mut out);
            }
        }
        Format::Cr3 => {
            for (kind, role) in [
                (b"CMT1", Role::Main),
                (b"CMT2", Role::Exif),
                (b"CMT3", Role::Maker(Vendor::Canon)),
                (b"CMT4", Role::Gps),
            ] {
                if let Some(tiff) = cr3::metadata(bytes, kind)
                    && let Ok(ifd) = tiff.ifd(tiff.first_ifd)
                    && ifd.entries().len() <= MAX_ENTRIES
                {
                    let path = String::from_utf8_lossy(kind).into_owned();
                    out.push(Directory {
                        path,
                        role,
                        tiff,
                        ifd,
                    });
                }
            }
            // The state of the camera is beside the image, in a note of its own.
            let state = cr3::timed_notes(bytes).into_iter().find_map(|tiff| {
                let ifd = tiff.ifd(tiff.first_ifd).ok()?;
                let is = ifd.has(CANON_STATE) && ifd.entries().len() <= MAX_ENTRIES;
                is.then_some((tiff, ifd))
            });
            out.extend(state.map(|(tiff, ifd)| Directory {
                path: "CTMD".into(),
                role: Role::MakerSub(Vendor::Canon, CANON_STATE),
                tiff,
                ifd,
            }));
        }
        Format::Crw | Format::Ari | Format::Lri | Format::Cam | Format::Headerless => {}
    }
    out
}

impl<'a> Directory<'a> {
    /// The bytes of `tag`'s values, whatever type they are given.
    pub(crate) fn data(&self, tag: u16) -> Option<&'a [u8]> {
        let e = self.ifd.find(tag)?;
        let size = e.size()?;
        let at = self.tiff.start(e, size).ok()?;
        self.tiff.bytes.get(at..at.checked_add(size)?)
    }
}

/// The values of `e`, and where they start; at most `left` bytes of them.
pub(crate) fn value(tiff: &Tiff, e: Entry, left: usize) -> (Value, usize) {
    let read = || {
        let size = e.size()?;
        let at = tiff.start(e, size).ok()?;
        tiff.bytes.get(at..at.checked_add(size)?)?;
        if size > left {
            return Some((Value::Unread, at));
        }
        let (width, each) = match e.kind {
            5 | 10 | 12 => (4, 2),
            _ => (size / e.count.max(1), 1),
        };
        let bytes = || tiff.bytes[at..at + size].to_vec();
        let words = || reads::words(tiff.bytes, at, width, e.count * each, tiff.little);
        let pairs = || {
            let words = words()?;
            let (pairs, _) = words.as_chunks::<2>();
            Some(pairs.iter().map(|p| (p[0], p[1])).collect::<Vec<_>>())
        };
        if e.count == 0 {
            return Some((Value::Undefined(Vec::new()), at));
        }
        let value = match e.kind {
            1 => Value::Byte(bytes()),
            2 | 129 => Value::Ascii(bytes()),
            3 => Value::Short(words()?.into_iter().map(|v| v as u16).collect()),
            4 | 13 => Value::Long(words()?),
            5 => Value::Rational(pairs()?),
            6 => Value::SignedByte(bytes().into_iter().map(|v| v as i8).collect()),
            7 => Value::Undefined(bytes()),
            8 => Value::SignedShort(words()?.into_iter().map(|v| v as i16).collect()),
            9 => Value::SignedLong(words()?.into_iter().map(|v| v as i32).collect()),
            10 => {
                let pairs = pairs()?.into_iter();
                Value::SignedRational(pairs.map(|(a, b)| (a as i32, b as i32)).collect())
            }
            11 => Value::Float(words()?.into_iter().map(f32::from_bits).collect()),
            _ => {
                let bits = |(a, b): (u32, u32)| match tiff.little {
                    true => u64::from(b) << 32 | u64::from(a),
                    false => u64::from(a) << 32 | u64::from(b),
                };
                Value::Double(
                    pairs()?
                        .into_iter()
                        .map(|p| f64::from_bits(bits(p)))
                        .collect(),
                )
            }
        };
        Some((value, at))
    };
    read().unwrap_or((Value::Unread, e.field))
}

/// Every tag of the file: those of its directories, and of the makers' own lists.
pub(crate) fn all(bytes: &[u8], format: Format, directories: &[Directory]) -> Vec<Tag> {
    let place = |part: &[u8]| (part.as_ptr() as usize).saturating_sub(bytes.as_ptr() as usize);
    let mut left = MAX_VALUES;
    let mut out = Vec::new();
    for d in directories {
        let namespace = match d.role {
            Role::Main | Role::Image | Role::Exif => Namespace::Tiff,
            Role::Gps => Namespace::Gps,
            Role::Interoperability => Namespace::Interoperability,
            Role::Maker(vendor) | Role::MakerSub(vendor, _) => Namespace::Maker(vendor),
        };
        for &e in d.ifd.entries() {
            if out.len() >= MAX_TAGS {
                return out;
            }
            let (value, at) = value(&d.tiff, e, left);
            if value != Value::Unread {
                left -= e.size().unwrap_or(0).min(left);
            }
            out.push(Tag {
                directory: d.path.clone(),
                namespace,
                id: e.tag.into(),
                name: None,
                kind: e.kind,
                count: e.count,
                value,
                offset: place(d.tiff.bytes) + at,
            });
        }
    }
    let mut record = |directory: &str, namespace, id, data: &[u8]| {
        let kept = data.len() <= left;
        left -= if kept { data.len() } else { 0 };
        out.push(Tag {
            directory: directory.to_owned(),
            namespace,
            id,
            name: None,
            kind: 0,
            count: data.len(),
            value: match kept {
                true => Value::Undefined(data.to_vec()),
                false => Value::Unread,
            },
            offset: place(data),
        });
    };
    match format {
        Format::Crw => {
            for (tag, data) in crw::heap(bytes).unwrap_or_default() {
                record("CIFF", Namespace::Ciff, tag.into(), data);
            }
        }
        Format::Raf => {
            for (tag, data) in fuji::table(bytes).unwrap_or_default() {
                record("RAF", Namespace::Raf, tag.into(), data);
            }
        }
        Format::Iiq => {
            if let Some(dir) = phaseone::Directory::read(bytes) {
                for (tag, data) in dir.records() {
                    record("PhaseOne", Namespace::PhaseOne, tag, data);
                }
            }
        }
        Format::X3f => {
            for (id, (name, value, at)) in sigma::properties(bytes).into_iter().enumerate() {
                out.push(Tag {
                    directory: "PROP".to_owned(),
                    namespace: Namespace::X3f,
                    id: id as u32,
                    name: Some(name),
                    kind: 0,
                    count: value.len(),
                    value: Value::Ascii(value.into_bytes()),
                    offset: at,
                });
            }
        }
        _ => {}
    }
    out.truncate(MAX_TAGS);
    out
}

#[cfg(test)]
#[cfg(feature = "metadata")]
mod tests;
