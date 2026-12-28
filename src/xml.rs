//! XML read into a tree and written again: XMP, and lens profiles. The file is untrusted, so its
//! size, nesting and number of parts are bounded, and a document type, whose entities could name
//! other files or expand without end, is refused.

use crate::{Error, Result};
use quick_xml::NsReader;
use quick_xml::escape::{escape, resolve_predefined_entity, unescape};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;

/// A document refused beyond: extended XMP with a depth map runs to tens of megabytes.
const MAX_SIZE: usize = 64 << 20;
const MAX_DEPTH: usize = 64;
/// Elements and attributes together: the whole Lensfun database has 150,000.
const MAX_PARTS: usize = 1 << 20;

/// A name: its namespace's URI, empty for none, and what is left of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Name {
    pub space: String,
    pub local: String,
}

impl Name {
    pub fn new(space: &str, local: &str) -> Self {
        Self {
            space: space.to_owned(),
            local: local.to_owned(),
        }
    }

    pub fn is(&self, space: &str, local: &str) -> bool {
        self.local == local && self.space == space
    }
}

/// An element, its text joined whatever is between.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    pub name: Name,
    pub attributes: Vec<(Name, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn new(space: &str, local: &str) -> Self {
        Self {
            name: Name::new(space, local),
            ..Self::default()
        }
    }

    /// The children named `local`, whatever their namespace.
    pub fn all<'a>(&'a self, local: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name.local == local)
    }

    pub fn attribute(&self, space: &str, local: &str) -> Option<&str> {
        let found = self.attributes.iter().find(|(n, _)| n.is(space, local));
        found.map(|(_, v)| v.as_str())
    }

    /// The first element there is, from this one down, for which `is` holds.
    pub fn find(&self, is: &impl Fn(&Element) -> bool) -> Option<&Element> {
        match is(self) {
            true => Some(self),
            false => self.children.iter().find_map(|c| c.find(is)),
        }
    }
}

/// The document's outermost element.
pub(crate) fn parse(text: &str) -> Result<Element> {
    let bad = |e: &dyn std::fmt::Display| Error::Damaged(format!("XML does not read: {e}"));
    if text.len() > MAX_SIZE {
        return Err(Error::TooLarge("XML document is too large".into()));
    }
    let mut reader = NsReader::from_str(text);
    let mut open: Vec<Element> = Vec::new();
    let mut root = None;
    let mut parts = 0;
    loop {
        let event = reader.read_event().map_err(|e| bad(&e))?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                if open.len() >= MAX_DEPTH {
                    return Err(Error::TooLarge("XML document is nested too deeply".into()));
                }
                if root.is_some() {
                    return Err("XML document has more than one root".into());
                }
                let element = element(&reader, &tag)?;
                parts += 1 + element.attributes.len();
                if parts > MAX_PARTS {
                    return Err(Error::TooLarge("XML document has too many parts".into()));
                }
                match empty {
                    true => close(element, &mut open, &mut root),
                    false => open.push(element),
                }
            }
            Event::End(_) => {
                let element = open.pop().ok_or("XML element ends that never began")?;
                close(element, &mut open, &mut root);
            }
            Event::Text(t) => {
                if let Some(last) = open.last_mut() {
                    last.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(last) = open.last_mut() {
                    last.text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                let char = r.resolve_char_ref().map_err(|e| bad(&e))?;
                let name = r.into_inner();
                let known = resolve_predefined_entity(&name).map(str::to_owned);
                let text = char.map(String::from).or(known);
                let text = text.ok_or_else(|| bad(&format!("entity {name} is not XML's own")))?;
                if let Some(last) = open.last_mut() {
                    last.text.push_str(&text);
                }
            }
            Event::DocType(_) => {
                return Err(Error::Unsupported(
                    "XML with a document type is not supported".into(),
                ));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    match (open.is_empty(), root) {
        (true, Some(root)) => Ok(root),
        _ => Err("XML document is cut short".into()),
    }
}

fn close(element: Element, open: &mut [Element], root: &mut Option<Element>) {
    match open.last_mut() {
        Some(parent) => parent.children.push(element),
        None => *root = Some(element),
    }
}

fn element(reader: &NsReader<&[u8]>, tag: &BytesStart) -> Result<Element> {
    let space = |found: ResolveResult| -> Result<String> {
        Ok(match found {
            ResolveResult::Bound(ns) => unescape(ns.into_inner())
                .map_err(|e| format!("XML namespace does not read: {e}"))?
                .into_owned(),
            // Read all the same: a prefix never declared stands for itself.
            ResolveResult::Unknown(prefix) => format!("{prefix}:"),
            ResolveResult::Unbound => String::new(),
        })
    };
    let names = reader.resolver();
    let (found, local) = names.resolve_element(tag.name());
    let mut attributes = Vec::new();
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(|e| format!("XML attribute does not read: {e}"))?;
        if attribute.key.as_namespace_binding().is_some() {
            continue;
        }
        let (found, local) = names.resolve_attribute(attribute.key);
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| format!("XML attribute does not read: {e}"))?;
        attributes.push((
            Name::new(&space(found)?, local.into_inner()),
            value.into_owned(),
        ));
    }
    Ok(Element {
        name: Name::new(&space(found)?, local.into_inner()),
        attributes,
        ..Element::default()
    })
}

/// The namespace `xml:` stands for without being declared.
pub(crate) const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// `root` as text, each namespace declared on it by the prefix `known` has for it or a made-up
/// one. Text is written only for elements without children: XMP and lens profiles mix none.
pub(crate) fn write(root: &Element, known: &[(&str, &str)]) -> String {
    fn spaces<'a>(e: &'a Element, all: &mut Vec<&'a str>) {
        let own = [&e.name]
            .into_iter()
            .chain(e.attributes.iter().map(|a| &a.0));
        for name in own {
            if !name.space.is_empty() && name.space != XML && !all.contains(&name.space.as_str()) {
                all.push(&name.space);
            }
        }
        e.children.iter().for_each(|c| spaces(c, all));
    }
    let mut all = Vec::new();
    spaces(root, &mut all);
    let mut prefixes = vec![(XML.to_owned(), "xml".to_owned())];
    for (i, space) in all.iter().enumerate() {
        let prefix = known.iter().find(|(uri, _)| uri == space);
        let prefix = prefix.map_or_else(|| format!("ns{i}"), |(_, p)| (*p).to_owned());
        prefixes.push(((*space).to_owned(), prefix));
    }
    let mut out = String::new();
    write_element(root, &prefixes, 0, &mut out);
    out
}

