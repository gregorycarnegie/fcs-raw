//! TIFF files made from nothing: EXIF blocks, finished pictures and DNGs, all little-endian.

use crate::metadata::Value;
use crate::{Error, Result};
use std::collections::BTreeMap;

/// What a tag holds.
pub(crate) enum Held<'a> {
    Values(Value),
    /// Directories of its own, whose places it gives.
    Directories(Vec<Directory<'a>>),
    /// Strips or tiles, whose places it gives. Another tag must have their lengths.
    Data(Vec<&'a [u8]>),
}

/// A directory to write: a TIFF wants its tags in the order of their numbers.
#[derive(Default)]
pub(crate) struct Directory<'a>(pub BTreeMap<u16, Held<'a>>);

impl<'a> Directory<'a> {
    pub fn set(&mut self, tag: u16, value: Value) {
        self.0.insert(tag, Held::Values(value));
    }

    pub fn short(&mut self, tag: u16, values: &[u16]) {
        self.set(tag, Value::Short(values.to_vec()));
    }

    pub fn long(&mut self, tag: u16, values: &[usize]) -> Result<()> {
        let values: Result<Vec<u32>> = values.iter().map(|&v| offset(v)).collect();
        self.set(tag, Value::Long(values?));
        Ok(())
    }

    /// Text, with the zero that ends it.
    pub fn text(&mut self, tag: u16, text: &str) {
        self.set(tag, Value::Ascii([text.as_bytes(), &[0]].concat()));
    }

    /// Puts `parts` in the file, their places in `places` and lengths in `lengths`.
    pub fn data(&mut self, places: u16, lengths: u16, parts: Vec<&'a [u8]>) -> Result<()> {
        let sizes: Vec<usize> = parts.iter().map(|p| p.len()).collect();
        self.long(lengths, &sizes)?;
        self.0.insert(places, Held::Data(parts));
        Ok(())
    }

    pub fn directory(&mut self, tag: u16, directory: Directory<'a>) {
        self.0.insert(tag, Held::Directories(vec![directory]));
    }
}

fn offset(at: usize) -> Result<u32> {
    u32::try_from(at)
        .map_err(|_| Error::TooLarge("file would grow past the 4 GiB a TIFF can hold".into()))
}

/// `v` as a fraction, exact for any `f32` from 1/128 up to the 2^31 it is held to. NaN is 0.
fn ratio(v: f32) -> (i32, i32) {
    let v = f64::from(v).clamp(-2_147_483_647.0, 2_147_483_647.0);
    let mut below = 1 << 30;
    while below > 1 && (v * f64::from(below)).abs() > 2_147_483_647.0 {
        below /= 2;
    }
    let mut above = (v * f64::from(below)).round() as i32;
    while above % 2 == 0 && below > 1 {
        (above, below) = (above / 2, below / 2);
    }
    (above, below)
}

/// `values` as SRATIONAL.
pub(crate) fn signed(values: &[f32]) -> Value {
    Value::SignedRational(values.iter().map(|&v| ratio(v)).collect())
}

/// `values` as RATIONAL, which has nothing below 0.
pub(crate) fn unsigned(values: &[f32]) -> Result<Value> {
    if !values.iter().all(|v| *v >= 0.0) {
        return Err(Error::Unsupported(
            "a DNG cannot hold a level below 0".into(),
        ));
    }
    let parts = values.iter().map(|&v| ratio(v));
    Ok(Value::Rational(
        parts.map(|(n, d)| (n as u32, d as u32)).collect(),
    ))
}

/// Type number, count and little-endian bytes of `value`.
fn encoded(value: &Value) -> (u16, usize, Vec<u8>) {
    fn all<T: Copy, const N: usize>(v: &[T], bytes: impl Fn(T) -> [u8; N]) -> Vec<u8> {
        v.iter().flat_map(|&v| bytes(v)).collect()
    }
    match value {
        Value::Byte(v) => (1, v.len(), v.clone()),
        // Some cameras leave out the NUL that text ends with.
        Value::Ascii(v) => {
            let end: &[u8] = if v.ends_with(&[0]) { &[] } else { &[0] };
            let text = [v, end].concat();
            (2, text.len(), text)
        }
        Value::Short(v) => (3, v.len(), all(v, u16::to_le_bytes)),
        Value::Long(v) => (4, v.len(), all(v, u32::to_le_bytes)),
        Value::Rational(v) => {
            let parts: Vec<u32> = v.iter().flat_map(|&(n, d)| [n, d]).collect();
            (5, v.len(), all(&parts, u32::to_le_bytes))
        }
        Value::SignedByte(v) => (6, v.len(), all(v, i8::to_le_bytes)),
        Value::Undefined(v) => (7, v.len(), v.clone()),
        Value::SignedShort(v) => (8, v.len(), all(v, i16::to_le_bytes)),
        Value::SignedLong(v) => (9, v.len(), all(v, i32::to_le_bytes)),
        Value::SignedRational(v) => {
            let parts: Vec<i32> = v.iter().flat_map(|&(n, d)| [n, d]).collect();
            (10, v.len(), all(&parts, i32::to_le_bytes))
        }
        Value::Float(v) => (11, v.len(), all(v, f32::to_le_bytes)),
        Value::Double(v) => (12, v.len(), all(v, f64::to_le_bytes)),
        Value::Unread => (7, 0, Vec::new()),
    }
}

