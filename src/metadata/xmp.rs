//! XMP: a photo's metadata as a set of named properties, embedded in it or beside it. All of a
//! packet is kept, known to this crate or not, so that what is written again has lost nothing.

use crate::jpeg_file;
use crate::xml::{self, Element, Name};
use crate::{Error, Result};

/// The namespaces this crate reads and writes, by the names its own code calls them.
pub mod ns {
    #![allow(missing_docs)]
    pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    pub const XMP: &str = "http://ns.adobe.com/xap/1.0/";
    pub const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/";
    pub const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
    pub const XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
    pub const XMP_NOTE: &str = "http://ns.adobe.com/xmp/note/";
    pub const DC: &str = "http://purl.org/dc/elements/1.1/";
    pub const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
    pub const LIGHTROOM: &str = "http://ns.adobe.com/lightroom/1.0/";
    pub const CAMERA_RAW: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
    pub const TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
    pub const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
    pub const EXIF_EX: &str = "http://cipa.jp/exif/1.0/";
    pub const AUX: &str = "http://ns.adobe.com/exif/1.0/aux/";
    pub const IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
    pub const IPTC_EXT: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";
    /// PLUS's, for licences.
    pub const PLUS: &str = "http://ns.useplus.org/ldf/xmp/1.0/";
    pub const DIGIKAM: &str = "http://www.digikam.org/ns/1.0/";
    /// This crate's own, for edit recipes.
    pub const FCS_RAW: &str = "https://github.com/gregorycarnegie/fcs-raw/ns/1.0/";
}

const META: &str = "adobe:ns:meta/";
/// The prefixes everyone uses; a file may have used others for the same namespaces.
const PREFIXES: [(&str, &str); 31] = [
    (META, "x"),
    (ns::RDF, "rdf"),
    (ns::XMP, "xmp"),
    (ns::XMP_RIGHTS, "xmpRights"),
    (ns::XMP_MM, "xmpMM"),
    (ns::XMP_DM, "xmpDM"),
    (ns::XMP_NOTE, "xmpNote"),
    (ns::DC, "dc"),
    (ns::PHOTOSHOP, "photoshop"),
    (ns::LIGHTROOM, "lr"),
    (ns::CAMERA_RAW, "crs"),
    (ns::TIFF, "tiff"),
    (ns::EXIF, "exif"),
    (ns::EXIF_EX, "exifEX"),
    (ns::AUX, "aux"),
    (ns::IPTC_CORE, "Iptc4xmpCore"),
    (ns::IPTC_EXT, "Iptc4xmpExt"),
    (ns::PLUS, "plus"),
    (ns::DIGIKAM, "digiKam"),
    (ns::FCS_RAW, "fcsraw"),
    ("http://ns.adobe.com/xap/1.0/sType/ResourceEvent#", "stEvt"),
    ("http://ns.adobe.com/xap/1.0/sType/ResourceRef#", "stRef"),
    // Of regions, which some programs look for by these letters too.
    (
        "http://www.metadataworkinggroup.com/schemas/regions/",
        "mwg-rs",
    ),
    ("http://ns.adobe.com/xmp/sType/Area#", "stArea"),
    ("http://ns.adobe.com/xap/1.0/sType/Dimensions#", "stDim"),
    ("http://ns.microsoft.com/photo/1.2/", "MP"),
    ("http://ns.microsoft.com/photo/1.2/t/RegionInfo#", "MPRI"),
    ("http://ns.microsoft.com/photo/1.2/t/Region#", "MPReg"),
    // Of JPEGs with a gain map, whose readers look for these letters.
    ("http://ns.adobe.com/hdr-gain-map/1.0/", "hdrgm"),
    ("http://ns.google.com/photos/1.0/container/", "Container"),
    ("http://ns.google.com/photos/1.0/container/item/", "Item"),
];

/// A packet of XMP: its properties in the order it has them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Xmp {
    /// The properties at its top level. A name is there once in a packet that keeps to the
    /// standard; [`Xmp::get`] finds the first.
    pub properties: Vec<Property>,
}

