//! What was done to a picture, as XMP keeps it: `xmpMM:History`.

use super::xmp::{ArrayKind, Property, Xmp, XmpValue, ns};

const EVENT: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#";

/// One thing done to a picture: `stEvt`. Nobody vouches for it, as Content Credentials do for
/// theirs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HistoryEvent {
    /// What: `created`, `saved`, `converted`, `cropped`, `edited`, `published` and others.
    pub action: String,
    /// When, as ISO 8601 has it.
    pub when: Option<String>,
    /// The program that did it.
    pub software: Option<String>,
    /// What parts changed since the event before: `/metadata`, `/content` or `/`.
    pub changed: Option<String>,
    /// More about it.
    pub parameters: Option<String>,
    /// The ID of the file it made, `xmp.iid:` and a UUID.
    pub instance: Option<String>,
}

impl HistoryEvent {
    /// `action`, done by `software` at `when`.
    pub fn new(action: &str, software: &str, when: &str) -> Self {
        Self {
            action: action.to_owned(),
            software: Some(software.to_owned()),
            when: Some(when.to_owned()),
            ..Self::default()
        }
    }
}

impl Xmp {
    /// What was done to the picture, the first thing first.
    pub fn history(&self) -> Vec<HistoryEvent> {
        let all = self.get(ns::XMP_MM, "History").map(Property::items);
        let each = all.unwrap_or_default().iter().filter_map(|p| {
            let text = |name| p.field(EVENT, name)?.as_text().map(str::to_owned);
            Some(HistoryEvent {
                action: text("action")?,
                when: text("when"),
                software: text("softwareAgent"),
                changed: text("changed"),
                parameters: text("parameters"),
                instance: text("instanceID"),
            })
        });
        each.collect()
    }

    /// Adds `event` after all that was done before, which stays as it is. If it has an
    /// [`instance`](HistoryEvent::instance), that is the file's own ID now.
    pub fn add_history(&mut self, event: &HistoryEvent) {
        let fields = [
            ("action", Some(&event.action)),
            ("instanceID", event.instance.as_ref()),
            ("when", event.when.as_ref()),
            ("softwareAgent", event.software.as_ref()),
            ("changed", event.changed.as_ref()),
            ("parameters", event.parameters.as_ref()),
        ];
        let fields = fields.into_iter();
        let fields = fields.filter_map(|(name, text)| Some(Property::text(EVENT, name, text?)));
        let new = Property::new(ns::RDF, "li", XmpValue::Struct(fields.collect()));
        let mut all = match self.get(ns::XMP_MM, "History").map(|p| &p.value) {
            Some(XmpValue::Array(_, items)) => items.clone(),
            _ => Vec::new(),
        };
        all.push(new);
        let all = XmpValue::Array(ArrayKind::Seq, all);
        self.set(Property::new(ns::XMP_MM, "History", all));
        if let Some(id) = &event.instance {
            self.set(Property::text(ns::XMP_MM, "InstanceID", id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[gtest]
    fn events_are_added_after_those_there_are() {
        let old = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
         <rdf:Description rdf:about="" xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/" xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#" xmlns:my="urn:mine" xmpMM:DocumentID="xmp.did:1">
          <xmpMM:History><rdf:Seq><rdf:li stEvt:action="saved" stEvt:when="2020-01-02T03:04:05Z" my:note="kept"/></rdf:Seq></xmpMM:History>
         </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let mut xmp = Xmp::parse(old.as_bytes()).unwrap();
        let mut event = HistoryEvent::new("edited", "Face Crop", "2026-12-31T00:00:00Z");
        event.changed = Some("/".to_owned());
        event.instance = Some("xmp.iid:2".to_owned());
        xmp.add_history(&event);
        let text = xmp.to_sidecar().unwrap();
        expect_that!(text, contains_substring("kept"));
        let xmp = Xmp::parse(text.as_bytes()).unwrap();
        let all = xmp.history();
        assert_that!(all, len(eq(2)));
        expect_that!(all[0].action, eq("saved"));
        expect_that!(all[0].software, none());
        expect_that!(all[1], eq(&event));
        expect_that!(xmp.text(ns::XMP_MM, "InstanceID"), some(eq("xmp.iid:2")));
        expect_that!(xmp.text(ns::XMP_MM, "DocumentID"), some(eq("xmp.did:1")));
        expect_that!(Xmp::default().history(), is_empty());
    }
}
