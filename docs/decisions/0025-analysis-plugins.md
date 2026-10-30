# ADR 0025: Analysis plugins

Status: accepted.

## Context

The owner photographs auroras and wants their colour tagged. The `loupe-photo-v3` analysis recognizes an aurora reliably but never says which colour it is. Asking the main prompt for more detail would change every analysis key and invalidate the whole library. An experiment outside the repository (kept with the owner's private data) compared ways of asking:

- Plain yes/no answers from Bonsai over-claimed shapes. Reading the probability of `true` from the token log-probabilities and applying a per-question cutoff made the answers usable.
- Against Codex reference labels on 98 images, then on a separate 42-image sample from two other nights chosen to include red auroras: aurora presence, green, and red reached AUC 1.00 at the cutoffs below. Purple was confused with red, and the shape questions (rays, curtain, band, diffuse) did not hold their cutoffs on the second sample.
- OneJev 1.6 4B, a decision model, was no better overall and needs a patched GGUF on the pinned runtime, so Bonsai stays the only model.

The owner wants this as a general mechanism: a first detection triggers a specialised follow-up. A moon in the photo, for example, can be tagged with its phase computed from the capture time.

## Decision

- An **analysis plugin** is a built-in follow-up that runs on an image after its analysis, when the current analysis tags trigger it. `mochi-core::plugins` holds the registry. Each plugin has an id, a result version, trigger words matched against the current AI tags, and a kind:
  - **Question plugin:** a fixed set of yes/no questions asked of the active model in one request. The probability of `true` per question comes from the token log-probabilities at the start of each JSON value. Tags come from per-question cutoffs.
  - **Computed plugin:** a pure function of stored metadata. It needs no model and no job.
- The first plugins are:
  - `aurora` (question plugin): triggers on a tag containing `aurora`, `northern light`, or `southern light`. It asks the experiment's ten questions byte-for-byte, because the probabilities depend on the whole question set. It tags `green aurora` at P ≥ 0.5 and `red aurora` at P ≥ 0.08, both only when P(aurora) ≥ 0.5. The other answers are stored but produce no tags.
  - `moon` (computed plugin): triggers on a tag containing the word `moon`. It computes the Moon's elongation from the capture time with the low-precision Meeus phase-angle series, and tags one of eight phases: `new moon`, `waxing crescent`, `first quarter`, `waxing gibbous`, `full moon`, `waning gibbous`, `last quarter`, `waning crescent`. Images without a capture time get no phase.
- `plugin_results (asset, plugin, result version, model identity)` stores **scores, not tags**: the per-question probabilities, or the moon elongation. Tags are derived when the projection is built, so a cutoff change applies to stored results without running the model again. The result version changes only when the questions or the computation change. The model identity is empty for computed plugins.
- In the §6.5 projection, plugin tags join the current analysis's AI tags. They are subject to `map`, `block`, and per-image removal, and user edits win. They count only while their plugin is enabled, the current analysis still triggers it, and the result has the plugin's current result version.
- Recording an analysis computes triggered computed plugins in the same transaction. In the same transaction it also queues one persisted `ai_plugin` job for each triggered question plugin that has no result for the active model. The job runs on its own worker with concurrency 1, and pauses and cancels together with AI analysis. It shares the single `llama-server`; requests are serialized by the inference service.
- Settings → AI lists each plugin with an on/off switch (on by default), what it tags, and how many images have results. **Run on analyzed images** queues the plugin for every image whose current analysis triggers it and has no result. Turning a plugin off or on re-projects the images that have its results. Adding or changing a plugin never queues work by itself.
- Plugins are compiled into Mochi. Mochi loads no third-party plugin code.

## Consequences

- An aurora image costs one more model request (~3–4 s on CUDA, more on CPU), only when its analysis tags an aurora.
- The camera clock has no time zone, so the moon phase may be off by up to about seven degrees of elongation. A photo taken right at a phase boundary can get the neighbouring name.
- Triggers read only AI tags. A user-added `aurora` tag does not run the plugin.
- Plugin tags have the AI origin, so they export to XMP as `Mochi|AI|<tag>`. The detail panel does not yet show which plugin produced a tag.
- The aurora cutoffs come from two nights in one location, labelled by a cloud model the owner chose as reference. They should be re-checked against the owner's own labels when more nights are available. A trained shape classifier is future work.
