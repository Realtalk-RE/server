use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;

#[derive(Debug, Default)]
pub struct Element {
    pub namespace: String,
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |child| child.name == name)
    }

    pub fn within<'a>(
        &'a self,
        namespace: &'a str,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Element> {
        self.named(name)
            .filter(move |child| child.namespace == namespace)
    }

    pub fn child_text(&self, name: &str) -> String {
        self.children
            .iter()
            .rfind(|child| child.name == name)
            .map(|child| child.text.clone())
            .unwrap_or_default()
    }

    pub fn attribute(&self, name: &str) -> &str {
        self.attributes
            .iter()
            .rfind(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .unwrap_or_default()
    }
}

fn element(namespace: ResolveResult<'_>, start: &BytesStart<'_>) -> Option<Element> {
    let namespace = match namespace {
        ResolveResult::Bound(bound) => bound.0.to_string(),
        ResolveResult::Unbound => String::new(),
        ResolveResult::Unknown(prefix) => prefix.to_string(),
    };
    let mut attributes = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.ok()?;
        let value = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
        attributes.push((
            attribute.key.local_name().as_ref().to_string(),
            value.into_owned(),
        ));
    }
    Some(Element {
        namespace,
        name: start.local_name().as_ref().to_string(),
        attributes,
        ..Element::default()
    })
}

fn predefined_entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => None,
    }
}

pub fn parse_root(body: &[u8]) -> Option<Element> {
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut reader = NsReader::from_str(text);
    let mut open: Vec<Element> = Vec::new();
    loop {
        let (namespace, event) = reader.read_resolved_event().ok()?;
        let closed = match event {
            Event::Start(start) => {
                open.push(element(namespace, &start)?);
                None
            }
            Event::Empty(start) => Some(element(namespace, &start)?),
            Event::End(_) => Some(open.pop()?),
            Event::Text(content) => {
                if let Some(current) = open.last_mut() {
                    current.text.push_str(&content.xml10_content());
                }
                None
            }
            Event::CData(content) => {
                if let Some(current) = open.last_mut() {
                    current.text.push_str(&content.xml10_content());
                }
                None
            }
            Event::GeneralRef(reference) => {
                let character = match reference.resolve_char_ref().ok()? {
                    Some(character) => character,
                    None => predefined_entity(&reference.xml10_content())?,
                };
                if let Some(current) = open.last_mut() {
                    current.text.push(character);
                }
                None
            }
            Event::Decl(declaration) => {
                if let Some(encoding) = declaration.encoding()
                    && !encoding.ok()?.eq_ignore_ascii_case("utf-8")
                {
                    return None;
                }
                None
            }
            Event::Eof => return None,
            _ => None,
        };
        if let Some(finished) = closed {
            match open.last_mut() {
                Some(parent) => parent.children.push(finished),
                None => return Some(finished),
            }
        }
    }
}
