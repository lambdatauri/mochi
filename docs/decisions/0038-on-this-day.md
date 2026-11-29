# ADR 0038: On this day

Status: accepted for implementation (owner request, 2026-11-28). Built and tested on Linux with generated data. Amends plan §7.3.

## Context

The owner wants to see the photos taken on today's date in earlier years, and on any other day of the current month.

## Decision

- **New section.** **On this day** sits in the sidebar after Processed. It shows the day's photos grouped by year, newest year first. Each year is a strip of up to 12 thumbnails with "N years ago" and a photo count. **Show all** opens that year in the regular grid. A thumbnail opens the detail panel, and the viewer moves through that year's photos.
- **Choosing the day.** The day defaults to today. A picker lists every day of the current month, marking today, and **Today** returns to it. The frontend sends only the month and day. Rust rejects days that do not exist, accepting 29 February.
- **Which images.** Browsable RAW images with a capture time and at least one location that is not missing, in capture order within each year. Processed exports are left out, as in Sequences (ADR 0034), because they repeat their originals.
- **Reading the day.** LibRaw converts the camera's clock time to Unix time with the computer's time zone, so the day is read with SQLite's `localtime` modifier. A photo taken at 22:00 then stays on its own day instead of moving to the next UTC day.
- **No new storage.** The query `on_this_day(month, day)` scans `asset_raw_metadata` on each request, without an index. It returns asset ids per year, and tiles load through `list_assets_by_id`.

## Consequences

- If the computer's time zone changes after indexing, photos near midnight can move to a neighbouring day.
- The Library's year and month facets still read capture times as UTC, so for RAW files taken late in the evening they can disagree with this view. Moving both to one convention is a separate change.
- A full scan of the metadata table per request is fast enough for the 100,000-image target; add an expression index if it is not.
- New command: `on_this_day`.
