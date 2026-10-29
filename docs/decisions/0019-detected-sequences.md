# ADR 0019: Detected interval sequences

Status: accepted.

## Context

The owner shoots timelapses and asked for a section that lists each sequence and opens its photos. Cameras rarely record that a frame belongs to an interval sequence, but Loupe already stores each image's capture time, camera, lens, focal length, and shutter speed. A prototype on a 2,949-image library found 39 runs of at least 20 frames at a steady interval. It also showed two problems. Exposure ramps, such as 15 s growing to 25 s through dusk, split one session into several runs. Battery or card changes leave short pauses inside a sequence.

## Decision

- `loupe-core::sequences::detect_sequences` is a pure function over capture metadata. It sorts frames by camera, lens, focal length, and time. A run continues while the setup stays the same and each gap is 1–600 s and within 25% (at least 1 s) of the median of the previous five gaps, so a gradual ramp stays in one run.
- Two neighbouring runs with the same setup join when both have at least 5 frames, their intervals are within 2× of each other, and the pause between them is at most the larger of three intervals or 60 s. A pause is not counted as an interval. Joined runs with fewer than 20 frames are discarded.
- A sequence is identified by its first frame's asset id, and its cover is the middle frame. Only browsable images (at least one non-missing location) with a capture time take part.
- Sequences are derived on every request from `asset_raw_metadata`. There is no table, migration, or job. They follow indexing, removal, and re-attach automatically and can never be stale.
- Three read-only commands back the screen: `list_sequences`, `get_sequence` (summary plus frame ids in capture order), and `list_assets_by_id` (at most one page of tiles, in the given order). The Sequences screen pages frames from the id list. **Create group** reuses `create_group`, so tagging, analysis, and **Show in Library** work through groups (ADR 0008).

## Consequences

- Capture times have whole-second resolution, so sub-second bursts are never sequences. Sequences shot at 2 s intervals may be bracketing or bursts rather than timelapses; the screen calls them sequences, not timelapses.
- Detection reads every timed image on each list or open. This takes milliseconds for thousands of images; very large libraries may later need a cached projection invalidated by metadata writes.
- A sequence's id changes if an earlier frame is indexed later. An open sequence then reports that it is no longer detected and can be reopened from the list.
- The thresholds are constants. Making them adjustable, or recognizing camera interval-shooting metadata, is future work.
