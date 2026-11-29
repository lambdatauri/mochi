-- Animal trigger version 2 (mochi-core::scene::ANIMAL_TRIGGER_VERSION, ADR
-- 0029) adds prompts and per-prompt cutoffs. Clear every stored candidate
-- flag so the next backfill recomputes it from the stored embedding; results
-- of earlier detections are kept.
UPDATE asset_embeddings SET animal_candidate = NULL WHERE animal_candidate IS NOT NULL;