/// A named value: a packet's, a structure's field, an array's item or a qualifier.
#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    /// The URI of its namespace.
    pub space: String,
    /// Its name there; an array's items are all `li`, of [`ns::RDF`].
    pub name: String,
    /// What it is.
    pub value: XmpValue,
    /// What is said of the value, such as its language (`xml:lang`).
    pub qualifiers: Vec<Property>,
}

/// What a [`Property`] is.
#[derive(Clone, Debug, PartialEq)]
pub enum XmpValue {
    /// Text, as numbers and dates are too.
    Text(String),
    /// A reference (`rdf:resource`).
    Uri(String),
    /// Named fields.
    Struct(Vec<Property>),
    /// Items, whose names mean nothing.
    Array(ArrayKind, Vec<Property>),
}

/// How the items of an array are meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayKind {
    /// In no order.
    Bag,
    /// In order.
    Seq,
    /// One of them is to be chosen: by language, most often.
    Alt,
}

impl Property {
    /// A property without qualifiers.
    pub fn new(space: &str, name: &str, value: XmpValue) -> Self {
        Self {
            space: space.to_owned(),
            name: name.to_owned(),
            value,
            qualifiers: Vec::new(),
        }
    }

    /// Text.
    pub fn text(space: &str, name: &str, text: &str) -> Self {
        Self::new(space, name, XmpValue::Text(text.to_owned()))
    }

    /// An array of texts.
    pub fn list<T: AsRef<str>>(space: &str, name: &str, kind: ArrayKind, items: &[T]) -> Self {
        let items = items.iter().map(|t| Self::item(t.as_ref())).collect();
        Self::new(space, name, XmpValue::Array(kind, items))
    }

    /// Text as an array's item.
    pub(crate) fn item(text: &str) -> Self {
        Self::text(ns::RDF, "li", text)
    }

    fn is(&self, space: &str, name: &str) -> bool {
        self.name == name && self.space == space
    }

    /// Its text, or that of its first item: some programs write one for the other.
    pub fn as_text(&self) -> Option<&str> {
        match &self.value {
            XmpValue::Text(t) | XmpValue::Uri(t) => Some(t),
            XmpValue::Array(_, items) => items.first()?.as_text(),
            XmpValue::Struct(_) => None,
        }
    }

    /// The items of an array; anything else is the one item of itself.
    pub fn items(&self) -> &[Property] {
        match &self.value {
            XmpValue::Array(_, items) => items,
            _ => std::slice::from_ref(self),
        }
    }

    /// A structure's field.
    pub fn field(&self, space: &str, name: &str) -> Option<&Property> {
        match &self.value {
            XmpValue::Struct(fields) => fields.iter().find(|p| p.is(space, name)),
            _ => None,
        }
    }

    /// Its language, where it says.
    pub fn language(&self) -> Option<&str> {
        let found = self.qualifiers.iter().find(|q| q.is(xml::XML, "lang"));
        found.and_then(Property::as_text)
    }

