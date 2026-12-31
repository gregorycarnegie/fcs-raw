//! Legacy IPTC metadata (IIM): numbered records of bytes, as programs before XMP wrote them.

use super::Moment;
use super::editorial::{Editorial, Field, FieldValue, Kind};
use super::extended::md5;
use super::iptc_places::{self, blocks};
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
    let places = iptc_places::records(bytes, MAX_RECORDS).into_iter();
    let record = |r: iptc_places::Record| IptcRecord {
        record: r.record,
        dataset: r.dataset,
        value: bytes[r.start..r.end].to_vec(),
    };
    places.map(record).collect()
}

pub(super) fn written(records: &[IptcRecord]) -> Vec<u8> {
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

/// The records in Photoshop's resources.
pub(super) fn in_blocks(bytes: &[u8]) -> Option<&[u8]> {
    let mut all = blocks(bytes).into_iter();
    let block = all.find(|b| b.id == IPTC_BLOCK)?;
    bytes.get(block.start..block.end)
}

/// Whether the digest in Photoshop's resources is that of `iptc`, the legacy records: if not, a
/// program that knows nothing of it has changed them since. `None` without one.
pub(super) fn agrees(bytes: &[u8], iptc: &[u8]) -> Option<bool> {
    let block = blocks(bytes).into_iter().find(|b| b.id == DIGEST_BLOCK)?;
    let own = bytes.get(block.start..block.end)?;
    // A TIFF's tag can be as long as whole words have it.
    let ended = iptc.iter().rposition(|&b| b != 0).map_or(0, |n| n + 1);
    let mut forms = (ended..=iptc.len()).rev().take(4);
    Some(forms.any(|n| own == md5(&iptc[..n])))
}

fn put(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend(b"8BIM");
    out.extend(id.to_be_bytes());
    out.extend([0, 0]);
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(data);
    if !data.len().is_multiple_of(2) {
        out.push(0);
    }
}

/// Photoshop's resources with the digest of `iptc`, records that are not among them, if they have
/// one.
pub(super) fn with_digest(bytes: &[u8], iptc: &[u8]) -> Vec<u8> {
    let has = |id| blocks(bytes).into_iter().any(|b| b.id == id);
    if has(IPTC_BLOCK) || !has(DIGEST_BLOCK) {
        return bytes.to_vec();
    }
    let mut out = with_blocks(bytes, &[]);
    if !iptc.is_empty() {
        put(&mut out, DIGEST_BLOCK, &md5(iptc));
    }
    out
}

/// Photoshop's resources with `iptc` for the records in them, and its digest.
pub(super) fn with_blocks(bytes: &[u8], iptc: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    for block in blocks(bytes) {
        if block.id != IPTC_BLOCK && block.id != DIGEST_BLOCK {
            out.extend(&bytes[at..block.next]);
            if block.next % 2 != 0 {
                out.push(0);
            }
        }
        at = block.next;
    }
    if !iptc.is_empty() {
        put(&mut out, IPTC_BLOCK, iptc);
        put(&mut out, DIGEST_BLOCK, &md5(iptc));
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

/// The time of `text`, a date as XMP has it, as `235959+0100`; `None` without one or its offset.
fn clock(text: &str) -> Option<String> {
    let moment: Moment = text.parse().ok()?;
    let sign = if moment.offset? < 0 { '-' } else { '+' };
    let zone = moment.offset?.unsigned_abs();
    let time = moment.local.split_once('T')?.1.replace(':', "");
    Some(format!("{time}{sign}{:02}{:02}", zone / 60, zone % 60))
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
        return written(records);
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
                        // A time of theirs has an offset from UTC.
                        if let Some(time) = clock(text) {
                            add(TIME_CREATED, &time, 11);
                        }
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
    written(&out)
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
        let bytes = written(&records);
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
        expect_that!(updated(&records, &e), eq(&written(&records)));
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
        // The digest is theirs now.
        expect_that!(blocks(&whole), len(eq(3)));
        expect_that!(agrees(&whole, &bytes), some(eq(true)));
        expect_that!(agrees(&whole, &bytes[1..]), some(eq(false)));
        expect_that!(agrees(other, &bytes), none());
        // A TIFF has the records in a tag of their own, and the digest here.
        let apart = [&other[..], digest].concat();
        expect_that!(agrees(&with_digest(&apart, &bytes), &bytes), some(eq(true)));
        expect_that!(
            agrees(
                &with_digest(&apart, &bytes),
                &[&bytes[..], &[0; 3]].concat()
            ),
            some(eq(true))
        );
        expect_that!(with_digest(&apart, &[]), eq(&other.to_vec()));
        expect_that!(with_digest(other, &bytes), eq(&other.to_vec()));
        expect_that!(with_blocks(&whole, &[]), eq(&other.to_vec()));
    }

    /// Every field's own record, back and forth, as long as there is room for it.
    #[gtest]
    fn each_field_has_its_record() {
        for (dataset, room, field) in FIELDS {
            expect_that!(super::room(field), some(eq(room)));
            let mut e = Editorial::default();
            let (said, is) = match field {
                Field::Created => ("2020-12-31T01:02:03", "2020-12-31"),
                Field::Subjects => ("15000000", "15000000"),
                _ => ("ab", "ab"),
            };
            e.set(field, said);
            // An unmarked record beside it is Latin-1 no more.
            let bytes = updated(&[record(2, 4, b"\xE9"), record(2, 220, b"\xE9")], &e);
            let back = read(&bytes);
            expect_that!(back, contains(eq(&record(2, 4, "é".as_bytes()))));
            expect_that!(back, contains(eq(&record(2, 220, b"\xE9"))));
            expect_that!(
                back.iter()
                    .filter(|r| (r.record, r.dataset) == (2, dataset))
                    .count(),
                eq(1)
            );
            let after = editorial(&back);
            let texts = after.get(field).map(|v| v.texts());
            expect_that!(texts, some(eq(&vec![is])), "{field:?}");
        }
        expect_that!(super::room(Field::Label), none());
    }

    /// A date with its time and zone as far as each reads.
    #[gtest]
    fn a_moment_is_told_as_far_as_it_reads() {
        let of = |date, time| moment(date, time);
        expect_that!(of("20201231", None).as_deref(), some(eq("2020-12-31")));
        for bad in ["2020123", "2020123x", "00000101"] {
            expect_that!(of(bad, None), none());
        }
        for (time, is) in [
            ("235959", "T23:59:59"),
            ("23595", ""),
            ("23595x", ""),
            ("235959+0130", "T23:59:59+01:30"),
            ("235959-0130", "T23:59:59-01:30"),
            ("235959 0130", "T23:59:59"),
            ("235959+013", "T23:59:59"),
            ("235959+01x0", "T23:59:59"),
        ] {
            let whole = format!("2020-12-31{is}");
            expect_that!(of("20201231", Some(time)), some(eq(&whole)), "{time}");
        }
    }

    /// The date and its time go together; the same numbers of another group are others.
    #[gtest]
    fn a_changed_date_loses_the_old_time() {
        let old = [
            record(1, 60, b"kept"),
            record(2, 55, b"20201231"),
            record(2, 60, b"235959"),
            record(2, 25, b"key"),
        ];
        let numbers = |e: &Editorial| -> Vec<_> {
            let new = read(&updated(&old, e)).into_iter();
            new.map(|r| (r.record, r.dataset)).collect()
        };
        let mut e = editorial(&old);
        e.set(Field::Created, "2021");
        expect_that!(numbers(&e), eq(&vec![(1, 60), (1, 90), (2, 25)]));
        e.set(Field::Created, "2021-02-03");
        expect_that!(numbers(&e), eq(&vec![(1, 60), (1, 90), (2, 25), (2, 55)]));
        e.set(Field::Created, "2021-02-03T04:05:06.7-01:30");
        let new = read(&updated(&old, &e));
        expect_that!(new, contains(eq(&record(2, 60, b"040506-0130"))));
        let mut e = editorial(&old);
        e.remove(Field::Keywords);
        expect_that!(numbers(&e), eq(&vec![(1, 60), (1, 90), (2, 55), (2, 60)]));
    }

    /// Only the envelope's mark says UTF-8, and says it of all.
    #[gtest]
    fn the_character_set_is_the_envelopes() {
        let title = |mark: IptcRecord| {
            let of = editorial(&[mark, record(2, 5, b"\xC3")]);
            of.text(Field::Title).unwrap().to_owned()
        };
        expect_that!(title(record(1, 90, UTF8)), eq("\u{FFFD}"));
        for other in [
            record(1, 90, b"\x1B%/"),
            record(2, 90, UTF8),
            record(1, 91, UTF8),
        ] {
            expect_that!(title(other), eq("Ã"));
        }
        // What is marked is not turned into UTF-8 once more.
        let old = [record(1, 90, UTF8), record(2, 4, "é".as_bytes())];
        let mut e = editorial(&old);
        e.set(Field::Title, "x");
        let new = read(&updated(&old, &e));
        expect_that!(new, contains(eq(&record(2, 4, "é".as_bytes()))));
        expect_that!(new, len(eq(3)));
    }

    /// Lengths of more bytes than two, and blocks up to one that is cut.
    #[gtest]
    fn long_records_and_cut_blocks() {
        let head = [0x1C, 2, 120, 0x80, 2, 1, 1];
        let whole = [&head[..], &[b'a'; 257]].concat();
        expect_that!(
            read(&whole),
            elements_are![eq(&record(2, 120, &[b'a'; 257]))]
        );
        let one = b"8BIM\x04\x04\0\0\0\0\0\x03abc";
        expect_that!(in_blocks(one), some(eq(b"abc")));
        expect_that!(in_blocks(&one[..one.len() - 1]), none());
        // Filled up, so that a next one is found.
        let two = with_blocks(&with_blocks(&[], b"abc"), b"");
        expect_that!(two, is_empty());
        let odd = with_blocks(b"8BIM\x03\xED\0\0\0\0\0\x01z", b"abc");
        // The digest's own block is of 28 bytes.
        expect_that!(blocks(&odd), len(eq(3)));
        expect_that!(odd.len() % 2, eq(0));
        expect_that!(with_blocks(&[], b"abcd").len(), eq(16 + 28));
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

    /// What is written is marked as UTF-8, so what was not in it must become so, once.
    #[gtest]
    fn a_change_makes_the_other_records_utf_8() {
        let mut new = Editorial::default();
        new.set(Field::Subjects, vec!["01000000".to_owned()]);
        let latin = [record(2, 122, b"Jos\xE9")];
        let marked = [record(1, 90, UTF8), record(2, 122, "Jos\u{e9}".as_bytes())];
        for old in [&latin[..], &marked] {
            new.set(Field::CaptionWriter, "Jos\u{e9}");
            let out = read(&updated(old, &new));
            let value = |dataset| {
                let found = out.iter().find(|r| (r.record, r.dataset) == (2, dataset));
                found.map(|r| r.value.clone())
            };
            expect_that!(value(122), some(eq("Jos\u{e9}".as_bytes())));
            expect_that!(value(12), some(eq(b"IPTC:01000000:::")));
        }
    }

    /// Only the envelope's own mark leaves other texts as they are; a cut never halves a letter.
    #[gtest]
    fn a_change_turns_unmarked_texts_into_utf_8() {
        for (mark, marked) in [
            (record(1, 90, UTF8), true),
            (record(1, 90, b"\x1B%/"), false),
            (record(1, 91, UTF8), false),
            (record(2, 90, UTF8), false),
        ] {
            let old = [mark.clone(), record(2, 4, b"\xE9")];
            let mut e = editorial(&old);
            e.set(Field::Title, "x");
            let new = read(&updated(&old, &e));
            let text = if marked {
                &b"\xE9"[..]
            } else {
                "é".as_bytes()
            };
            expect_that!(new, contains(eq(&record(2, 4, text))), "{mark:?}");
        }
        let mut e = Editorial::default();
        e.set(Field::Caption, "道".repeat(1000));
        let new = read(&updated(&[], &e));
        let text = "道".repeat(666);
        expect_that!(new, contains(eq(&record(2, 120, text.as_bytes()))));
    }
}
