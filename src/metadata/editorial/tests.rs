//! What each field is, when two agree, and the programs' other ways to say it.

use super::*;
use googletest::prelude::*;
use rstest::rstest;

fn alternatives(all: &[(&str, &str)]) -> FieldValue {
    let all = all.iter().map(|(l, t)| ((*l).to_owned(), (*t).to_owned()));
    FieldValue::Alternatives(all.collect())
}

fn list(all: &[&str]) -> FieldValue {
    FieldValue::List(all.iter().map(|t| (*t).to_owned()).collect())
}

fn city(name: &str) -> Place {
    Place {
        city: name.into(),
        ..Place::default()
    }
}

#[gtest]
fn a_blank_says_nothing() {
    let blank = [
        " \n".into(),
        list(&["", " "]),
        alternatives(&[("de", " ")]),
        FieldValue::Places(vec![Place::default()]),
        FieldValue::Point(91.0, 0.0),
        FieldValue::Point(0.0, 181.0),
        FieldValue::Point(f64::NAN, 0.0),
    ];
    let mut e = Editorial::default();
    expect_true!(e.is_empty());
    for value in blank {
        expect_true!(value.is_blank(), "{value:?}");
        e.put(Field::Caption, value);
    }
    expect_true!(e.is_empty());
    for value in [
        FieldValue::Number(0),
        "a".into(),
        list(&["", "a"]),
        alternatives(&[("x", ""), ("y", "a")]),
        FieldValue::Places(vec![Place::default(), city("Rome")]),
        FieldValue::Point(-90.0, 180.0),
    ] {
        expect_false!(value.is_blank(), "{value:?}");
    }
    e.set(Field::Rating, 0);
    expect_false!(e.is_empty());
}

#[rstest]
#[case(FieldValue::Point(1.0, 2.0), FieldValue::Point(1.00001, 2.00001), true)]
#[case(FieldValue::Point(1.0, 2.0), FieldValue::Point(1.0001, 2.0), false)]
#[case(FieldValue::Point(1.0, 2.0), FieldValue::Point(1.0, 2.0001), false)]
#[case(FieldValue::Point(2e-5, 0.0), FieldValue::Point(0.0, 0.0), false)]
#[case(FieldValue::Point(0.0, 2e-5), FieldValue::Point(0.0, 0.0), false)]
#[case(list(&["a", "b"]), list(&["b", "a"]), true)]
#[case(list(&["a", "b"]), list(&["a"]), false)]
#[case(list(&["a"]), list(&["a", "b"]), false)]
#[case(alternatives(&[("de", "x"), (DEFAULT, "a")]), alternatives(&[(DEFAULT, "a")]), true)]
#[case(alternatives(&[(DEFAULT, "a")]), alternatives(&[("de", "x"), (DEFAULT, "a")]), true)]
#[case(alternatives(&[(DEFAULT, "a"), ("de", "x")]), alternatives(&[(DEFAULT, "a"), ("de", "y")]), false)]
#[case(alternatives(&[(DEFAULT, "a")]), alternatives(&[(DEFAULT, "b")]), false)]
#[case(FieldValue::Number(1), FieldValue::Number(1), true)]
fn values_agree(#[case] a: FieldValue, #[case] b: FieldValue, #[case] same: bool) {
    assert_eq!(a.agrees(&b, None), same);
}

/// A text agrees with what was cut of it, but not with just any beginning.
#[gtest]
fn a_cut_text_agrees() {
    let agrees = |a: &str, b: &str, room| FieldValue::from(a).agrees(&b.into(), room);
    expect_true!(agrees("abcdefghij", "abcdefgh", Some(8)));
    expect_true!(agrees("abcdefgh", "abcdefghij", Some(8)));
    // The last letter had no room, of up to four bytes.
    expect_true!(agrees("abcdefghij", "abcde", Some(8)));
    expect_false!(agrees("abcdefghij", "abcd", Some(8)));
    expect_false!(agrees("abcdefghij", "abcdefgx", Some(8)));
    expect_false!(agrees("abcdefghij", "abcdefgh", None));
}