    /// The property an element is, in any of the ways RDF has to write one.
    fn read(e: &Element) -> Result<Self> {
        let mut out = Self::new(&e.name.space, &e.name.local, XmpValue::Text(String::new()));
        let mut own = Vec::new();
        let mut resource = None;
        let mut nested = false;
        for (name, value) in &e.attributes {
            let property = Self::text(&name.space, &name.local, value);
            match (name.space.as_str(), name.local.as_str()) {
                (xml::XML, _) => out.qualifiers.push(property),
                (ns::RDF, "resource") => resource = Some(value.clone()),
                (ns::RDF, "parseType") if value == "Resource" => nested = true,
                (ns::RDF, "parseType") => {
                    let message = format!("XMP property of parse type {value} is not supported");
                    return Err(Error::Unsupported(message));
                }
                (ns::RDF, "datatype" | "ID" | "nodeID") => out.qualifiers.push(property),
                _ => own.push(property),
            }
        }
        if let Some(uri) = resource {
            out.value = XmpValue::Uri(uri);
            out.qualifiers.extend(own);
            return Ok(out);
        }
        let fields = match e.children.as_slice() {
            children if nested => read_all(children)?,
            // Against the standard beside text, but there is one thing it can mean.
            [] if own.is_empty() || !e.text.trim().is_empty() => {
                out.value = XmpValue::Text(e.text.clone());
                out.qualifiers.extend(own);
                return Ok(out);
            }
            [] => own,
            [node] => {
                out.qualifiers.extend(own);
                let kind = match node.name.local.as_str() {
                    _ if node.name.space != ns::RDF => None,
                    "Bag" => Some(ArrayKind::Bag),
                    "Seq" => Some(ArrayKind::Seq),
                    "Alt" => Some(ArrayKind::Alt),
                    _ => None,
                };
                if let Some(kind) = kind {
                    out.value = XmpValue::Array(kind, read_all(&node.children)?);
                    return Ok(out);
                }
                description(node)?
            }
            _ => return Err("XMP property holds more than one value".into()),
        };
        // A value with qualifiers looks like a structure with a field called `value`.
        let (mut value, rest): (Vec<_>, Vec<_>) =
            fields.into_iter().partition(|p| p.is(ns::RDF, "value"));
        match value.pop() {
            Some(inner) => {
                out.value = inner.value;
                out.qualifiers.extend(inner.qualifiers);
                out.qualifiers.extend(rest);
            }
            None => out.value = XmpValue::Struct(rest),
        }
        Ok(out)
    }

    fn write(&self) -> Result<Element> {
        for name in [&self.space, &self.name] {
            if xml::plain(name) != **name {
                return Err(Error::Inconsistent("XMP name holds control codes".into()));
            }
        }
        let start = |c: char| c.is_alphabetic() || c == '_';
        let more = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
        if !self.name.starts_with(start) || !self.name.chars().all(more) {
            let message = format!("{:?} is no name for an XMP property", self.name);
            return Err(Error::Inconsistent(message));
        }
        let mut out = Element::new(&self.space, &self.name);
        let attribute = |q: &&Property| {
            let simple = matches!(q.value, XmpValue::Text(_)) && q.qualifiers.is_empty();
            let of_rdf = q.space == ns::RDF && matches!(&*q.name, "datatype" | "ID" | "nodeID");
            simple && (q.space == xml::XML || of_rdf)
        };
        let (attributes, others): (Vec<_>, Vec<_>) = self.qualifiers.iter().partition(attribute);
        for q in attributes {
            let name = Name::new(&q.space, &q.name);
            let value = xml::plain(q.as_text().unwrap_or_default());
            out.attributes.push((name, value));
        }
        let nested = || (Name::new(ns::RDF, "parseType"), "Resource".to_owned());
        if !others.is_empty() {
            out.attributes.push(nested());
            let value = Self::new(ns::RDF, "value", self.value.clone());
            out.children.push(value.write()?);
            for q in others {
                out.children.push(q.write()?);
            }
            return Ok(out);
        }
        match &self.value {
            XmpValue::Text(text) => out.text = xml::plain(text),
            XmpValue::Uri(uri) => {
                let name = Name::new(ns::RDF, "resource");
                out.attributes.push((name, xml::plain(uri)));
            }
            XmpValue::Struct(fields) => {
                out.attributes.push(nested());
                out.children = write_all(fields)?;
            }
            XmpValue::Array(kind, items) => {
                let kind = match kind {
                    ArrayKind::Bag => "Bag",
                    ArrayKind::Seq => "Seq",
                    ArrayKind::Alt => "Alt",
                };
                let mut list = Element::new(ns::RDF, kind);
                list.children = write_all(items)?;
                out.children.push(list);
            }
        }
        Ok(out)
    }
}

fn read_all(elements: &[Element]) -> Result<Vec<Property>> {
    elements.iter().map(Property::read).collect()
}

fn write_all(properties: &[Property]) -> Result<Vec<Element>> {
    properties.iter().map(Property::write).collect()
}