fn write_element(e: &Element, prefixes: &[(String, String)], depth: usize, out: &mut String) {
    let qualified = |name: &Name| {
        let prefix = prefixes.iter().find(|(uri, _)| *uri == name.space);
        match prefix {
            Some((_, prefix)) => format!("{prefix}:{}", name.local),
            None => name.local.clone(),
        }
    };
    // Written out, as a parser turns those it finds in an attribute into spaces.
    let value = |v: &str| {
        let v = escape(v).replace('\n', "&#10;");
        v.replace('\r', "&#13;").replace('\t', "&#9;")
    };
    let indent = " ".repeat(depth);
    let name = qualified(&e.name);
    out.push_str(&format!("{indent}<{name}"));
    if depth == 0 {
        for (uri, prefix) in &prefixes[1..] {
            out.push_str(&format!(" xmlns:{prefix}=\"{}\"", value(uri)));
        }
    }
    for (name, v) in &e.attributes {
        out.push_str(&format!(" {}=\"{}\"", qualified(name), value(v)));
    }
    if !e.children.is_empty() {
        out.push_str(">\n");
        for child in &e.children {
            write_element(child, prefixes, depth + 1, out);
        }
        out.push_str(&format!("{indent}</{name}>\n"));
    } else if e.text.is_empty() {
        out.push_str("/>\n");
    } else {
        let text = escape(&*e.text).replace('\r', "&#13;");
        out.push_str(&format!(">{text}</{name}>\n"));
    }
}

