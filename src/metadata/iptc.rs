//! Legacy IPTC metadata (IIM): numbered records of bytes, as programs before XMP wrote them.

use super::editorial::{Editorial, Field, FieldValue, Kind};
use super::tags::latin;

/// More records than anyone writes; the rest are left out.
const MAX_RECORDS: usize = 1 << 16;
/// Photoshop's number for the block that holds them.
const IPTC_BLOCK: u16 = 0x0404;
/// Its number for the block with their digest, which is out of date once they change.
const DIGEST_BLOCK: u16 = 0x0425;
/// The mark of UTF-8 in the envelope record's character set.
const UTF8: &[u8] = b"\x1B%G";

/// One record of legacy IPTC metadata, as the file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IptcRecord {
    /// Which group of them it is in: 2 holds what editors show.
    pub record: u8,
    /// Its number there.
    pub dataset: u8,
    /// Its bytes: text, for most.
    pub value: Vec<u8>,
}

/// The records whose meaning a [`Field`] has too: the number of each, and the most bytes it can
/// be long, where a longer text was cut.
const FIELDS: [(u8, usize, Field); 19] = [
    (5, 64, Field::Title),
    (25, 64, Field::Keywords),
    (40, 256, Field::Instructions),
    (55, 16, Field::Created),
    (80, 32, Field::Creators),
    (85, 32, Field::CreatorTitle),
    (90, 32, Field::City),
    (92, 32, Field::Sublocation),
    (95, 32, Field::State),
    (100, 3, Field::CountryCode),
    (101, 64, Field::Country),
    (103, 32, Field::Job),
    (105, 256, Field::Headline),
    (110, 32, Field::Credit),
    (115, 32, Field::Source),
    (116, 128, Field::Rights),
    (120, 2000, Field::Caption),
    (122, 32, Field::CaptionWriter),
    (12, 236, Field::Subjects),
];
const TIME_CREATED: u8 = 60;

/// The most bytes `field` can be long as a record; `None` if there is none for it.
pub(super) fn room(field: Field) -> Option<usize> {
    FIELDS.iter().find(|f| f.2 == field).map(|f| f.1)
}

/// The records in `bytes`, up to the first that is damaged.
pub(super) fn read(bytes: &[u8]) -> Vec<IptcRecord> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let [0x1C, record, dataset, hi, lo, after @ ..] = rest
        && out.len() < MAX_RECORDS
    {
        let short = u16::from_be_bytes([*hi, *lo]);
        // The top bit says that the length is in as many bytes as the rest of it counts.
        let (len, after) = match short & 0x7FFF {
            n if short >> 15 == 0 => (usize::from(n), after),
            n @ 1..=4 => {
                let Some((len, after)) = after.split_at_checked(usize::from(n)) else {
                    break;
                };
                (len.iter().fold(0, |v, &b| v << 8 | usize::from(b)), after)
            }
            _ => break,
        };
        let Some((value, after)) = after.split_at_checked(len) else {
            break;
        };
        out.push(IptcRecord {
            record: *record,
            dataset: *dataset,
            value: value.to_vec(),
        });
        rest = after;
    }
    out
}

fn write(records: &[IptcRecord]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        out.extend([0x1C, r.record, r.dataset]);
        match u16::try_from(r.value.len()).ok().filter(|n| n >> 15 == 0) {
            Some(n) => out.extend(n.to_be_bytes()),
            None => {
                out.extend([0x80, 4]);
                out.extend((r.value.len() as u32).to_be_bytes());
            }
        }
        out.extend(&r.value);
    }
    out
}

/// The blocks of Photoshop's resources: each one's number, where its data are, and where it ends.
pub(super) fn blocks(bytes: &[u8]) -> Vec<(u16, std::ops::Range<usize>, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some([b'8', b'B', b'I', b'M', hi, lo, name]) = bytes.get(at..at + 7) {
        let start = at + 6 + (usize::from(*name) + 2) / 2 * 2;
        let Some(len) = crate::jpeg_file::be32(bytes, start) else {
            break;
        };
        let from = start + 4;
        if bytes.len() - from < len {
            break;
        }
        // Some writers leave the last one's filling out.
        let end = (from + len + len % 2).min(bytes.len());
        out.push((u16::from_be_bytes([*hi, *lo]), from..from + len, end));
        at = end;
    }
    out
}