/// The properties of a node: its attributes', its type's and its children's.
fn description(node: &Element) -> Result<Vec<Property>> {
    let mut out = Vec::new();
    if !node.name.is(ns::RDF, "Description") {
        let uri = format!("{}{}", node.name.space, node.name.local);
        out.push(Property::new(ns::RDF, "type", XmpValue::Uri(uri)));
    }
    for (name, value) in &node.attributes {
        match (name.space.as_str(), name.local.as_str()) {
            // What it is about: this file. Old packets leave the namespace out.
            (ns::RDF | "", "about" | "ID" | "nodeID") | (xml::XML, _) => {}
            (space, local) => out.push(Property::text(space, local, value)),
        }
    }
    out.extend(read_all(&node.children)?);
    Ok(out)
}

/// `bytes` as text, by the mark it starts with; UTF-8 without one.
fn decoded(bytes: &[u8]) -> Result<String> {
    let bad = || Error::Damaged("XMP is not in UTF-8 or UTF-16".into());
    let wide = |word: fn([u8; 2]) -> u16| {
        let (words, _) = bytes.as_chunks::<2>();
        let text = String::from_utf16(&words.iter().map(|w| word(*w)).collect::<Vec<_>>());
        text.map_err(|_| bad())
    };
    let text = match bytes {
        [0xFE, 0xFF, ..] | [0, b'<', ..] => wide(u16::from_be_bytes)?,
        [0xFF, 0xFE, ..] | [b'<', 0, ..] => wide(u16::from_le_bytes)?,
        _ => std::str::from_utf8(bytes).map_err(|_| bad())?.to_owned(),
    };
    // Zeros fill what a file's tag has room for.
    Ok(text
        .trim_start_matches('\u{FEFF}')
        .trim_end_matches('\0')
        .to_owned())
}

