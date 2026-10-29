//! Conservative recovery of fully closed keyword items from a broken packet.
//! This is only a read path; recovered XML is never considered mergeable.

use std::collections::HashSet;

use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;

use crate::keyword::Keyword;
use crate::parse::{DC_NS, LIGHTROOM_NS, RDF_NS, XmpKeywords};

const MAX_EVENTS: usize = 1_000_000;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Other,
    Rdf,
    Description,
    Flat,
    Hierarchy,
    FlatContainer,
    HierarchyContainer,
    FlatItem,
    HierarchyItem,
}

fn is_name(resolved: &ResolveResult<'_>, local: &[u8], namespace: &str, name: &[u8]) -> bool {
    matches!(resolved, ResolveResult::Bound(ns) if ns.0 == namespace.as_bytes()) && local == name
}

fn classify(parent: Option<Kind>, resolved: &ResolveResult<'_>, local: &[u8]) -> Kind {
    if is_name(resolved, local, RDF_NS, b"RDF") {
        Kind::Rdf
    } else if parent == Some(Kind::Rdf) && is_name(resolved, local, RDF_NS, b"Description") {
        Kind::Description
    } else if parent == Some(Kind::Description) && is_name(resolved, local, DC_NS, b"subject") {
        Kind::Flat
    } else if parent == Some(Kind::Description)
        && is_name(resolved, local, LIGHTROOM_NS, b"hierarchicalSubject")
    {
        Kind::Hierarchy
    } else if parent == Some(Kind::Flat) && is_container(resolved, local) {
        Kind::FlatContainer
    } else if parent == Some(Kind::Hierarchy) && is_container(resolved, local) {
        Kind::HierarchyContainer
    } else if parent == Some(Kind::FlatContainer) && is_name(resolved, local, RDF_NS, b"li") {
        Kind::FlatItem
    } else if parent == Some(Kind::HierarchyContainer) && is_name(resolved, local, RDF_NS, b"li") {
        Kind::HierarchyItem
    } else {
        Kind::Other
    }
}

fn is_container(resolved: &ResolveResult<'_>, local: &[u8]) -> bool {
    is_name(resolved, local, RDF_NS, b"Bag")
        || is_name(resolved, local, RDF_NS, b"Seq")
        || is_name(resolved, local, RDF_NS, b"Alt")
}

struct PendingItem {
    kind: Kind,
    value: String,
    valid: bool,
}

/// Returns only keywords whose `rdf:li` closing tag was seen before the first
/// structural failure. An invalid entity drops its item but not later items;
/// namespace resolution must succeed at every step.
pub(crate) fn salvage_keywords(packet: &str) -> XmpKeywords {
    let mut reader = NsReader::from_str(packet);
    reader.config_mut().check_end_names = true;
    let mut stack = Vec::new();
    let mut pending: Option<PendingItem> = None;
    let mut keywords = XmpKeywords::default();
    let mut flat_seen = HashSet::new();
    let mut hierarchical_seen = HashSet::new();

    for _ in 0..MAX_EVENTS {
        let (resolved, event) = match reader.read_resolved_event() {
            Ok(event) => event,
            Err(_) => break,
        };
        match event {
            Event::Start(start) => {
                if stack.len() >= MAX_DEPTH || matches!(resolved, ResolveResult::Unknown(_)) {
                    break;
                }
                let parent = stack.last().copied();
                let kind = classify(parent, &resolved, start.local_name().as_ref());
                if matches!(parent, Some(Kind::FlatItem | Kind::HierarchyItem)) {
                    if let Some(item) = &mut pending {
                        item.valid = false;
                    }
                }
                if matches!(kind, Kind::FlatItem | Kind::HierarchyItem) {
                    pending = Some(PendingItem {
                        kind,
                        value: String::new(),
                        valid: true,
                    });
                }
                stack.push(kind);
            }
            Event::Empty(_) => {
                if matches!(resolved, ResolveResult::Unknown(_)) {
                    break;
                }
                if matches!(stack.last(), Some(Kind::FlatItem | Kind::HierarchyItem)) {
                    if let Some(item) = &mut pending {
                        item.valid = false;
                    }
                }
            }
            Event::End(_) => {
                let Some(kind) = stack.pop() else {
                    break;
                };
                if matches!(kind, Kind::FlatItem | Kind::HierarchyItem) {
                    if let Some(item) = pending
                        .take()
                        .filter(|item| item.valid && item.kind == kind)
                    {
                        let keyword = match kind {
                            Kind::FlatItem => Keyword::flat(&item.value),
                            Kind::HierarchyItem => Keyword::hierarchical(&item.value),
                            _ => None,
                        };
                        if let Some(keyword) = keyword {
                            match kind {
                                Kind::FlatItem
                                    if flat_seen.insert(keyword.normalized_value.clone()) =>
                                {
                                    keywords.flat.push(keyword);
                                }
                                Kind::HierarchyItem
                                    if hierarchical_seen
                                        .insert(keyword.normalized_value.clone()) =>
                                {
                                    keywords.hierarchical.push(keyword);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            Event::Text(text) => {
                if let Some(item) = &mut pending {
                    if matches!(stack.last(), Some(Kind::FlatItem | Kind::HierarchyItem)) {
                        match text.xml_content() {
                            Ok(value) => item.value.push_str(&value),
                            Err(_) => item.valid = false,
                        }
                    }
                }
            }
            Event::CData(text) => {
                if let Some(item) = &mut pending {
                    if matches!(stack.last(), Some(Kind::FlatItem | Kind::HierarchyItem)) {
                        match text.xml_content() {
                            Ok(value) => item.value.push_str(&value),
                            Err(_) => item.valid = false,
                        }
                    }
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(item) = &mut pending {
                    if matches!(stack.last(), Some(Kind::FlatItem | Kind::HierarchyItem)) {
                        match reference.decode() {
                            Ok(name) => match resolve_reference(&name) {
                                Some(character) => item.value.push(character),
                                None => item.valid = false,
                            },
                            Err(_) => item.valid = false,
                        }
                    }
                }
            }
            Event::DocType(_) => return XmpKeywords::default(),
            Event::Eof => break,
            _ => {}
        }
    }
    keywords
}

fn resolve_reference(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = if let Some(digits) = name.strip_prefix("#x") {
                if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                    return None;
                }
                u32::from_str_radix(digits, 16).ok()?
            } else {
                let digits = name.strip_prefix('#')?;
                if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
                    return None;
                }
                digits.parse::<u32>().ok()?
            };
            let character = char::from_u32(number)?;
            (matches!(character, '\t' | '\n' | '\r')
                || (character >= ' ' && !matches!(character, '\u{fffe}' | '\u{ffff}')))
            .then_some(character)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_reference;

    #[test]
    fn only_xml_character_references_are_accepted() {
        assert_eq!(resolve_reference("amp"), Some('&'));
        assert_eq!(resolve_reference("#x26"), Some('&'));
        assert_eq!(resolve_reference("#38"), Some('&'));
        for invalid in ["xxe", "#x+41", "#+65", "#x0", "#xFFFE", "#65535"] {
            assert_eq!(resolve_reference(invalid), None, "{invalid}");
        }
    }
}
