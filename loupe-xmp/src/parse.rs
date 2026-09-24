//! Keyword extraction from one XMP packet. Properties are matched by namespace
//! URI, never by prefix, because prefixes are chosen freely by each writer.

use std::collections::HashSet;

use roxmltree::{Document, Node, ParsingOptions};

use crate::XmpError;
use crate::keyword::Keyword;

pub const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
pub const LIGHTROOM_NS: &str = "http://ns.adobe.com/lightroom/1.0/";

/// Largest sidecar or embedded packet accepted. Lightroom sidecars with long
/// develop histories stay far below this.
pub const MAX_PACKET_BYTES: u64 = 16 * 1024 * 1024;

const MAX_NODES: u32 = 1_000_000;

/// Keywords from one packet, deduplicated by search key in document order.
/// The first spelling of each key is kept.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct XmpKeywords {
    /// `dc:subject` entries.
    pub flat: Vec<Keyword>,
    /// `lr:hierarchicalSubject` entries.
    pub hierarchical: Vec<Keyword>,
}

/// A packet could only be partially read. It must never be used for write-back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum XmpDiagnostic {
    Malformed,
    NotUtf8,
    EntityForbidden,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedXmp {
    pub keywords: XmpKeywords,
    pub diagnostic: Option<XmpDiagnostic>,
}

/// Import complete, readable items from a malformed packet without treating
/// it as safely mergeable. DTDs and entity declarations are never salvaged.
pub fn parse_keywords_with_salvage(packet: &[u8]) -> Result<ParsedXmp, XmpError> {
    if packet.len() as u64 > MAX_PACKET_BYTES {
        return Err(XmpError::TooLarge {
            limit: MAX_PACKET_BYTES,
        });
    }
    if contains_forbidden_declaration(packet) {
        return Err(XmpError::DtdForbidden);
    }
    match parse_keywords(packet) {
        Ok(keywords) => Ok(ParsedXmp {
            keywords,
            diagnostic: None,
        }),
        Err(error) => {
            let diagnostic = match &error {
                XmpError::Malformed => XmpDiagnostic::Malformed,
                XmpError::NotUtf8 => XmpDiagnostic::NotUtf8,
                XmpError::EntityForbidden => XmpDiagnostic::EntityForbidden,
                _ => return Err(error),
            };
            let trimmed = trim_packet(packet);
            let valid_prefix = match std::str::from_utf8(trimmed) {
                Ok(text) => text,
                Err(utf8_error) => std::str::from_utf8(&trimmed[..utf8_error.valid_up_to()])
                    .expect("valid_up_to ends at a character boundary"),
            };
            let keywords = crate::salvage::salvage_keywords(valid_prefix);
            if keywords.flat.is_empty() && keywords.hierarchical.is_empty() {
                return Err(error);
            }
            Ok(ParsedXmp {
                keywords,
                diagnostic: Some(diagnostic),
            })
        }
    }
}

/// Parse keywords from a UTF-8 XMP packet. Trailing NUL padding and a UTF-8
/// byte-order mark are tolerated; any DTD or entity declaration is refused.
pub fn parse_keywords(packet: &[u8]) -> Result<XmpKeywords, XmpError> {
    if packet.len() as u64 > MAX_PACKET_BYTES {
        return Err(XmpError::TooLarge {
            limit: MAX_PACKET_BYTES,
        });
    }
    let packet = trim_packet(packet);
    if packet.is_empty() {
        return Err(XmpError::Empty);
    }
    let text = std::str::from_utf8(packet).map_err(|_| XmpError::NotUtf8)?;
    // Defense in depth: the parser also refuses DTDs, but never hand it one.
    if contains_forbidden_declaration(packet) {
        return Err(XmpError::DtdForbidden);
    }
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
    };
    let document = Document::parse_with_options(text, options).map_err(|error| match error {
        roxmltree::Error::DtdDetected => XmpError::DtdForbidden,
        roxmltree::Error::UnknownEntityReference(..) => XmpError::EntityForbidden,
        roxmltree::Error::NodesLimitReached
        | roxmltree::Error::AttributesLimitReached
        | roxmltree::Error::NamespacesLimitReached => XmpError::ComplexityLimit,
        _ => XmpError::Malformed,
    })?;

    if !document
        .descendants()
        .any(|node| is_element(node, RDF_NS, "RDF"))
    {
        return Err(XmpError::MissingRdf);
    }

    let mut keywords = XmpKeywords::default();
    let mut seen_flat = HashSet::new();
    let mut seen_hierarchical = HashSet::new();
    for property in document.descendants().filter(|node| {
        node.is_element()
            && node.parent_element().is_some_and(|parent| {
                is_element(parent, RDF_NS, "Description")
                    && parent
                        .parent_element()
                        .is_some_and(|grandparent| is_element(grandparent, RDF_NS, "RDF"))
            })
    }) {
        if is_element(property, DC_NS, "subject") {
            let items = container_items(property);
            for keyword in items.iter().filter_map(|value| Keyword::flat(value)) {
                if seen_flat.insert(keyword.normalized_value.clone()) {
                    keywords.flat.push(keyword);
                }
            }
        } else if is_element(property, LIGHTROOM_NS, "hierarchicalSubject") {
            let items = container_items(property);
            for keyword in items
                .iter()
                .filter_map(|value| Keyword::hierarchical(value))
            {
                if seen_hierarchical.insert(keyword.normalized_value.clone()) {
                    keywords.hierarchical.push(keyword);
                }
            }
        }
    }
    Ok(keywords)
}