/// The records in Photoshop's resources.
pub(super) fn in_blocks(bytes: &[u8]) -> Option<&[u8]> {
    let mut all = blocks(bytes).into_iter();
    let (_, data, _) = all.find(|b| b.0 == IPTC_BLOCK)?;
    bytes.get(data)
}

/// Photoshop's resources with `iptc` for the records in them, and without their digest.
pub(super) fn with_blocks(bytes: &[u8], iptc: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    for (id, _, end) in blocks(bytes) {
        if id != IPTC_BLOCK && id != DIGEST_BLOCK {
            out.extend(&bytes[at..end]);
            if end % 2 != 0 {
                out.push(0);
            }
        }
        at = end;
    }
    if !iptc.is_empty() {
        out.extend(b"8BIM");
        out.extend(IPTC_BLOCK.to_be_bytes());
        out.extend([0, 0]);
        out.extend((iptc.len() as u32).to_be_bytes());
        out.extend(iptc);
        if !iptc.len().is_multiple_of(2) {
            out.push(0);
        }
    }
    out
}

/// What `records` say.
pub(super) fn editorial(records: &[IptcRecord]) -> Editorial {
    let is_utf8 = |r: &IptcRecord| (r.record, r.dataset) == (1, 90) && r.value == UTF8;
    let marked = records.iter().any(is_utf8);
    let text = |r: &IptcRecord| {
        let text = match marked {
            true => String::from_utf8_lossy(&r.value).into_owned(),
            false => latin(&r.value),
        };
        let text = text.trim_matches(['\0', ' ', '\r', '\n']).to_owned();
        (!text.is_empty()).then_some(text)
    };
    let all = |dataset: u8| -> Vec<String> {
        let of = records
            .iter()
            .filter(|r| (r.record, r.dataset) == (2, dataset));
        of.filter_map(text).collect()
    };
    let mut out = Editorial::default();
    for (dataset, _, field) in FIELDS {
        let mut values = all(dataset);
        if values.is_empty() {
            continue;
        }
        if field == Field::Created {
            let time = all(TIME_CREATED);
            let Some(date) = moment(&values[0], time.first().map(String::as_str)) else {
                continue;
            };
            values[0] = date;
        }
        if field == Field::Subjects {
            // `IPTC:15000000:SPO::`: the number is the code.
            for v in &mut values {
                *v = v.split(':').nth(1).unwrap_or(v).to_owned();
            }
        }
        out.put(field, FieldValue::from_texts(field.kind(), values));
    }
    out
}

/// `20201231` and `235959+0100` as XMP writes a date.
fn moment(date: &str, time: Option<&str>) -> Option<String> {
    let digits = |s: &str, n: usize| s.len() >= n && s.bytes().take(n).all(|b| b.is_ascii_digit());
    if !digits(date, 8) || &date[..4] == "0000" {
        return None;
    }
    let mut out = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..8]);
    if let Some(time) = time.filter(|t| digits(t, 6)) {
        out += &format!("T{}:{}:{}", &time[..2], &time[2..4], &time[4..6]);
        if let Some((sign, zone)) = time[6..].split_at_checked(1)
            && (sign == "+" || sign == "-")
            && digits(zone, 4)
        {
            out += &format!("{sign}{}:{}", &zone[..2], &zone[2..4]);
        }
    }
    Some(out)
}

