//! Handing a group to Lightroom Classic by reference (ADR 0030).
//!
//! Mochi never touches a Lightroom catalog. It writes a handoff file naming
//! the group and, for each of its images, the original files Lightroom may
//! add in place; the Mochi plug-in inside Lightroom Classic reads it, adds
//! the photographs without copying or moving them, and gathers them in a
//! collection named after the group.
//!
//! The format is UTF-8 text, one record per line, with fields separated by
//! a tab (shown here as `→`):
//!
//! ```text
//! mochi-handoff→1
//! request→<uuid>
//! group→<uuid>→<group name>
//! photo→<asset uuid>→<path>
//! end
//! ```
//!
//! An image with several copies has one `photo` line per copy, in order of
//! preference; the plug-in uses a copy already in the catalog before adding
//! the first one that exists. `%`, tabs, line breaks, and other control
//! characters inside a field are written as `%XX`. The closing `end` line
//! lets the reader tell a complete file from a truncated one.

use std::fmt::Write as _;

use uuid::Uuid;

/// Bumped when a reader of the previous version could misread a file.
pub const HANDOFF_FORMAT_VERSION: u32 = 1;
/// Extension of handoff files in the handoff folder.
pub const HANDOFF_EXTENSION: &str = "mochihandoff";

/// One logical image and the native paths of its available copies, most
/// preferred first. Never empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandoffPhoto {
    pub asset_id: Uuid,
    pub paths: Vec<String>,
}

/// One request to open a group in Lightroom Classic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightroomHandoff {
    /// Distinguishes a newer request for the same group from the one the
    /// plug-in is processing, so it never deletes a request it has not read.
    pub request_id: Uuid,
    pub group_id: Uuid,
    pub group_name: String,
    pub photos: Vec<HandoffPhoto>,
}

impl LightroomHandoff {
    /// File name in the handoff folder. One per group, so a repeated request
    /// replaces a pending one instead of queueing a duplicate.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!("{}.{HANDOFF_EXTENSION}", self.group_id)
    }

    #[must_use]
    pub fn encode(&self) -> String {
        let mut text = format!("mochi-handoff\t{HANDOFF_FORMAT_VERSION}\n");
        let _ = writeln!(text, "request\t{}", self.request_id);
        let _ = writeln!(
            text,
            "group\t{}\t{}",
            self.group_id,
            escape(&self.group_name)
        );
        for photo in &self.photos {
            for path in &photo.paths {
                let _ = writeln!(text, "photo\t{}\t{}", photo.asset_id, escape(path));
            }
        }
        text.push_str("end\n");
        text
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character == '%' || character.is_control() && u32::from(character) < 0x80 {
            let _ = write!(escaped, "%{:02X}", u32::from(character));
        } else {
            escaped.push(character);
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: u128) -> Uuid {
        Uuid::from_u128(value)
    }

    pub(crate) fn fixture() -> LightroomHandoff {
        LightroomHandoff {
            request_id: id(1),
            group_id: id(2),
            group_name: "Iceland 100% \t aurora\nnight".to_owned(),
            photos: vec![
                HandoffPhoto {
                    asset_id: id(3),
                    paths: vec![
                        "/Volumes/Photos/2024/IMG_0001.CR3".to_owned(),
                        "/Users/ana/Backup/IMG_0001.CR3".to_owned(),
                    ],
                },
                HandoffPhoto {
                    asset_id: id(4),
                    paths: vec![r"D:\Fotos\Ñandú\DSC_0042.NEF".to_owned()],
                },
            ],
        }
    }

    #[test]
    fn encoding_matches_the_fixture_the_plug_in_tests_read() {
        let expected = include_str!("../../mochi-app/lightroom/tests/fixture.mochihandoff");
        assert_eq!(fixture().encode(), expected);
    }

    #[test]
    fn fields_never_contain_separators() {
        let encoded = escape("a\tb\nc\rd%e\u{7f}é");
        assert_eq!(encoded, "a%09b%0Ac%0Dd%25e%7Fé");
        assert!(!encoded.contains(['\t', '\n', '\r']));
    }

    #[test]
    fn one_file_per_group() {
        assert_eq!(
            fixture().file_name(),
            "00000000-0000-0000-0000-000000000002.mochihandoff"
        );
    }
}