impl Xmp {
    /// Reads a sidecar or an embedded packet.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let root = xml::parse(&decoded(bytes)?)?;
        let rdf = root
            .find(&|e| e.name.is(ns::RDF, "RDF"))
            .ok_or("XMP holds no RDF")?;
        let mut properties = Vec::new();
        for node in &rdf.children {
            properties.extend(description(node)?);
        }
        Ok(Self { properties })
    }

    /// The packet of a JPEG file, with what was too long for one segment; `None` without one or
    /// where it does not read.
    pub(crate) fn of_jpeg(jpeg: &[u8]) -> Option<Self> {
        let (main, rest) = jpeg_file::xmp(jpeg)?;
        let mut out = Self::parse(main).ok()?;
        if let Some(rest) = rest.and_then(|r| Self::parse(&r).ok()) {
            out.properties.extend(rest.properties);
            // It is whole now.
            out.remove(ns::XMP_NOTE, "HasExtendedXMP");
        }
        Some(out)
    }

    fn root(&self) -> Result<Element> {
        let mut node = Element::new(ns::RDF, "Description");
        let about = Name::new(ns::RDF, "about");
        node.attributes.push((about, String::new()));
        node.children = write_all(&self.properties)?;
        let mut rdf = Element::new(ns::RDF, "RDF");
        rdf.children.push(node);
        let mut root = Element::new(META, "xmpmeta");
        root.children.push(rdf);
        Ok(root)
    }

    /// As the text of a sidecar file. An error is for a property with a name XML has no way to
    /// write.
    pub fn to_sidecar(&self) -> Result<String> {
        let text = xml::write(&self.root()?, &PREFIXES);
        // Nothing is written that would not be read again.
        Self::parse(text.as_bytes())?;
        Ok(text)
    }

    /// As a packet to embed in a file.
    pub fn to_packet(&self) -> Result<String> {
        Ok(format!(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n{}<?xpacket end=\"w\"?>",
            self.to_sidecar()?
        ))
    }

    /// The property `name` of the namespace `space`.
    pub fn get(&self, space: &str, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.is(space, name))
    }

    /// That property's text: [`Property::as_text`].
    pub fn text(&self, space: &str, name: &str) -> Option<&str> {
        self.get(space, name)?.as_text()
    }

    /// Puts `property` where one of its name was, or last.
    pub fn set(&mut self, property: Property) {
        let is = |p: &Property| p.is(&property.space, &property.name);
        let at = self.properties.iter().position(is);
        self.properties.retain(|p| !is(p));
        self.properties
            .insert(at.unwrap_or(self.properties.len()), property);
    }

    /// Takes a property out; whether there was one.
    pub fn remove(&mut self, space: &str, name: &str) -> bool {
        let before = self.properties.len();
        self.properties.retain(|p| !p.is(space, name));
        self.properties.len() < before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    const PACKET: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
    <x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
      xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:my="urn:mine" xmlns:xmp="http://ns.adobe.com/xap/1.0/">
     <rdf:Description rdf:about="" xmp:Rating="3" my:a="1 &lt; 2">
      <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Straße</rdf:li><rdf:li xml:lang="ja">道</rdf:li></rdf:Alt></dc:title>
      <dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject>
     </rdf:Description>
     <rdf:Description rdf:about="">
      <my:s rdf:parseType="Resource"><my:x>1</my:x><my:y rdf:resource="urn:u"/></my:s>
      <my:t><rdf:Description my:x="1"><my:z>2</my:z></rdf:Description></my:t>
      <my:u my:x="1" my:z="2"/>
      <my:q rdf:parseType="Resource"><rdf:value>v</rdf:value><my:note>n</my:note></my:q>
      <my:w><my:Kind><my:x>5</my:x></my:Kind></my:w>
     </rdf:Description></rdf:RDF></x:xmpmeta>   <?xpacket end="w"?>"#;

    #[gtest]
    fn every_way_of_writing_a_property_is_read() {
        let x = Xmp::parse(PACKET.as_bytes()).unwrap();
        expect_that!(x.text(ns::XMP, "Rating"), some(eq("3")));
        expect_that!(x.text("urn:mine", "a"), some(eq("1 < 2")));
        let title = x.get(ns::DC, "title").unwrap().items();
        expect_that!(title[1].language(), some(eq("ja")));
        expect_that!(title[1].as_text(), some(eq("道")));
        let field = |name, field| {
            let found = x.get("urn:mine", name)?.field("urn:mine", field)?;
            found.as_text()
        };
        expect_that!(field("s", "y"), some(eq("urn:u")));
        expect_that!(field("t", "x"), some(eq("1")));
        expect_that!(field("t", "z"), some(eq("2")));
        expect_that!(field("u", "z"), some(eq("2")));
        expect_that!(field("w", "x"), some(eq("5")));
        let q = x.get("urn:mine", "q").unwrap();
        expect_that!(q.as_text(), some(eq("v")));
        expect_that!(q.qualifiers, len(eq(1)));
    }

    #[gtest]
    fn a_packet_written_again_has_lost_nothing() {
        let x = Xmp::parse(PACKET.as_bytes()).unwrap();
        let packet = x.to_packet().unwrap();
        expect_that!(Xmp::parse(packet.as_bytes()), ok(eq(&x)));
        // As two-byte text, either way round.
        for word in [u16::to_be_bytes, u16::to_le_bytes] {
            let wide: Vec<u8> = packet.encode_utf16().flat_map(word).collect();
            expect_that!(Xmp::parse(&wide), ok(eq(&x)));
        }
        let mut changed = x.clone();
        changed.set(Property::text(ns::XMP, "Rating", "5"));
        expect_that!(changed.properties[0].as_text(), some(eq("5")));
        expect_that!(changed.properties[1..], eq(&x.properties[1..]));
        expect_true!(changed.remove("urn:mine", "s"));
        expect_false!(changed.remove("urn:mine", "s"));
    }

    #[rstest]
    #[case::space("a b")]
    #[case::markup("a><b")]
    #[case::digit("1a")]
    #[case::empty("")]
    fn a_name_xml_cannot_write_is_refused(#[case] name: &str) {
        let mut x = Xmp::default();
        x.set(Property::text(ns::XMP, name, "v"));
        assert_that!(x.to_sidecar(), err(anything()));
    }

    fn values() -> impl Strategy<Value = XmpValue> {
        let text = "[ -~\u{e9}\u{4e00}\u{1f600}\n\t]{0,8}";
        let leaf = prop_oneof![
            text.prop_map(XmpValue::Text),
            "[a-z:/&]{1,8}".prop_map(XmpValue::Uri),
        ];
        leaf.prop_recursive(3, 16, 3, |inner| {
            let kinds = prop_oneof![
                Just(ArrayKind::Bag),
                Just(ArrayKind::Seq),
                Just(ArrayKind::Alt)
            ];
            let one = |name: &'static str| {
                inner
                    .clone()
                    .prop_map(move |v| Property::new("urn:a", name, v))
            };
            let items = inner.clone().prop_map(|v| Property::new(ns::RDF, "li", v));
            prop_oneof![
                (one("x"), one("y")).prop_map(|(a, b)| XmpValue::Struct(vec![a, b])),
                (kinds, proptest::collection::vec(items, 0..3))
                    .prop_map(|(k, v)| XmpValue::Array(k, v)),
            ]
        })
    }

    proptest! {
        #[test]
        fn whatever_is_written_reads_back(a in values(), b in values(), lang in proptest::option::of("[a-z]{2}")) {
            let mut one = Property::new("urn:a", "p", a);
            one.qualifiers.extend(lang.map(|l| Property::text(xml::XML, "lang", &l)));
            let mut two = Property::new("urn:b", "p", b.clone());
            two.qualifiers.push(Property::new("urn:b", "q", b));
            let x = Xmp { properties: vec![one, two] };
            let text = x.to_sidecar().unwrap();
            prop_assert_eq!(Xmp::parse(text.as_bytes()).unwrap(), x);
        }
    }

    #[gtest]
    fn what_rdf_says_of_a_value_is_no_part_of_it() {
        let of = |property: &str| {
            Xmp::parse(
                format!(
                    r#"<rdf:RDF xmlns:rdf="{}" xmlns:my="urn:mine"><rdf:Description>{property}</rdf:Description></rdf:RDF>"#,
                    ns::RDF
                )
                .as_bytes(),
            )
        };
        let x = of(r#"<my:n rdf:datatype="urn:int">5</my:n>"#).unwrap();
        let n = x.get("urn:mine", "n").unwrap();
        expect_that!(n.as_text(), some(eq("5")));
        expect_that!(n.qualifiers, len(eq(1)));
        let packet = x.to_packet().unwrap();
        expect_true!(packet.contains(r#"rdf:datatype="urn:int""#));
        expect_false!(packet.contains("parseType"));
        // Another's of the same name, and one that is no text, cannot be attributes.
        for kind in [
            Property::text("urn:mine", "datatype", "a"),
            Property::new(ns::RDF, "ID", XmpValue::Uri("urn:u".into())),
        ] {
            let mut x = x.clone();
            x.properties[0].qualifiers = vec![kind];
            let packet = x.to_packet().unwrap();
            expect_true!(packet.contains("parseType"));
            expect_that!(Xmp::parse(packet.as_bytes()), ok(eq(&x)));
        }
        let literal = of(r#"<my:n rdf:parseType="Literal"><my:b/></my:n>"#);
        expect_that!(literal, err(pat!(Error::Unsupported(_))));
        // A bag of someone else's is a structure's type.
        let other = of(r#"<my:n><my:Bag><my:x>1</my:x></my:Bag></my:n>"#).unwrap();
        let x = other.get("urn:mine", "n").unwrap().field("urn:mine", "x");
        expect_that!(x.and_then(Property::as_text), some(eq("1")));
    }

    /// RDF's own marks are of the property, not fields of it.
    #[gtest]
    fn an_empty_property_with_a_mark_is_a_text() {
        for mark in ["datatype", "ID", "nodeID"] {
            let packet = PACKET.replace(
                "<my:u my:x=\"1\" my:z=\"2\"/>",
                &format!("<my:u rdf:{mark}=\"m\"/>"),
            );
            let x = Xmp::parse(packet.as_bytes()).unwrap();
            let property = x.get("urn:mine", "u").unwrap();
            expect_that!(property.value, eq(&XmpValue::Text(String::new())), "{mark}");
            expect_that!(
                property.qualifiers,
                elements_are![eq(&Property::text(ns::RDF, mark, "m"))]
            );
        }
    }
}
