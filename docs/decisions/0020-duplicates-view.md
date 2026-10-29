# ADR 0020: Duplicates view and AppleDouble exclusion

Status: accepted.

## Context

The owner asked how to find duplicated files and for a section, shown only when duplicates exist, that says where each copy is. Mochi already models a duplicate as one logical image with several locations (plan §1.1). The dashboard reported them only as a count.

On the owner's library that count was 1,939 extra copies, but only two were real. The other 1,937 were macOS AppleDouble files (`._DSC04991.ARW`, 4 KB). macOS writes them beside each file on non-Apple volumes to hold Finder metadata. They matched the RAW extension filter and are byte-identical, so they formed one "image" with 1,938 locations.

## Decision

- `is_raw_candidate` rejects names starting with `._`. The next full scan of a folder marks the AppleDouble locations already indexed as missing, as for any file that is gone.
- `mochi-db::duplicate_page` lists logical images with more than one retained (not missing) location. It uses keyset pagination in discovery order and returns every retained location with its library folder, relative path, and availability. The first page carries a summary: duplicated images, extra copies, and the disk space they take.
- Locations of one image that share a file identity are hard links. They are labeled as such and count as one physical file in the space total.
- `list_duplicates` is a read-only command. The Duplicates sidebar entry appears only while the dashboard reports duplicate copies (or while it is open), and the view reloads when the copy counts change.
- Mochi still never deletes or moves a file. The view tells the user to remove copies in their file manager and rescan.

## Consequences

- AppleDouble locations remain in existing libraries until their folder is rescanned.
- Two files with identical content are always duplicates, even when the user keeps them on purpose, such as a backup on another drive. Excluding folders from the view is future work.
- Opening a location in the system file manager needs a platform adapter and a narrowly scoped command; it is future work.