/// Adds `data` at an even place, as TIFF asks; where that is.
fn append(out: &mut Vec<u8>, data: &[u8]) -> Result<u32> {
    if !out.len().is_multiple_of(2) {
        out.push(0);
    }
    let at = offset(out.len())?;
    out.extend(data);
    Ok(at)
}

/// Adds `directory` and all it holds; where it is, and where to say which comes next.
fn add(out: &mut Vec<u8>, directory: &Directory) -> Result<(u32, usize)> {
    // A tag without values has no meaning.
    let tags: Vec<_> = (directory.0.iter())
        .filter(|(_, held)| !matches!(held, Held::Values(v) if v.len() == 0))
        .collect();
    let count = u16::try_from(tags.len()).map_err(|_| "TIFF directory has too many tags")?;
    let table = vec![0; 2 + tags.len() * 12 + 4];
    let at = append(out, &table)?;
    let start = at as usize;
    out[start..start + 2].copy_from_slice(&count.to_le_bytes());
    for (i, (tag, held)) in tags.into_iter().enumerate() {
        let places;
        let value = match held {
            Held::Values(value) => value,
            Held::Directories(all) => {
                let all: Result<Vec<u32>> = all.iter().map(|d| Ok(add(out, d)?.0)).collect();
                places = Value::Long(all?);
                &places
            }
            Held::Data(all) => {
                let all: Result<Vec<u32>> = all.iter().map(|d| append(out, d)).collect();
                places = Value::Long(all?);
                &places
            }
        };
        let (kind, count, bytes) = encoded(value);
        let mut field = [0; 4];
        match field.get_mut(..bytes.len()) {
            Some(field) => field.copy_from_slice(&bytes),
            None => field = append(out, &bytes)?.to_le_bytes(),
        }
        let entry = [
            &tag.to_le_bytes()[..],
            &kind.to_le_bytes(),
            &offset(count)?.to_le_bytes(),
            &field,
        ];
        let e = start + 2 + i * 12;
        out[e..e + 12].copy_from_slice(&entry.concat());
    }
    Ok((at, start + table.len() - 4))
}

/// The file whose directories are `chain`, one after the other.
pub(crate) fn file(chain: &[Directory]) -> Result<Vec<u8>> {
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let mut link = 4;
    for directory in chain {
        let (at, next) = add(&mut out, directory)?;
        out[link..link + 4].copy_from_slice(&at.to_le_bytes());
        link = next;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiff::Tiff;
    use googletest::prelude::*;

    #[googletest::test]
    fn fractions_are_exact() {
        for v in [0.0, 1.0, 512.25, -0.75, 0.012_345_678, 65535.0, 1.2e9, -3.3] {
            let (n, d) = ratio(v);
            expect_eq!((f64::from(n) / f64::from(d)) as f32, v);
        }
        expect_eq!(ratio(512.25), (2049, 4));
        expect_eq!(ratio(f32::NAN), (0, 1));
        expect_true!(unsigned(&[-1.0]).is_err() && unsigned(&[f32::NAN]).is_err());
    }

    #[googletest::test]
    fn a_written_file_reads_back() {
        let mut inner = Directory::default();
        inner.set(0x829A, Value::Rational(vec![(1, 250)]));
        let mut first = Directory::default();
        first.text(0x010F, "Maker of cameras");
        first.short(0x0102, &[16, 16, 16]);
        first.set(0x0132, Value::Unread);
        first.directory(0x8769, inner);
        first.data(0x0111, 0x0117, vec![b"odd", b"even"]).unwrap();
        let mut second = Directory::default();
        second.short(0x0100, &[7]);
        let bytes = file(&[first, second]).unwrap();

        let tiff = Tiff::new(&bytes).unwrap();
        let ifd = tiff.ifd(tiff.first_ifd).unwrap();
        expect_eq!(ifd.entries().len(), 5);
        expect_eq!(tiff.need(&ifd, 0x0102).unwrap(), vec![16.0; 3]);
        let places = tiff.need(&ifd, 0x0111).unwrap();
        expect_eq!(&bytes[places[0] as usize..][..3], b"odd");
        expect_eq!(&bytes[places[1] as usize..][..4], b"even");
        let inner = tiff.uint(&ifd, 0x8769).unwrap() as usize;
        expect_true!(tiff.ifd(inner).unwrap().has(0x829A));
        let next = tiff.next_ifd(tiff.first_ifd).unwrap();
        expect_eq!(tiff.uint(&tiff.ifd(next).unwrap(), 0x0100).unwrap(), 7);
        expect_eq!(tiff.next_ifd(next).filter(|&n| n != 0), None);
    }

    #[gtest]
    fn values_start_at_even_places() {
        for (mut out, place) in [(vec![1u8, 2, 3], 4), (vec![1, 2], 2)] {
            expect_that!(append(&mut out, b"ab"), ok(eq(place)));
            expect_true!(out.ends_with(b"ab"));
            expect_that!(out.len(), eq(place as usize + 2));
        }
    }
}
