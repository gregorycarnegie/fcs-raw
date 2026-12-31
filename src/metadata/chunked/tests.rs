//! What of a PNG or a JPEG XL is changed, and what is not.

use super::*;
use crate::Result;
use crate::metadata::xmp::{Property, ns};
use crate::metadata::{read, updated};
use googletest::prelude::*;

fn say(xmp: &mut Xmp) -> Result<()> {
    xmp.set(Property::text(ns::XMP, "Rating", "3"));
    Ok(())
}

fn png_of(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut put = |name, body| raster::chunk(&mut out, name, &[body]).unwrap();
    put(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
    chunks.iter().for_each(|(name, body)| put(name, body));
    put(
        b"IDAT",
        &[0x78, 1, 1, 2, 0, 0xFD, 0xFF, 0, 200, 0, 0xCA, 0, 0xC9],
    );
    put(b"IEND", &[]);
    out
}

fn names(png: &[u8]) -> Vec<String> {
    let each = raster::chunks(png).map(|(_, name, _)| String::from_utf8(name.to_vec()).unwrap());
    each.collect()
}

#[gtest]
fn a_png_keeps_its_other_chunks() {
    let file = png_of(&[
        (b"gAMA", &[0, 0, 0xB1, 0x8F]),
        (b"tEXt", b"Author\0Ada"),
        (b"prVt", b"1"),
    ]);
    let file = [&file[..], b"after"].concat();
    let new = updated(&file, say, Redact::default()).unwrap();
    expect_that!(
        names(&new),
        eq(&["IHDR", "iTXt", "gAMA", "tEXt", "prVt", "IDAT", "IEND"].map(String::from))
    );
    expect_true!(new.ends_with(b"after"));
    let xmp = read(&new).unwrap().xmp.unwrap();
    expect_that!(xmp.text(ns::XMP, "Rating"), some(eq("3")));
    // The one packet is changed the next time, not another added.
    let again = updated(&new, say, Redact::default()).unwrap();
    expect_true!(again == new);
    let clean = updated(&new, |_| Ok(()), Redact::ALL).unwrap();
    expect_that!(
        names(&clean),
        eq(&["IHDR", "iTXt", "gAMA", "IDAT", "IEND"].map(String::from))
    );
    expect_true!(clean.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    expect_that!(
        crate::decode(&clean).unwrap().data,
        eq(&crate::decode(&file).unwrap().data)
    );
}

#[gtest]
fn a_png_that_does_not_read_is_left_alone() {
    let file = png_of(&[]);
    expect_that!(
        updated(&file[..file.len() - 12], say, Redact::default()),
        err(anything())
    );
    // Packed, and not as it says.
    let body = [raster::PNG_XMP, &[1, 0, 0, 0, 9, 9]].concat();
    let file = png_of(&[(b"iTXt", &body)]);
    expect_that!(updated(&file, say, Redact::default()), err(anything()));
    expect_that!(updated(&file, say, Redact::ALL), ok(anything()));
}

fn parts(file: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    boxes(file).map(|(n, b)| (n, b.to_vec())).collect()
}

/// A JPEG XL of `middle` before its stream, whose picture nothing here looks at.
fn jxl_of(middle: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    boxed(&mut out, b"JXL ", &[b"\r\n\x87\n"]);
    boxed(&mut out, b"ftyp", &[b"jxl \0\0\0\0jxl "]);
    middle
        .iter()
        .for_each(|(name, held)| boxed(&mut out, name, &[held]));
    // To the end of the file.
    out.extend([0, 0, 0, 0]);
    out.extend(b"jxlc\xFF\x0Astream");
    out
}

#[gtest]
fn a_jpeg_xl_keeps_its_other_boxes() {
    let file = jxl_of(&[
        (b"jxll", &[10]),
        (b"jbrd", b"old"),
        (b"jhgm", b"map"),
        (b"mine", b"x"),
    ]);
    let new = updated(&file, say, Redact::default()).unwrap();
    let kinds = |file: &[u8]| -> Vec<String> {
        let all = parts(file).into_iter();
        all.map(|(n, _)| String::from_utf8(n.to_vec()).unwrap())
            .collect()
    };
    let is = ["JXL ", "ftyp", "jxll", "jhgm", "mine", "xml ", "jxlc"];
    expect_that!(kinds(&new), eq(&is.map(String::from)));
    expect_that!(parts(&new).last().unwrap().1, eq(b"\xFF\x0Astream"));
    let xmp = read(&new).unwrap().xmp.unwrap();
    expect_that!(xmp.text(ns::XMP, "Rating"), some(eq("3")));
    expect_true!(updated(&new, say, Redact::default()).unwrap() == new);
    // With nothing changed the JPEG can still be put together.
    let same = updated(&file, |_| Ok(()), Redact::default()).unwrap();
    expect_that!(parts(&same), eq(&parts(&file)));
    let clean = updated(&new, |_| Ok(()), Redact::ALL).unwrap();
    let is = ["JXL ", "ftyp", "jxll", "jhgm", "xml ", "jxlc"];
    expect_that!(kinds(&clean), eq(&is.map(String::from)));
}

#[gtest]
fn a_stream_alone_is_put_in_a_file() {
    let new = updated(b"\xFF\x0Astream", say, Redact::default()).unwrap();
    expect_true!(raster::is_jxl(&new));
    expect_that!(
        parts(&new).last().unwrap(),
        eq(&(*b"jxlc", b"\xFF\x0Astream".to_vec()))
    );
    expect_that!(read(&new).unwrap().xmp, some(anything()));
}

#[gtest]
fn compressed_metadata_is_refused_or_goes() {
    for inner in [&b"xml packed"[..], b"Exifpacked"] {
        let file = jxl_of(&[(b"brob", inner)]);
        expect_that!(updated(&file, say, Redact::default()), err(anything()));
        let clean = updated(&file, say, Redact::ALL).unwrap();
        expect_false!(parts(&clean).iter().any(|(n, _)| n == b"brob"));
    }
    // Of something else, it stays.
    let file = jxl_of(&[(b"brob", b"minepacked")]);
    let new = updated(&file, say, Redact::default()).unwrap();
    expect_true!(parts(&new).iter().any(|(n, _)| n == b"brob"));
    let short = &file[..20];
    expect_that!(updated(short, say, Redact::default()), err(anything()));
}

#[gtest]
fn a_jpeg_xls_credentials_go_when_asked() {
    use crate::metadata::revise::tests::manifest;
    use crate::metadata::{CredentialsChange, Update, credentials};
    let own = manifest(b"c2pa");
    let file = jxl_of(&[(b"jumb", &own[8..])]);
    expect_that!(credentials(&file), some(eq(&own)));
    expect_that!(updated(&file, say, Redact::default()), err(anything()));
    let update = Update {
        credentials: CredentialsChange::Remove,
        ..Default::default()
    };
    expect_that!(credentials(&update.apply(&file, say).unwrap()), none());
    // A box of the same name holds other things too.
    let other = manifest(b"mine");
    expect_that!(credentials(&jxl_of(&[(b"jumb", &other[8..])])), none());
}

/// A CR3 has them in a box known by a number, after what that is for and where more is.
#[gtest]
fn a_cr3s_credentials_are_found() {
    use crate::metadata::credentials;
    use crate::metadata::revise::tests::manifest;
    let own = manifest(b"c2pa");
    let of = |number: &[u8]| {
        let mut file = Vec::new();
        let held = [number, b"\0\0\0\0manifest\0\0\0\0\0\0\0\0\0", &own].concat();
        for (name, held) in [(b"ftyp", &b"crx \0\0\0\x01crx isom"[..]), (b"uuid", &held)] {
            file.extend((held.len() as u32 + 8).to_be_bytes());
            file.extend(name);
            file.extend(held);
        }
        file
    };
    let number = b"\xD8\xFE\xC3\xD6\x1B\x0E\x48\x3C\x92\x97\x58\x28\x87\x7E\xC4\x81";
    expect_that!(credentials(&of(number)), some(eq(&own)));
    expect_that!(credentials(&of(b"another number, ")), none());
}
