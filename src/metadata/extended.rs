//! XMP too long for one segment of a JPEG, split over several as part 3 of the XMP specification
//! says.

use super::xmp::{Property, Xmp, ns};
use crate::Result;
use crate::jpeg_file::{EXTENDED_XMP, XMP};
use std::cmp::Reverse;

/// What a segment holds beside its length.
pub(super) const ROOM: usize = 0xFFFF - 2;
/// In the main packet: the digest of what goes on in further segments.
pub(super) const NAMES_REST: &str = "HasExtendedXMP";

/// The APP1 segments of `xmp`: its packet's, and if that has no room, further ones with the
/// longest of its properties. `added` is more to put in the first, as it is written there.
pub(crate) fn segments(mut xmp: Xmp, added: &str) -> Result<Vec<Vec<u8>>> {
    let main = |xmp: &Xmp| -> Result<Vec<u8>> {
        const END: &str = "</rdf:RDF>";
        let packet = xmp.to_packet()?;
        Ok([
            XMP,
            packet.replacen(END, &format!("{added}{END}"), 1).as_bytes(),
        ]
        .concat())
    };
    xmp.remove(ns::XMP_NOTE, NAMES_REST);
    let whole = main(&xmp)?;
    if whole.len() <= ROOM {
        return Ok(vec![whole]);
    }
    let mut sizes = Vec::new();
    for (i, property) in xmp.properties.iter().enumerate() {
        let alone = Xmp {
            properties: vec![property.clone()],
        };
        sizes.push((alone.to_sidecar()?.len(), i));
    }
    sizes.sort_by_key(|&(size, i)| (Reverse(size), i));
    let mut goes = 1;
    loop {
        let moved = &sizes[..goes.min(sizes.len())];
        let (mut kept, mut rest) = (Xmp::default(), Xmp::default());
        for (i, property) in xmp.properties.iter().enumerate() {
            let to = match moved.iter().any(|m| m.1 == i) {
                true => &mut rest,
                false => &mut kept,
            };
            to.properties.push(property.clone());
        }
        let rest = rest.to_sidecar()?;
        let digest = md5(rest.as_bytes());
        let name: String = digest.iter().map(|b| format!("{b:02X}")).collect();
        kept.set(Property::text(ns::XMP_NOTE, NAMES_REST, &name));
        let first = main(&kept)?;
        if first.len() <= ROOM || goes >= sizes.len() {
            let mut out = vec![first];
            let whole = u32::try_from(rest.len()).map_err(|_| "XMP is too long for a JPEG")?;
            let mut at = 0;
            for part in rest.as_bytes().chunks(ROOM - EXTENDED_XMP.len() - 40) {
                let numbers = [whole, at].map(u32::to_be_bytes);
                out.push([EXTENDED_XMP, name.as_bytes(), numbers.as_flattened(), part].concat());
                at += part.len() as u32;
            }
            return Ok(out);
        }
        goes *= 2;
    }
}

/// RFC 1321's digest, which the specifications ask for as a name or to see a change, not for safety.
pub(super) fn md5(bytes: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [
        [7, 12, 17, 22],
        [5, 9, 14, 20],
        [4, 11, 16, 23],
        [6, 10, 15, 21],
    ];
    let mut state = [0x6745_2301_u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    padded.resize(padded.len().next_multiple_of(64), 0);
    if bytes.len() % 64 >= 56 {
        padded.resize(padded.len() + 64, 0);
    }
    let end = padded.len() - 8;
    padded[end..].copy_from_slice(&(bytes.len() as u64 * 8).to_le_bytes());
    for block in padded.as_chunks::<64>().0 {
        let words = block.as_chunks::<4>().0;
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (mix, word) = match i / 16 {
                0 => (b & c | !b & d, i),
                1 => (d & b | !d & c, 5 * i + 1),
                2 => (b ^ c ^ d, 3 * i + 5),
                _ => (c ^ (b | !d), 7 * i),
            };
            let sine = (f64::from(i as u32 + 1).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a
                .wrapping_add(mix)
                .wrapping_add(sine)
                .wrapping_add(u32::from_le_bytes(words[word % 16]));
            let turned = b.wrapping_add(sum.rotate_left(TURNS[i / 16][i % 4]));
            (a, b, c, d) = (d, turned, b, c);
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    out.copy_from_slice(state.map(u32::to_le_bytes).as_flattened());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg_file;
    use googletest::prelude::*;

    #[gtest]
    fn a_digest_is_the_standards() {
        let hex = |text: &str| -> String {
            let digest = md5(text.as_bytes());
            digest.iter().map(|b| format!("{b:02x}")).collect()
        };
        // RFC 1321, A.5.
        expect_that!(hex(""), eq("d41d8cd98f00b204e9800998ecf8427e"));
        expect_that!(hex("abc"), eq("900150983cd24fb0d6963f7d28e17f72"));
        let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        expect_that!(hex(letters), eq("d174ab98d277d9f5a5611c2c9f419d9f"));
        let digits = "1234567890".repeat(8);
        expect_that!(hex(&digits), eq("57edf4a22be3c955ac49da2e2107b67a"));
    }

    fn file(xmp: &Xmp) -> (Vec<Vec<u8>>, Vec<u8>) {
        let all = segments(xmp.clone(), "").unwrap();
        let mut jpeg = b"\xFF\xD8".to_vec();
        for s in &all {
            jpeg.extend(jpeg_file::tests::segment(0xE1, s));
        }
        jpeg.extend(b"\xFF\xDA\0\x02\x01\xFF\xD9");
        (all, jpeg)
    }

    #[gtest]
    fn what_has_no_room_goes_on_and_reads_back() {
        let text = |name: &str, n| Property::text(ns::DC, name, &"é".repeat(n));
        let properties = |all: &[(&str, usize)]| Xmp {
            properties: all.iter().map(|(name, n)| text(name, *n)).collect(),
        };
        let sorted = |mut xmp: Xmp| {
            xmp.properties.sort_by(|a, b| a.name.cmp(&b.name));
            xmp
        };
        for (sizes, count) in [
            (&[("source", 9)][..], 1),
            (&[("source", 90_000), ("type", 9)], 4),
            // Only together have they no room.
            (&[("a", 9000), ("b", 9000), ("c", 9000), ("d", 9000)], 2),
        ] {
            let xmp = properties(sizes);
            let (all, jpeg) = file(&xmp);
            expect_that!(all, len(eq(count)));
            expect_true!(all.iter().all(|s| s.len() <= ROOM));
            expect_that!(sorted(Xmp::of_jpeg(&jpeg).unwrap()), eq(&sorted(xmp)));
        }
    }
}
