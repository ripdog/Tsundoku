//! A tiny streaming tree reader: walk a large XML file and hand each
//! `<record>` element to a callback as a small owned tree.
//!
//! Entity references that are not XML built-ins (JMdict's `&v1;`, `&uk;`…)
//! are kept as their bare name, which is exactly the short code we want.

use std::io::BufRead;

use crate::DictError;
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

#[derive(Debug, Default)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) text: String,
    pub(crate) children: Vec<Element>,
}

impl Element {
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub(crate) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Text of every child called `name`.
    pub(crate) fn texts(&self, name: &str) -> Vec<String> {
        self.all(name).map(|c| c.text.clone()).collect()
    }

    pub(crate) fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }
}

/// Things outside the records that callers may care about.
pub(crate) enum Prolog<'a> {
    /// The raw DOCTYPE body, where JMdict declares its entities.
    DocType(&'a str),
    /// A comment, e.g. `JMdict created: 2026-12-04`.
    Comment(&'a str),
}

/// Call `on_record` for every element named `record`.
pub(crate) fn for_each<R: BufRead>(
    input: R,
    record: &str,
    mut on_prolog: impl FnMut(Prolog<'_>),
    mut on_record: impl FnMut(Element) -> Result<(), DictError>,
) -> Result<(), DictError> {
    let mut reader = Reader::from_reader(input);
    // Not trim_text: it would also eat the spaces around `&amp;`. Element
    // text is trimmed when the element closes instead.
    let mut buf = Vec::new();
    // Open elements inside the current record, outermost first.
    let mut stack: Vec<Element> = Vec::new();

    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|error| DictError::BadData(error.to_string()))?;
        match event {
            Event::Start(e) => {
                let name = e.name().as_ref().to_string();
                if stack.is_empty() && name != record {
                    buf.clear();
                    continue;
                }
                let attrs = e
                    .attributes()
                    .filter_map(|a| a.ok())
                    .map(|a| {
                        let k = a.key.as_ref().to_string();
                        let v = a
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map(|v| v.into_owned())
                            .unwrap_or_default();
                        (k, v)
                    })
                    .collect();
                stack.push(Element {
                    name,
                    attrs,
                    ..Default::default()
                });
            }
            Event::Empty(e) => {
                if let Some(parent) = stack.last_mut() {
                    let name = e.name().as_ref().to_string();
                    parent.children.push(Element {
                        name,
                        ..Default::default()
                    });
                }
            }
            Event::End(_) => {
                let Some(mut done) = stack.pop() else {
                    continue;
                };
                let trimmed = done.text.trim();
                if trimmed.len() != done.text.len() {
                    done.text = trimmed.to_string();
                }
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => on_record(done)?,
                }
            }
            Event::Text(t) => {
                if let Some(cur) = stack.last_mut() {
                    cur.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(cur) = stack.last_mut() {
                    cur.text.push_str(&t.into_inner());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(cur) = stack.last_mut() {
                    if let Ok(Some(c)) = r.resolve_char_ref() {
                        cur.text.push(c);
                    } else {
                        let name = r.xml10_content();
                        match name.as_ref() {
                            "amp" => cur.text.push('&'),
                            "lt" => cur.text.push('<'),
                            "gt" => cur.text.push('>'),
                            "quot" => cur.text.push('"'),
                            "apos" => cur.text.push('\''),
                            other => cur.text.push_str(other),
                        }
                    }
                }
            }
            Event::DocType(t) => on_prolog(Prolog::DocType(&t.xml10_content())),
            Event::Comment(t) if stack.is_empty() => {
                on_prolog(Prolog::Comment(t.xml10_content().trim()))
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// `<!ENTITY v1 "Ichidan verb">` declarations from a DOCTYPE body.
pub(crate) fn entity_declarations(doctype: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in doctype.split("<!ENTITY").skip(1) {
        let part = part.trim_start();
        let Some((name, rest)) = part.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('"') else {
            continue;
        };
        let Some((value, _)) = rest.split_once('"') else {
            continue;
        };
        out.push((name.to_string(), value.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_records_and_entities() {
        let xml = r#"<?xml version="1.0"?>
<!DOCTYPE JMdict [
<!ENTITY v1 "Ichidan verb">
<!ENTITY uk "word usually written using kana alone">
]>
<JMdict>
<entry><keb>食べる</keb><sense><pos>&v1;</pos><gloss g_type="expl">to eat &amp; drink</gloss></sense></entry>
<entry><reb>ねこ</reb></entry>
</JMdict>"#;
        let mut decls = Vec::new();
        let mut entries = Vec::new();
        for_each(
            xml.as_bytes(),
            "entry",
            |p| {
                if let Prolog::DocType(d) = p {
                    decls = entity_declarations(d)
                }
            },
            |e| {
                entries.push(e);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(decls[0], ("v1".to_string(), "Ichidan verb".to_string()));
        assert_eq!(entries.len(), 2);
        let sense = entries[0].child("sense").unwrap();
        assert_eq!(sense.child_text("pos"), Some("v1"));
        let gloss = sense.child("gloss").unwrap();
        assert_eq!(gloss.text, "to eat & drink");
        assert_eq!(gloss.attr("g_type"), Some("expl"));
        assert_eq!(entries[1].child_text("reb"), Some("ねこ"));
    }
}