/// Each program's way to pick and reject, read and written.
#[gtest]
fn picks_are_read_and_written() {
    let xmp = |all: &[(&str, &str, &str)]| {
        let mut xmp = Xmp::default();
        for (space, name, value) in all {
            xmp.set(Property::text(space, name, value));
        }
        xmp
    };
    let of = |all: &[(&str, &str, &str)]| {
        let e = Editorial::from_xmp(&xmp(all));
        (e.number(Field::Rating), e.number(Field::Pick))
    };
    let (rating, pick, label) = (ns::XMP, ns::XMP_DM, ns::DIGIKAM);
    expect_that!(of(&[(rating, "Rating", "-1")]), eq((None, Some(-1))));
    expect_that!(of(&[(rating, "Rating", "0")]), eq((Some(0), None)));
    expect_that!(of(&[(rating, "Rating", "5")]), eq((Some(5), None)));
    expect_that!(of(&[(rating, "Rating", "6")]), eq((None, None)));
    expect_that!(of(&[(rating, "Rating", "-2")]), eq((None, None)));
    for (said, is) in [("-1", Some(-1)), ("1", Some(1)), ("2", None), ("-2", None)] {
        expect_that!(of(&[(pick, "pick", said)]).1, eq(is));
    }
    let digikam = [
        ("0", Some(0)),
        ("1", Some(-1)),
        ("2", Some(0)),
        ("3", Some(1)),
        ("4", None),
    ];
    for (said, is) in digikam {
        expect_that!(of(&[(label, "PickLabel", said)]).1, eq(is));
    }
    for (new, said) in [(-1, "1"), (0, "0"), (1, "3")] {
        let mut old = xmp(&[(label, "PickLabel", if new == 0 { "3" } else { "0" })]);
        let mut e = Editorial::from_xmp(&old);
        e.set(Field::Pick, new);
        e.write_to(&mut old).unwrap();
        expect_that!(old.text(label, "PickLabel"), some(eq(said)));
    }
    // A rejected photo has no stars to take out.
    let mut old = xmp(&[(rating, "Rating", "-1"), (rating, "Label", "Red")]);
    let mut e = Editorial::from_xmp(&old);
    e.remove(Field::Label);
    e.write_to(&mut old).unwrap();
    expect_that!(old.text(rating, "Rating"), some(eq("-1")));
    let mut old = xmp(&[(rating, "Rating", "3")]);
    Editorial::default().write_to(&mut old).unwrap();
    expect_that!(old.properties, is_empty());
}

/// Other programs' properties stand in for a field, until it has its own.
#[gtest]
fn what_stands_in_for_a_field() {
    let mut xmp = Xmp::default();
    xmp.set(Property::text(ns::EXIF, "DateTimeOriginal", "2020-01-02"));
    let mut tags = Property::text(ns::DIGIKAM, "TagsList", "");
    tags.value = XmpValue::Array(ArrayKind::Seq, vec![Property::item("a/b")]);
    xmp.set(tags);
    let e = Editorial::from_xmp(&xmp);
    expect_that!(e.text(Field::Created), some(eq("2020-01-02")));
    expect_that!(e.list(Field::Hierarchies), elements_are![eq(&"a|b")]);
    // Its own counts first.
    let mut both = xmp.clone();
    both.set(Property::text(ns::PHOTOSHOP, "DateCreated", "1999-01-01"));
    let mut own = Editorial::from_xmp(&both);
    expect_that!(own.text(Field::Created), some(eq("1999-01-01")));
    // Changed, the camera's own time stays; taken out where only that said it, it goes.
    let mut new = xmp.clone();
    let mut e = Editorial::from_xmp(&xmp);
    e.set(Field::Created, "1999-01-01");
    e.set(Field::Hierarchies, list(&["c|d"]));
    e.write_to(&mut new).unwrap();
    expect_that!(
        new.text(ns::EXIF, "DateTimeOriginal"),
        some(eq("2020-01-02"))
    );
    expect_that!(new.get(ns::DIGIKAM, "TagsList"), none());
    own.remove(Field::Created);
    own.write_to(&mut both).unwrap();
    expect_that!(
        both.text(ns::EXIF, "DateTimeOriginal"),
        some(eq("2020-01-02"))
    );
    expect_that!(both.text(ns::PHOTOSHOP, "DateCreated"), none());
    Editorial::default().write_to(&mut xmp).unwrap();
    expect_that!(xmp.properties, is_empty());
}