/// `records` as bytes, those that say what `editorial` does changed to say the same as it does.
pub(super) fn updated(records: &[IptcRecord], editorial: &Editorial) -> Vec<u8> {
    let old = self::editorial(records);
    let changed: Vec<_> = FIELDS
        .iter()
        .filter(|f| {
            let (old, new) = (old.get(f.2), editorial.get(f.2));
            old != new && !old.zip(new).is_some_and(|(o, n)| o.agrees(n, Some(f.1)))
        })
        .collect();
    if changed.is_empty() {
        return write(records);
    }
    // All of it is made UTF-8, which only the whole can be marked as.
    let marked = records
        .iter()
        .any(|r| (r.record, r.dataset) == (1, 90) && r.value == UTF8);
    let mut out: Vec<IptcRecord> = records
        .iter()
        .filter(|r| (r.record, r.dataset) != (1, 90))
        .filter(|r| {
            let own = changed.iter().any(|f| r.dataset == f.0);
            let time = r.dataset == TIME_CREATED && changed.iter().any(|f| f.2 == Field::Created);
            r.record != 2 || !(own || time)
        })
        .cloned()
        .map(|mut r| {
            // The application's texts, not its version nor pictures.
            if !marked && r.record == 2 && (3..200).contains(&r.dataset) {
                r.value = latin(&r.value).into_bytes();
            }
            r
        })
        .collect();
    let mut add = |dataset: u8, text: &str, room: usize| {
        let mut end = text.len().min(room);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        out.push(IptcRecord {
            record: 2,
            dataset,
            value: text.as_bytes()[..end].to_vec(),
        });
    };
    for (dataset, room, field) in changed {
        let Some(value) = editorial.get(*field) else {
            continue;
        };
        for text in value.texts() {
            match field {
                Field::Created => {
                    let digits: String = text.chars().filter(|c| !"-:T".contains(*c)).collect();
                    // Years and months alone have no way to be written.
                    if digits.len() >= 8 && digits.is_ascii() {
                        add(*dataset, &digits[..8], 8);
                    }
                }
                Field::Subjects => add(*dataset, &format!("IPTC:{text}:::"), *room),
                _ => add(*dataset, text, *room),
            }
            if field.kind() != Kind::List {
                break;
            }
        }
    }
    out.push(IptcRecord {
        record: 1,
        dataset: 90,
        value: UTF8.to_vec(),
    });
    out.sort_by_key(|r| (r.record, r.dataset));
    write(&out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;

    pub(crate) fn record(record: u8, dataset: u8, value: &[u8]) -> IptcRecord {
        IptcRecord {
            record,
            dataset,
            value: value.to_vec(),
        }
    }

    #[gtest]
    fn records_say_what_the_fields_do() {
        let long = "x".repeat(40_000);
        let records = [
            record(2, 0, &[0, 4]),
            record(2, 5, b"Caf\xE9"),
            record(2, 25, b"one"),
            record(2, 25, b"two"),
            record(2, 55, b"20201231"),
            record(2, 60, b"235959-0130"),
            record(2, 120, long.as_bytes()),
        ];
        let bytes = write(&records);
        expect_that!(read(&bytes), eq(&records.to_vec()));
        expect_that!(read(&bytes[..bytes.len() - 1]), len(eq(6)));
        let e = editorial(&records);
        expect_that!(e.text(Field::Title), some(eq("Café")));
        expect_that!(
            e.list(Field::Keywords),
            elements_are![eq(&"one"), eq(&"two")]
        );
        expect_that!(
            e.text(Field::Created),
            some(eq("2020-12-31T23:59:59-01:30"))
        );
    }

    #[gtest]
    fn a_change_leaves_the_other_records_and_blocks() {
        let records = [
            record(1, 5, b"\xE9"),
            record(2, 5, b"Caf\xE9"),
            record(2, 25, b"one"),
            record(2, 150, b"kept"),
        ];
        let mut e = editorial(&records);
        expect_that!(updated(&records, &e), eq(&write(&records)));
        e.set(Field::Caption, "Ж".repeat(1500));
        e.set(Field::Keywords, vec!["道".to_owned(), "b".to_owned()]);
        let bytes = updated(&records, &e);
        let back = read(&bytes);
        let after = editorial(&back);
        expect_that!(after.text(Field::Title), some(eq("Café")));
        expect_that!(
            after.list(Field::Keywords),
            elements_are![eq(&"道"), eq(&"b")]
        );
        // Cut to what there is room for, between two letters.
        expect_that!(
            after.text(Field::Caption).unwrap().chars().count(),
            eq(1000)
        );
        expect_that!(back, contains(eq(&record(2, 150, b"kept"))));
        expect_that!(back, contains(eq(&record(1, 5, b"\xE9"))));

        let other = b"8BIM\x03\xED\x03abc\0\0\0\x01z\0";
        let digest = b"8BIM\x04\x25\0\0\0\0\0\x02hh";
        let whole = with_blocks(&[&other[..], digest].concat(), &bytes);
        expect_that!(in_blocks(&whole), some(eq(bytes.as_slice())));
        expect_true!(whole.starts_with(other));
        expect_that!(blocks(&whole), len(eq(2)));
        expect_that!(with_blocks(&whole, &[]), eq(&other.to_vec()));
    }

    proptest! {
        #[test]
        fn any_bytes_are_read(bytes in proptest::collection::vec(prop_oneof![Just(0x1Cu8), Just(2), Just(0), Just(0x80), any::<u8>()], 0..80)) {
            let records = read(&bytes);
            editorial(&records);
            blocks(&bytes);
            let mut shop = b"8BIM\x04\x04\0\0".to_vec();
            shop.extend(&bytes);
            blocks(&shop);
        }
    }
}
