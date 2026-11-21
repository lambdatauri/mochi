# ADR 0035: Open chosen images in Lightroom Classic or LightCraft

Status: accepted for implementation (owner request, 2026-11-20). Built and tested under Linux with the same fakes as ADR 0030 and ADR 0033; not yet tried against a live editor. Amends plan §1.2, §2.4, and §7.3.

## Context

ADR 0030 and ADR 0033 hand a whole group to Lightroom Classic or LightCraft. Owners also want to send one photo, or a few selected in the grid, without first making a group for them.

## Decision

- **Right-click menu.** A tile's right-click menu in the Library, Processed, and group grids offers **Open in Lightroom Classic** and **Open in LightCraft**, each under the same conditions as the group buttons: Lightroom Classic when it runs here (natively, or under Wine once set up), LightCraft when it is installed. On a tile inside a multi-photo selection they act on the selection (**Open N images in …**), as **Analyze** does.
- **Same handoff, fixed name.** The chosen images are handed off exactly as a group is: each image's online copies in folder-and-path order, offline and missing images counted and reported in the toast. They join a collection (Lightroom Classic) or album (LightCraft) named **Opened from Mochi** inside the `Mochi` set or folder, created when missing and reused afterwards, so repeated opens collect there and nothing is added twice. The Lightroom plug-in needs no change: its handoff carries this name in place of a group name, under a fresh id per request so a request written while another is pending does not replace it.
- **New commands.** `open_assets_in_lightroom(ids)` and `open_assets_in_lightcraft(ids, request)`, limited to 10,000 images like group edits. LightCraft progress events carry the interface's `request` id in place of a group id. The interface shows progress and **Stop sending** in a toast, and runs one handoff at a time.

## Consequences

- A user group named "Opened from Mochi" shares that collection or album.
- Images removed from the selection later stay in the collection or album; it only grows, as group collections do.
