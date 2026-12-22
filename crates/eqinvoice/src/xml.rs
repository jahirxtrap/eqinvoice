use std::collections::BTreeMap;

use roxmltree::{Document, Node};

use crate::errors::{Result, invalid};

const DECLARATION: &str = "<?xml version='1.0' encoding='UTF-8'?>\n";
const MOST_DEPTH: usize = 256;
const XMLNS: &str = "xmlns";
const XML_PREFIX: &str = "xml";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Content {
    Element(Element),
    Text(String),
    Data(String),
}

/// An element as it is written: prefixed names, and its namespaces among its attributes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    pub tag: String,
    attributes: Vec<(String, String)>,
    content: Vec<Content>,
}

impl Element {
    pub fn new(tag: impl Into<String>) -> Self {
        Self { tag: tag.into(), ..Self::default() }
    }

    pub fn leaf(tag: impl Into<String>, text: impl Into<String>) -> Self {
        let mut leaf = Self::new(tag);
        leaf.content.push(Content::Text(text.into()));
        leaf
    }

    pub fn data(tag: impl Into<String>, text: impl Into<String>) -> Self {
        let mut leaf = Self::new(tag);
        leaf.content.push(Content::Data(text.into()));
        leaf
    }

    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.attributes.push((name.to_owned(), value.into()));
        self
    }

    pub fn holding(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.content.extend(children.into_iter().map(Content::Element));
        self
    }

    pub fn push(&mut self, child: Element) {
        self.content.push(Content::Element(child));
    }

    pub fn add(&mut self, tag: &str, text: impl Into<String>) {
        self.push(Self::leaf(tag, text));
    }

    pub fn add_some(&mut self, tag: &str, text: Option<&str>) {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.add(tag, text);
        }
    }

    pub fn parse(document: &str) -> Result<Self> {
        let parsed = Document::parse(document)
            .map_err(|unreadable| invalid(format!("The document is not XML: {unreadable}")))?;
        Self::read(parsed.root_element(), 1)
    }

    pub fn parse_bytes(document: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(document)
            .map_err(|unreadable| invalid(format!("The document is not UTF-8: {unreadable}")))?;
        Self::parse(text)
    }

    fn read(node: Node, depth: usize) -> Result<Self> {
        if depth > MOST_DEPTH {
            return Err(invalid(format!("The document nests more than {MOST_DEPTH} elements")));
        }
        let written =
            |uri: Option<&str>, name: &str| match uri.and_then(|uri| node.lookup_prefix(uri)) {
                Some(prefix) if !prefix.is_empty() => format!("{prefix}:{name}"),
                _ => name.to_owned(),
            };
        let name = node.tag_name();
        let mut element = Self::new(written(name.namespace(), name.name()));
        let known: Vec<_> =
            node.parent_element().into_iter().flat_map(|up| up.namespaces()).collect();
        for space in node.namespaces().filter(|space| !known.contains(space)) {
            match space.name() {
                Some(XML_PREFIX) => {}
                Some(prefix) => element = element.with(&format!("{XMLNS}:{prefix}"), space.uri()),
                None => element = element.with(XMLNS, space.uri()),
            }
        }
        for attribute in node.attributes() {
            element =
                element.with(&written(attribute.namespace(), attribute.name()), attribute.value());
        }
        for child in node.children() {
            if child.is_element() {
                element.push(Self::read(child, depth + 1)?);
            } else if let Some(text) = child.text().filter(|_| child.is_text()) {
                element.content.push(Content::Text(text.to_owned()));
            }
        }
        Ok(element)
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(held, _)| held == name).map(|(_, value)| value.as_str())
    }

    pub fn children(&self) -> impl Iterator<Item = &Element> {
        self.content.iter().filter_map(|held| match held {
            Content::Element(child) => Some(child),
            _ => None,
        })
    }

    /// The text before the first child.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .map_while(|held| match held {
                Content::Text(text) | Content::Data(text) => Some(text.as_str()),
                Content::Element(_) => None,
            })
            .collect()
    }

    /// The text in the order it reads, each run with the child it stands in, if any.
    pub fn runs(&self) -> Vec<(String, Option<&Element>)> {
        self.content
            .iter()
            .map(|held| match held {
                Content::Text(text) | Content::Data(text) => (text.clone(), None),
                Content::Element(child) => (child.text(), Some(child)),
            })
            .collect()
    }

    /// Every element at the end of a path of tags, such as `pagos/pago`.
    pub fn all(&self, path: &str) -> Vec<&Element> {
        path.split('/').fold(vec![self], |held, tag| {
            held.into_iter().flat_map(|up| up.children().filter(|child| child.tag == tag)).collect()
        })
    }

    pub fn find(&self, path: &str) -> Option<&Element> {
        self.all(path).into_iter().next()
    }

    /// The first descendant with that tag.
    pub fn deep(&self, tag: &str) -> Option<&Element> {
        self.children().find_map(
            |child| {
                if child.tag == tag { Some(child) } else { child.deep(tag) }
            },
        )
    }

    /// Every descendant with that tag.
    pub fn deep_all(&self, tag: &str) -> Vec<&Element> {
        self.children()
            .flat_map(|child| {
                let own = (child.tag == tag).then_some(child);
                own.into_iter().chain(child.deep_all(tag))
            })
            .collect()
    }

    /// The trimmed text at the end of a path, empty where there is none.
    pub fn text_at(&self, path: &str) -> String {
        self.find(path).map(|held| held.text().trim().to_owned()).unwrap_or_default()
    }

    /// The document as UTF-8 with its declaration, refused if it holds what XML cannot.
    pub fn document(&self) -> Result<String> {
        let mut out = DECLARATION.to_owned();
        self.write(&mut out);
        match out.chars().find(|held| !allowed(*held)) {
            Some(held) => {
                Err(invalid(format!("XML cannot carry the character U+{:04X}", u32::from(held))))
            }
            None => Ok(out),
        }
    }

    fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.tag);
        for (name, value) in &self.attributes {
            push_attribute(out, name, value, "&gt;");
        }
        if self.content.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for held in &self.content {
            match held {
                Content::Element(child) => child.write(out),
                Content::Text(text) => push_text(out, text),
                Content::Data(text) => push_data(out, text),
            }
        }
        push_end(out, &self.tag);
    }

    /// The element in Canonical XML 1.0, with the namespaces in scope where it stands.
    pub fn canonical(&self, scope: &[(&str, &str)]) -> Vec<u8> {
        let spaces = scope.iter().map(|(prefix, uri)| ((*prefix).to_owned(), (*uri).to_owned()));
        let mut out = String::new();
        self.write_canonical(&mut out, &spaces.collect(), &BTreeMap::new());
        out.into_bytes()
    }

    fn write_canonical(
        &self,
        out: &mut String,
        scope: &BTreeMap<String, String>,
        written: &BTreeMap<String, String>,
    ) {
        let mut spaces = scope.clone();
        let mut plain = Vec::new();
        for (name, value) in &self.attributes {
            match name.strip_prefix(XMLNS) {
                Some("") => drop(spaces.insert(String::new(), value.clone())),
                Some(prefix) if prefix.starts_with(':') => {
                    spaces.insert(prefix[1..].to_owned(), value.clone());
                }
                _ => plain.push((name.as_str(), value.as_str())),
            }
        }
        plain.sort_by_key(|(name, _)| match name.split_once(':') {
            Some((XML_PREFIX, local)) => (XML_NS, local),
            Some((prefix, local)) => (spaces.get(prefix).map_or("", String::as_str), local),
            None => ("", *name),
        });
        out.push('<');
        out.push_str(&self.tag);
        for (prefix, uri) in &spaces {
            let known = written.get(prefix).map_or("", String::as_str);
            if known != uri {
                let name =
                    if prefix.is_empty() { XMLNS.into() } else { format!("{XMLNS}:{prefix}") };
                push_attribute(out, &name, uri, ">");
            }
        }
        for (name, value) in plain {
            push_attribute(out, name, value, ">");
        }
        out.push('>');
        for held in &self.content {
            match held {
                Content::Element(child) => child.write_canonical(out, &spaces, &spaces),
                Content::Text(text) | Content::Data(text) => push_text(out, text),
            }
        }
        push_end(out, &self.tag);
    }
}