/// `text` without the characters XML 1.0 has no way to write.
pub(crate) fn plain(text: &str) -> String {
    let fine = |c: &char| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..);
    text.chars().filter(fine).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    #[gtest]
    fn names_are_known_by_their_namespace() {
        let text = r#"<?xml version="1.0"?><!-- c --><a:x xmlns:a="u:1" xmlns="u:2" a:p="1 &amp; 2" q="&#x416;">
            <y>t&lt;<![CDATA[<&>]]>&#33;</y><z:w/></a:x>"#;
        let x = parse(text).unwrap();
        expect_true!(x.name.is("u:1", "x"));
        expect_that!(x.attribute("u:1", "p"), some(eq("1 & 2")));
        expect_that!(x.attribute("", "q"), some(eq("Ж")));
        expect_that!(x.children[0].name, eq(&Name::new("u:2", "y")));
        expect_that!(x.children[0].text, eq("t<<&>!"));
        expect_that!(x.children[1].name, eq(&Name::new("z:", "w")));
    }

    /// Written and read again, a name is the same, whatever has to be escaped in it.
    #[gtest]
    fn a_namespace_is_read_as_it_was_written() {
        let x = parse(r#"<a:x xmlns:a="u:1&amp;b"/>"#).unwrap();
        expect_true!(x.name.is("u:1&b", "x"));
        expect_that!(parse(&write(&x, &[])), ok(eq(&x)));
        expect_that!(parse(r#"<a:x xmlns:a="&nope;"/>"#), err(anything()));
    }

    #[rstest]
    #[case::cut_short("<a><b>")]
    #[case::crossed("<a><b></a></b>")]
    #[case::nothing("")]
    #[case::two_roots("<a/><b/>")]
    #[case::an_entity("<a>&nope;</a>")]
    #[case::a_document_type(
        r#"<!DOCTYPE a [<!ENTITY e SYSTEM "file:///c:/windows/win.ini">]><a>&e;</a>"#
    )]
    #[case::laughs(r#"<!DOCTYPE a [<!ENTITY b "ha"><!ENTITY c "&b;&b;">]><a>&c;</a>"#)]
    fn bad_xml_is_refused(#[case] text: &str) {
        assert_that!(parse(text), err(anything()));
    }

    /// For itself, not only for the entities it may declare.
    #[gtest]
    fn a_document_type_is_refused_even_unused() {
        let error = parse("<!DOCTYPE a><a/>").unwrap_err();
        assert_that!(error, pat!(Error::Unsupported(_)));
    }

    #[gtest]
    fn nesting_is_bounded() {
        let nested = |n: usize| "<a>".repeat(n) + &"</a>".repeat(n);
        expect_that!(parse(&nested(MAX_DEPTH)), ok(anything()));
        let deep = parse(&nested(MAX_DEPTH + 1)).unwrap_err();
        expect_that!(deep, eq(&Error::TooLarge(deep.to_string())));
    }

    proptest! {
        #[test]
        fn what_is_written_reads_back(text in "\\PC{1,20}", value in "[ -~\n\r\t\u{e9}\u{1f600}]{0,20}") {
            let mut root = Element::new("u:1", "x");
            root.attributes.push((Name::new("u:2", "p"), plain(&value)));
            root.attributes.push((Name::new(XML, "lang"), "de".into()));
            let mut leaf = Element::new("u:3", "y");
            leaf.text = plain(&text);
            root.children.push(leaf);
            let back = parse(&write(&root, &[("u:2", "two")])).unwrap();
            prop_assert_eq!(&back.attributes, &root.attributes);
            prop_assert_eq!(&back.children, &root.children);
        }

        #[test]
        fn any_text_is_read_or_refused(text in "[<>/a-c:=\"' &;!\\[\\]-]{0,60}") {
            let _ = parse(&text);
        }
    }

    /// Up to the limits a document is read, and past them not.
    #[gtest]
    fn size_and_parts_are_bounded() {
        let long = |n: usize| "<a/>".to_owned() + &" ".repeat(n - 4);
        expect_that!(parse(&long(MAX_SIZE)), ok(anything()));
        expect_that!(parse(&long(MAX_SIZE + 1)), err(pat!(Error::TooLarge(_))));
        // The root, elements of two parts each, and `rest` more.
        let many = |rest: usize| {
            let two = "<b c=\"\"/>".repeat(MAX_PARTS / 2 - 1);
            format!("<a>{two}{}</a>", "<d/>".repeat(rest))
        };
        expect_that!(parse(&many(1)).is_ok(), eq(true));
        expect_that!(parse(&many(2)).err(), some(pat!(Error::TooLarge(_))));
    }

    /// Namespaces are declared once, and what is inside is set in.
    #[gtest]
    fn a_document_is_written_for_people_too() {
        let mut root = Element::new("u:1", "x");
        let mut child = Element::new("u:1", "y");
        child.children.push(Element::new("u:1", "z"));
        root.children.push(child);
        let text = write(&root, &[("u:1", "a")]);
        let lines: Vec<&str> = text.lines().collect();
        expect_that!(
            lines,
            elements_are![
                eq(&"<a:x xmlns:a=\"u:1\">"),
                eq(&" <a:y>"),
                eq(&"  <a:z/>"),
                eq(&" </a:y>"),
                eq(&"</a:x>")
            ]
        );
    }
}