/// The kinds of list, whose text is for whom, and what this crate has no name for in a place.
#[gtest]
fn properties_are_written_as_the_standard_has_them() {
    let mut xmp = Xmp::default();
    let other = Property::text("urn:mine", "City", "kept");
    let old = vec![other.clone(), Property::text(ns::IPTC_EXT, "City", "old")];
    let item = Property::new(ns::RDF, "li", XmpValue::Struct(old));
    let shown = XmpValue::Array(ArrayKind::Bag, vec![item]);
    xmp.set(Property::new(ns::IPTC_EXT, "LocationShown", shown));
    let mut e = Editorial::from_xmp(&xmp);
    let mut place = city("Rome");
    place.name = "Forum".into();
    e.set(Field::Shown, FieldValue::Places(vec![place]));
    e.set(Field::Creators, list(&["Ann"]));
    e.set(Field::Keywords, list(&["dog"]));
    e.set(Field::Title, alternatives(&[("de", "x"), (DEFAULT, "y")]));
    e.set(Field::Position, FieldValue::Point(0.0, 0.0));
    e.write_to(&mut xmp).unwrap();
    let kind = |space, name| match &xmp.get(space, name).unwrap().value {
        XmpValue::Array(kind, _) => *kind,
        other => panic!("{other:?}"),
    };
    expect_that!(kind(ns::DC, "creator"), eq(ArrayKind::Seq));
    expect_that!(kind(ns::DC, "subject"), eq(ArrayKind::Bag));
    expect_that!(kind(ns::DC, "title"), eq(ArrayKind::Alt));
    let title = xmp.get(ns::DC, "title").unwrap().items();
    expect_that!(title[0].language(), some(eq(DEFAULT)));
    expect_that!(xmp.text(ns::EXIF, "GPSLatitude"), some(eq("0,0.000000N")));
    expect_that!(xmp.text(ns::EXIF, "GPSLongitude"), some(eq("0,0.000000E")));
    let place = &xmp.get(ns::IPTC_EXT, "LocationShown").unwrap().items()[0];
    expect_that!(place.field("urn:mine", "City"), some(eq(&other)));
    let of = |name| place.field(ns::IPTC_EXT, name).unwrap();
    expect_that!(of("City").as_text(), some(eq("Rome")));
    expect_true!(matches!(&of("City").value, XmpValue::Text(_)));
    expect_true!(matches!(
        &of("LocationName").value,
        XmpValue::Array(ArrayKind::Alt, _)
    ));
    let XmpValue::Struct(fields) = &place.value else {
        panic!("{place:?}");
    };
    expect_that!(fields, len(eq(3)));
}

/// No stars are no word against anyone's; and only legacy records were cut.
#[gtest]
fn sources_are_weighed() {
    let of = |field, value: FieldValue| {
        let mut e = Editorial::default();
        e.set(field, value);
        e
    };
    let (a, b) = (of(Field::Rating, 0.into()), of(Field::Rating, 3.into()));
    let (all, conflicts) = reconciled(&[(Origin::Xmp, &a), (Origin::Exif, &b)]);
    expect_that!(all.number(Field::Rating), some(eq(0)));
    expect_that!(conflicts, len(eq(1)));
    let (_, conflicts) = reconciled(&[(Origin::Xmp, &b), (Origin::Exif, &a)]);
    expect_that!(conflicts, is_empty());
    // In XMP a shorter text is another one.
    let (long, short) = ("a".repeat(200), "a".repeat(128));
    let (long, short) = (
        of(Field::Rights, long.into()),
        of(Field::Rights, short.into()),
    );
    let (_, conflicts) = reconciled(&[(Origin::Xmp, &short), (Origin::Exif, &long)]);
    expect_that!(conflicts, len(eq(1)));
    let (all, conflicts) = reconciled(&[(Origin::Iptc, &short), (Origin::Exif, &long)]);
    expect_that!(conflicts, is_empty());
    expect_that!(all.text(Field::Rights).unwrap().len(), eq(200));
    // Not to be shorter than a text was when it was cut: 128 bytes, for this field.
    let begin = of(Field::Rights, "aaaa".into());
    let (_, conflicts) = reconciled(&[(Origin::Iptc, &begin), (Origin::Exif, &long)]);
    expect_that!(conflicts, len(eq(1)));
}

