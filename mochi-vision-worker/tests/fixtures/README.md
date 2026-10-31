# Vision worker fixtures

Sample photographs from scikit-image 0.26.0 (`skimage.data`), resized with
Pillow's Lanczos filter to a 512-pixel long edge and saved as lossy WebP at
quality 80:

| File | Source | Licence |
|---|---|---|
| `astronaut.webp` | `skimage.data.astronaut()`, NASA Great Images | Public domain |
| `rocket.webp` | `skimage.data.rocket()`, SpaceX | Public domain |
| `coffee.webp` | `skimage.data.coffee()`, Rachel Michetti | CC0 |
| `chelsea.webp` | `skimage.data.chelsea()`, Stefan van der Walt | CC0 |

`reference.json` holds each file's image embedding from open_clip 3.3.0
`ViT-B-16-SigLIP2-256` (`webli`) in PyTorch 2.15, with open_clip's own
preprocessing, L2-normalized. These are the embeddings the scene-pack cutoffs
of ADR 0029 were measured with; `tests/parity.rs` checks the worker against
them.