fn allowed(held: char) -> bool {
    matches!(held, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..)
}

fn push_end(out: &mut String, tag: &str) {
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

/// An attribute with its value escaped; Canonical XML leaves `>` as it is and lxml does not.
fn push_attribute(out: &mut String, name: &str, value: &str, greater: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for held in value.chars() {
        match held {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str(greater),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            held => out.push(held),
        }
    }
    out.push('"');
}

fn push_text(out: &mut String, text: &str) {
    for held in text.chars() {
        match held {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            held => out.push(held),
        }
    }
}

fn push_data(out: &mut String, text: &str) {
    out.push_str("<![CDATA[");
    out.push_str(&text.replace("]]>", "]]]]><![CDATA[>"));
    out.push_str("]]>");
}

#[cfg(test)]
mod tests {
    use super::*;

    const DS: &str = "http://www.w3.org/2000/09/xmldsig#";

    #[test]
    fn a_document_reads_back_as_it_was_written() {
        let held = Element::new("factura").with("id", "comprobante").holding([
            Element::leaf("razon", "Ana & <Hijos> \"Ñ\""),
            Element::new("vacio"),
            Element::data("comprobante", "<a>]]></a>"),
        ]);
        let document = held.document().unwrap();
        let read = Element::parse(&document).unwrap();
        assert_eq!(read.text_at("razon"), "Ana & <Hijos> \"Ñ\"");
        assert_eq!(read.text_at("comprobante"), "<a>]]></a>");
        assert_eq!(read.attribute("id"), Some("comprobante"));
        assert!(document.contains("<vacio/>"));
    }

    #[test]
    fn a_subtree_in_canonical_form_carries_the_namespaces_in_scope_sorted() {
        let held = Element::new("ds:KeyInfo")
            .with("URI", "a\"b")
            .with("Id", "k")
            .holding([Element::new("ds:X509Data").with("xmlns:ds", DS)]);
        let written = held.canonical(&[("etsi", "http://uri"), ("ds", DS)]);
        assert_eq!(
            String::from_utf8(written).unwrap(),
            format!(
                "<ds:KeyInfo xmlns:ds=\"{DS}\" xmlns:etsi=\"http://uri\" Id=\"k\" \
                 URI=\"a&quot;b\"><ds:X509Data></ds:X509Data></ds:KeyInfo>"
            )
        );
    }

    #[test]
    fn what_xml_cannot_carry_is_refused() {
        assert!(Element::leaf("a", "uno\u{1}").document().is_err());
        assert!(Element::leaf("a", "tab\ty salto\n").document().is_ok());
        assert!(Element::parse("<a><b></a>").is_err());
    }

    #[test]
    fn a_document_nests_as_deep_as_it_may_and_no_more() {
        let nested = |depth: usize| "<a>".repeat(depth) + &"</a>".repeat(depth);
        assert!(Element::parse(&nested(MOST_DEPTH)).is_ok());
        assert!(Element::parse(&nested(MOST_DEPTH + 1)).is_err());
        assert!(Element::parse(&nested(100_000)).is_err());
    }

    #[test]
    fn a_path_finds_every_element_at_its_end() {
        let held = Element::parse("<r><a><b>1</b></a><a><b> 2 </b><b>3</b></a></r>").unwrap();
        let texts: Vec<_> = held.all("a/b").iter().map(|found| found.text()).collect();
        assert_eq!(texts, ["1", " 2 ", "3"]);
        assert_eq!(held.text_at("a/b"), "1");
        assert_eq!(held.text_at("a/c"), "");
        assert_eq!(held.deep_all("b").len(), 3);
    }
}