#[rstest]
#[case("-1,0N")]
#[case("1,-1N")]
#[case("infN")]
#[case("NaNN")]
fn a_coordinate_has_no_sign_of_its_own(#[case] text: &str) {
    assert_eq!(degrees(text, ['N', 'S']), None);
}

/// Of two as long that agree, the one before the other counts.
#[gtest]
fn the_first_of_two_as_long_counts() {
    let of = |text: &str| {
        let mut e = Editorial::default();
        e.set(Field::Created, text);
        e
    };
    let (a, b) = (of("2020-12-31T10:00:00.25"), of("2020-12-31T10:00:00.75"));
    let (all, conflicts) = reconciled(&[(Origin::Iptc, &a), (Origin::Exif, &b)]);
    expect_that!(conflicts, is_empty());
    expect_that!(all.text(Field::Created), some(eq("2020-12-31T10:00:00.25")));
}

/// Structures of IPTC's and PLUS's are read from XMP as other programs write it and written so that
/// what they say besides stays.
#[gtest]
fn works_owners_and_licensors_are_read_and_written() {
    let old = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
     <rdf:Description rdf:about="" xmlns:e="http://iptc.org/std/Iptc4xmpExt/2008-02-29/" xmlns:plus="http://ns.useplus.org/ldf/xmp/1.0/"
      plus:ModelReleaseStatus="http://ns.useplus.org/ldf/vocab/MR-UMR" plus:DataMining="http://ns.useplus.org/ldf/vocab/DMI-PROHIBITED">
      <e:ArtworkOrObject><rdf:Bag><rdf:li rdf:parseType="Resource">
       <e:AOTitle><rdf:Alt><rdf:li xml:lang="x-default">Night Watch</rdf:li></rdf:Alt></e:AOTitle>
       <e:AOCreator><rdf:Seq><rdf:li>Rembrandt</rdf:li></rdf:Seq></e:AOCreator>
       <e:AOSourceInvURL>https://example.org/1</e:AOSourceInvURL></rdf:li></rdf:Bag></e:ArtworkOrObject>
      <plus:Licensor><rdf:Seq><rdf:li plus:LicensorName="Agency" plus:LicensorURL="https://example.org" plus:LicensorCity="Berlin"/></rdf:Seq></plus:Licensor>
     </rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let mut xmp = Xmp::parse(old.as_bytes()).unwrap();
    let mut said = Editorial::from_xmp(&xmp);
    expect_that!(
        said.text(Field::ModelRelease),
        some(eq("http://ns.useplus.org/ldf/vocab/MR-UMR"))
    );
    expect_that!(said.text(Field::DataMining), some(ends_with("PROHIBITED")));
    let Some(FieldValue::Artworks(mut works)) = said.get(Field::Artworks).cloned() else {
        panic!("no works")
    };
    expect_that!(works[0].title, eq("Night Watch"));
    expect_that!(works[0].creators, eq(&["Rembrandt"]));
    works[0].date = "1642".into();
    works.push(Artwork {
        title: "Another".into(),
        ..Artwork::default()
    });
    said.set(Field::Artworks, FieldValue::Artworks(works));
    let owner = Owner {
        name: "Ada".into(),
        id: "PLUS-1".into(),
    };
    said.set(Field::Owners, FieldValue::Owners(vec![owner]));
    let Some(FieldValue::Licensors(mut licensors)) = said.get(Field::Licensors).cloned() else {
        panic!("no licensors")
    };
    licensors[0].email = "a@example.org".into();
    said.set(Field::Licensors, FieldValue::Licensors(licensors));
    said.set(Field::ModelAges, vec!["31".to_owned()]);
    said.set(Field::Constraints, "Not for covers");
    said.write_to(&mut xmp).unwrap();
    let text = xmp.to_sidecar().unwrap();
    let again = Xmp::parse(text.as_bytes()).unwrap();
    expect_that!(Editorial::from_xmp(&again), eq(&said));
    expect_that!(text, contains_substring("example.org/1"));
    expect_that!(text, contains_substring("Berlin"));
    expect_that!(
        Editorial::default()
            .write_to(&mut xmp)
            .map(|()| xmp.properties.len()),
        ok(eq(0))
    );
}
