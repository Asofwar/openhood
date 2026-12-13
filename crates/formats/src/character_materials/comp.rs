//! Ordered XML templates referenced by CAS material and fabric presets.

use quick_xml::{
    escape::resolve_xml_entity,
    events::{BytesStart, Event},
    Reader, XmlVersion,
};

use super::Error;

/// An element of a COMP resource. Repeated children and attribute order are significant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompNode {
    pub tag: String,
    pub attributes: Vec<(String, String)>,
    /// Concatenated direct character data, excluding child elements and comments.
    pub text: String,
    pub children: Vec<CompNode>,
}

impl CompNode {
    /// Attribute names are case-sensitive, including variations in the same document.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Direct children of a given kind in the order used by the compositor.
    pub fn named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |child| child.tag == tag)
    }

    fn start(element: &BytesStart<'_>) -> Result<Self, Error> {
        let tag = std::str::from_utf8(element.name().as_ref())
            .map_err(|_| Error::Invalid("COMP tag"))?
            .to_owned();
        let mut attributes = Vec::new();
        for attribute in element.attributes() {
            let attribute = attribute.map_err(|_| Error::Invalid("COMP attribute"))?;
            let name = std::str::from_utf8(attribute.key.as_ref())
                .map_err(|_| Error::Invalid("COMP attribute name"))?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|_| Error::Invalid("COMP attribute value"))?;
            attributes.push((name.to_owned(), value.into_owned()));
        }
        Ok(Self {
            tag,
            attributes,
            text: String::new(),
            children: Vec::new(),
        })
    }
}

/// Reads one UTF-8 material document without evaluating expressions. The caller
/// selects its schema from the root tag (`complate` for templates, `preset` for instances).
pub fn parse_comp(xml: &[u8]) -> Result<CompNode, Error> {
    let xml = std::str::from_utf8(xml).map_err(|_| Error::Invalid("COMP UTF-8"))?;
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::<CompNode>::new();
    let mut root = None;
    loop {
        match reader
            .read_event()
            .map_err(|_| Error::Invalid("COMP XML"))?
        {
            Event::Start(element) => {
                if stack.len() >= 32 {
                    return Err(Error::Invalid("COMP XML nesting"));
                }
                if root.is_some() {
                    return Err(Error::Invalid("multiple COMP roots"));
                }
                stack.push(CompNode::start(&element)?);
            }
            Event::End(_) => {
                let node = stack.pop().ok_or(Error::Invalid("COMP close tag"))?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
            Event::Text(text) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(
                        &text
                            .xml10_content()
                            .map_err(|_| Error::Invalid("COMP text"))?,
                    );
                } else if !text.iter().all(u8::is_ascii_whitespace) {
                    return Err(Error::Invalid("COMP text outside root"));
                }
            }
            Event::CData(data) => {
                let node = stack
                    .last_mut()
                    .ok_or(Error::Invalid("COMP CDATA outside root"))?;
                node.text.push_str(
                    &data
                        .xml10_content()
                        .map_err(|_| Error::Invalid("COMP CDATA"))?,
                );
            }
            Event::GeneralRef(reference) => {
                let node = stack
                    .last_mut()
                    .ok_or(Error::Invalid("COMP reference outside root"))?;
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|_| Error::Invalid("COMP character reference"))?
                {
                    node.text.push(ch);
                } else {
                    let name = reference
                        .decode()
                        .map_err(|_| Error::Invalid("COMP reference"))?;
                    node.text.push_str(
                        resolve_xml_entity(&name).ok_or(Error::Invalid("unknown COMP entity"))?,
                    );
                }
            }
            Event::DocType(_) => return Err(Error::Invalid("COMP document type")),
            Event::Eof if stack.is_empty() => {
                return root.ok_or(Error::Invalid("missing COMP root"))
            }
            Event::Eof => return Err(Error::Invalid("unclosed COMP element")),
            _ => {}
        }
    }
}