fn contains_forbidden_declaration(packet: &[u8]) -> bool {
    [b"<!DOCTYPE".as_slice(), b"<!ENTITY".as_slice()]
        .iter()
        .any(|marker| {
            packet
                .windows(marker.len())
                .any(|window| window.eq_ignore_ascii_case(marker))
        })
}

fn trim_packet(packet: &[u8]) -> &[u8] {
    let packet = packet.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(packet);
    let end = packet
        .iter()
        .rposition(|&byte| !(byte == 0 || byte.is_ascii_whitespace()))
        .map_or(0, |last| last + 1);
    let start = packet[..end]
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(end);
    &packet[start..end]
}

fn is_element(node: Node<'_, '_>, namespace: &str, name: &str) -> bool {
    node.is_element()
        && node.tag_name().namespace() == Some(namespace)
        && node.tag_name().name() == name
}

/// Text of each `rdf:li` in the property's `rdf:Bag`, `rdf:Seq`, or `rdf:Alt`.
fn container_items(property: Node<'_, '_>) -> Vec<String> {
    property
        .children()
        .filter(|node| {
            is_element(*node, RDF_NS, "Bag")
                || is_element(*node, RDF_NS, "Seq")
                || is_element(*node, RDF_NS, "Alt")
        })
        .flat_map(|container| container.children())
        .filter(|node| is_element(*node, RDF_NS, "li"))
        .map(|item| {
            item.children()
                .filter(Node::is_text)
                .filter_map(|text| text.text())
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{MAX_PACKET_BYTES, XmpDiagnostic, parse_keywords, parse_keywords_with_salvage};
    use crate::XmpError;

    const LIGHTROOM: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Exposure2012="+0.35">
   <dc:subject>
    <rdf:Bag>
     <rdf:li>Paris</rdf:li>
     <rdf:li>Café</rdf:li>
     <rdf:li>Rock &amp; Roll</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <lr:hierarchicalSubject>
    <rdf:Bag>
     <rdf:li>Places|France|Paris</rdf:li>
    </rdf:Bag>
   </lr:hierarchicalSubject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    fn displays(keywords: &[crate::Keyword]) -> Vec<&str> {
        keywords
            .iter()
            .map(|keyword| keyword.display_value.as_str())
            .collect()
    }

    #[test]
    fn imports_flat_and_hierarchical_keywords() {
        let keywords = parse_keywords(LIGHTROOM.as_bytes()).expect("parse");
        assert_eq!(displays(&keywords.flat), ["Paris", "Café", "Rock & Roll"]);
        assert_eq!(keywords.flat[1].normalized_value, "café");
        assert_eq!(keywords.hierarchical.len(), 1);
        assert_eq!(
            keywords.hierarchical[0].hierarchy,
            ["Places", "France", "Paris"]
        );
        assert_eq!(
            keywords.hierarchical[0].normalized_value,
            "places|france|paris"
        );
    }

    #[test]
    fn matches_namespace_uris_not_prefixes() {
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <r:Description
    xmlns:subjects="http://purl.org/dc/elements/1.1/"
    xmlns:hier="http://ns.adobe.com/lightroom/1.0/"
    xmlns:dc="http://example.com/not-dublin-core/"
    xmlns:lr="http://example.com/not-lightroom/">
   <subjects:subject><r:Bag><r:li>Kept</r:li></r:Bag></subjects:subject>
   <hier:hierarchicalSubject><r:Bag><r:li>A|B</r:li></r:Bag></hier:hierarchicalSubject>
   <dc:subject><r:Bag><r:li>Wrong namespace</r:li></r:Bag></dc:subject>
   <lr:hierarchicalSubject><r:Bag><r:li>Wrong|Namespace</r:li></r:Bag></lr:hierarchicalSubject>
  </r:Description>
 </r:RDF>
</x:xmpmeta>"#;
        let keywords = parse_keywords(packet.as_bytes()).expect("parse");
        assert_eq!(displays(&keywords.flat), ["Kept"]);
        assert_eq!(displays(&keywords.hierarchical), ["A|B"]);
    }

    #[test]
    fn deduplicates_by_search_key_keeping_first_spelling() {
        let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/">
   <dc:subject><rdf:Bag>
    <rdf:li>Street Photography</rdf:li>
    <rdf:li>street   photography</rdf:li>
    <rdf:li> STREET PHOTOGRAPHY </rdf:li>
    <rdf:li></rdf:li>
    <rdf:li>Été</rdf:li>
    <rdf:li>ÉTÉ</rdf:li>
   </rdf:Bag></dc:subject>
   <lr:hierarchicalSubject><rdf:Bag>
    <rdf:li>Places|France|Paris</rdf:li>
    <rdf:li>places|FRANCE|paris</rdf:li>
    <rdf:li>Places|France</rdf:li>
    <rdf:li>|</rdf:li>
   </rdf:Bag></lr:hierarchicalSubject>
  </rdf:Description>
</rdf:RDF>"#;
        let keywords = parse_keywords(packet.as_bytes()).expect("parse");
        assert_eq!(displays(&keywords.flat), ["Street Photography", "Été"]);
        assert_eq!(
            displays(&keywords.hierarchical),
            ["Places|France|Paris", "Places|France"]
        );
    }

    #[test]
    fn rdf_without_keywords_is_empty() {
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="3"/>
 </rdf:RDF>
</x:xmpmeta>"#;
        let keywords = parse_keywords(packet.as_bytes()).expect("parse");
        assert!(keywords.flat.is_empty());
        assert!(keywords.hierarchical.is_empty());
    }

    #[test]
    fn ignores_keywords_outside_direct_rdf_description() {
        let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
 xmlns:dc="http://purl.org/dc/elements/1.1/">
 <wrapper><rdf:Description><dc:subject><rdf:Bag><rdf:li>Wrong</rdf:li>
 </rdf:Bag></dc:subject></rdf:Description></wrapper>
</rdf:RDF>"#;
        let keywords = parse_keywords(packet.as_bytes()).unwrap();
        assert!(keywords.flat.is_empty());
    }

    #[test]
    fn rejects_empty_and_blank_packets() {
        for packet in [&b""[..], b"   \r\n\t", b"\0\0\0", b"\xEF\xBB\xBF \n"] {
            assert!(
                matches!(parse_keywords(packet), Err(XmpError::Empty)),
                "{packet:?}"
            );
        }
    }

    #[test]
    fn rejects_malformed_xml() {
        for packet in [
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
            "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"></rdf:Bag>",
            "<undeclared:RDF/>",
            "not xml at all",
        ] {
            assert!(
                matches!(parse_keywords(packet.as_bytes()), Err(XmpError::Malformed)),
                "{packet}"
            );
        }
    }

    #[test]
    fn rejects_xml_without_rdf() {
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><other/></x:xmpmeta>"#;
        assert!(matches!(
            parse_keywords(packet.as_bytes()),
            Err(XmpError::MissingRdf)
        ));
    }

    #[test]
    fn rejects_non_utf8_packets() {
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("<rdf:RDF/>".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(matches!(parse_keywords(&utf16), Err(XmpError::NotUtf8)));
        assert!(matches!(
            parse_keywords(b"<a>\xFF</a>"),
            Err(XmpError::NotUtf8)
        ));
    }

    #[test]
    fn rejects_dtd_and_entity_declarations() {
        let external = r#"<?xml version="1.0"?>
<!DOCTYPE x:xmpmeta [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<x:xmpmeta xmlns:x="adobe:ns:meta/">&xxe;</x:xmpmeta>"#;
        let internal = r#"<!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;">]>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">&lol2;</rdf:RDF>"#;
        let bare_doctype = r#"<!DOCTYPE rdf:RDF SYSTEM "http://example.com/x.dtd">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/>"#;
        let entity_only = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><!-- <!ENTITY x "y"> --></rdf:RDF>"#;
        for packet in [external, internal, bare_doctype, entity_only] {
            assert!(
                matches!(
                    parse_keywords(packet.as_bytes()),
                    Err(XmpError::DtdForbidden)
                ),
                "{packet}"
            );
        }
    }

    #[test]
    fn rejects_undeclared_entity_references() {
        let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
   <dc:subject><rdf:Bag><rdf:li>&xxe;</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
</rdf:RDF>"#;
        assert!(matches!(
            parse_keywords(packet.as_bytes()),
            Err(XmpError::EntityForbidden)
        ));
    }

    #[test]
    fn tolerates_bom_and_nul_padding() {
        let mut packet = b"\xEF\xBB\xBF".to_vec();
        packet.extend_from_slice(LIGHTROOM.as_bytes());
        packet.extend_from_slice(b"\n   \0\0\0");
        let keywords = parse_keywords(&packet).expect("parse");
        assert_eq!(keywords.flat.len(), 3);
    }

    #[test]
    fn rejects_oversized_packets() {
        let packet = vec![b' '; usize::try_from(MAX_PACKET_BYTES).expect("fits") + 1];
        assert!(matches!(
            parse_keywords(&packet),
            Err(XmpError::TooLarge { .. })
        ));
    }

    #[test]
    fn salvages_only_closed_items_before_truncation() {
        let packet = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:subject><rdf:Bag><rdf:li>First</rdf:li><rdf:li>Incomple"#;
        let parsed = parse_keywords_with_salvage(packet).unwrap();
        assert_eq!(parsed.diagnostic, Some(XmpDiagnostic::Malformed));
        assert_eq!(displays(&parsed.keywords.flat), ["First"]);
    }

    #[test]
    fn salvage_skips_bad_entities_and_wrong_namespaces() {
        let packet = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:fake="http://example.com/not-dc/">
  <fake:subject><rdf:Bag><rdf:li>Wrong</rdf:li></rdf:Bag></fake:subject>
  <dc:subject><rdf:Bag><rdf:li>Good</rdf:li><rdf:li>&xxe;</rdf:li>
   <rdf:li>Last</rdf:li></rdf:Bag></dc:subject>
 </rdf:Description></rdf:RDF>"#;
        let parsed = parse_keywords_with_salvage(packet).unwrap();
        assert_eq!(parsed.diagnostic, Some(XmpDiagnostic::EntityForbidden));
        assert_eq!(displays(&parsed.keywords.flat), ["Good", "Last"]);
    }

    #[test]
    fn salvage_rejects_dtd_even_after_a_complete_item() {
        let mut packet = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:subject><rdf:Bag><rdf:li>Good</rdf:li></rdf:Bag></dc:subject>"#
            .to_vec();
        packet.extend_from_slice(b"<!DOCTYPE x [<!ENTITY xxe SYSTEM 'file:///secret'>]>");
        packet.push(0xff);
        assert!(matches!(
            parse_keywords_with_salvage(&packet),
            Err(XmpError::DtdForbidden)
        ));
    }

    #[test]
    fn salvages_utf8_prefix_without_inventing_broken_text() {
        let mut packet = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:subject><rdf:Bag><rdf:li>Cafe</rdf:li><rdf:li>"#
            .to_vec();
        packet.push(0xff);
        let parsed = parse_keywords_with_salvage(&packet).unwrap();
        assert_eq!(parsed.diagnostic, Some(XmpDiagnostic::NotUtf8));
        assert_eq!(displays(&parsed.keywords.flat), ["Cafe"]);
    }

    #[test]
    fn every_truncated_prefix_imports_only_complete_leading_keywords() {
        let full = parse_keywords(LIGHTROOM.as_bytes()).unwrap();
        for length in 0..LIGHTROOM.len() {
            if let Ok(parsed) = parse_keywords_with_salvage(&LIGHTROOM.as_bytes()[..length]) {
                let flat = displays(&parsed.keywords.flat);
                let hierarchy = displays(&parsed.keywords.hierarchical);
                assert_eq!(flat, displays(&full.flat)[..flat.len()], "length {length}");
                assert_eq!(
                    hierarchy,
                    displays(&full.hierarchical)[..hierarchy.len()],
                    "length {length}"
                );
            }
        }
    }
}
