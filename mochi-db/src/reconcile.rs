//! Scan generations, verified-hash reuse, and source availability.
//!
//! A full scan is authoritative: it starts a new generation, every location it
//! observes is stamped with that generation, and finishing the scan marks the
//! rest missing. An unavailable source is marked offline instead, so its files
//! are never reported missing merely because the disk is disconnected.

use mochi_core::{
    ContentHash, FileLocatorFingerprint, HashRequest, HashedLocation, JobKind, LocationRepository,
    PathKey, ScanSummary,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use crate::{Database, DbError, sql_generation, sql_length, unix_nanos};

impl Database {
    /// Start an authoritative scan of an available source.
    pub fn begin_source_scan(&mut self, source_id: Uuid) -> Result<u64, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation: Option<i64> = transaction
            .query_row(
                "UPDATE library_sources SET scan_generation = scan_generation + 1, \
                 availability = 'online', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE id = ?1 RETURNING scan_generation",
                [source_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let generation = generation.ok_or(DbError::UnknownSource)?;
        transaction.commit()?;
        u64::try_from(generation).map_err(|_| DbError::InvalidStoredValue("scan_generation"))
    }

    /// Record that a scan saw a known location whose hash is still pending, so
    /// finishing the scan does not mark it missing. Returns whether it existed.
    pub fn touch_location(
        &mut self,
        source_id: Uuid,
        relative_path: &PathKey,
        generation: u64,
    ) -> Result<bool, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let asset_id: Option<String> = transaction
            .query_row(
                "UPDATE file_locations SET last_seen_generation = ?3, availability = 'online' \
                 WHERE source_id = ?1 AND relative_path_key = ?2 RETURNING asset_id",
                params![
                    source_id.to_string(),
                    relative_path.as_bytes(),
                    sql_generation(generation)?
                ],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(asset_id) = &asset_id {
            transaction.execute(
                "UPDATE content_assets SET orphaned_at = NULL, orphan_display_path = NULL WHERE id = ?1",
                [asset_id],
            )?;
        }
        transaction.commit()?;
        Ok(asset_id.is_some())
    }

    /// A previously verified hash for the same trustworthy physical file, or
    /// `None` when the file must be fully hashed.
    pub fn reusable_hash(
        &self,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, DbError> {
        let Some(identity) = &fingerprint.identity else {
            return Ok(None);
        };
        let (Ok(byte_length), Ok(modified_ns)) = (
            sql_length(fingerprint.byte_length),
            unix_nanos(fingerprint.modified_at),
        ) else {
            return Ok(None);
        };
        let digest: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT content_hash FROM location_hash_cache WHERE file_identity = ?1 \
                 AND byte_length = ?2 AND modified_ns = ?3 AND hash_algorithm = 'blake3'",
                params![identity.as_bytes(), byte_length, modified_ns],
                |row| row.get(0),
            )
            .optional()?;
        digest
            .map(|digest| {
                let digest: [u8; 32] = digest
                    .try_into()
                    .map_err(|_| DbError::InvalidStoredValue("location_hash_cache"))?;
                Ok(ContentHash::blake3(digest, fingerprint.byte_length))
            })
            .transpose()
    }

    /// The hash already verified for the retained location at `relative_path`
    /// when its recorded size and modification time still match. Used only
    /// for local disks whose file IDs cannot be trusted (ADR 0031).
    pub fn reusable_hash_at_path(
        &self,
        source_id: Uuid,
        relative_path: &PathKey,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, DbError> {
        if !fingerprint.reuse_by_path {
            return Ok(None);
        }
        let (Ok(byte_length), Ok(modified_ns)) = (
            sql_length(fingerprint.byte_length),
            unix_nanos(fingerprint.modified_at),
        ) else {
            return Ok(None);
        };
        let digest: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT a.content_hash FROM file_locations l \
                 JOIN content_assets a ON a.id = l.asset_id \
                 WHERE l.source_id = ?1 AND l.relative_path_key = ?2 \
                 AND l.byte_length = ?3 AND l.modified_ns = ?4 \
                 AND l.availability != 'missing' \
                 AND a.byte_length = ?3 AND a.hash_algorithm = 'blake3'",
                params![
                    source_id.to_string(),
                    relative_path.as_bytes(),
                    byte_length,
                    modified_ns
                ],
                |row| row.get(0),
            )
            .optional()?;
        digest
            .map(|digest| {
                let digest: [u8; 32] = digest
                    .try_into()
                    .map_err(|_| DbError::InvalidStoredValue("content_assets"))?;
                Ok(ContentHash::blake3(digest, fingerprint.byte_length))
            })
            .transpose()
    }

    /// Complete an authoritative scan: locations it did not observe become
    /// missing, and assets without any retained location become orphaned.
    /// Only the source's current generation may finish.
    pub fn finish_source_scan(
        &mut self,
        source_id: Uuid,
        generation: u64,
    ) -> Result<ScanSummary, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = source_id.to_string();
        let current = current_generation(&transaction, &source)?;
        if current != generation {
            return Err(DbError::StaleScan {
                scan: generation,
                current,
            });
        }
        let affected: Vec<String> = {
            let mut statement = transaction.prepare(
                "UPDATE file_locations SET availability = 'missing' \
                 WHERE source_id = ?1 AND last_seen_generation < ?2 \
                 AND availability != 'missing' RETURNING asset_id",
            )?;
            statement
                .query_map(params![source, sql_generation(generation)?], |row| {
                    row.get(0)
                })?
                .collect::<Result<_, _>>()?
        };
        let mut orphaned_assets = 0;
        let mut seen = std::collections::BTreeSet::new();
        for asset_id in &affected {
            if seen.insert(asset_id) && orphan_if_unretained(&transaction, asset_id)? {
                orphaned_assets += 1;
            }
        }
        transaction.commit()?;
        Ok(ScanSummary {
            missing_locations: affected.len() as u64,
            orphaned_assets,
        })
    }

    /// The source's root is unavailable: keep its locations as offline without
    /// marking any file missing. Advance the generation so the next rescan
    /// cannot reuse this completed offline scan's idempotency key.
    pub fn mark_source_offline(&mut self, source_id: Uuid) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = source_id.to_string();
        let updated = transaction.execute(
            "UPDATE library_sources SET availability = 'offline', \
             scan_generation = scan_generation + 1, \
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
            [&source],
        )?;
        if updated == 0 {
            return Err(DbError::UnknownSource);
        }
        transaction.execute(
            "UPDATE file_locations SET availability = 'offline' \
             WHERE source_id = ?1 AND availability = 'online'",
            [&source],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

impl LocationRepository for Database {
    type Error = DbError;

    fn begin_source_scan(&mut self, source_id: Uuid) -> Result<u64, DbError> {
        Database::begin_source_scan(self, source_id)
    }

    fn reusable_hash(
        &self,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, DbError> {
        Database::reusable_hash(self, fingerprint)
    }

    fn reusable_hash_at_path(
        &self,
        source_id: Uuid,
        relative_path: &PathKey,
        fingerprint: &FileLocatorFingerprint,
    ) -> Result<Option<ContentHash>, DbError> {
        Database::reusable_hash_at_path(self, source_id, relative_path, fingerprint)
    }

    fn register_hashed_location(&mut self, location: &HashedLocation<'_>) -> Result<Uuid, DbError> {
        Database::register_hashed_location(self, location)
    }

    fn touch_location(
        &mut self,
        source_id: Uuid,
        relative_path: &PathKey,
        generation: u64,
    ) -> Result<bool, DbError> {
        Database::touch_location(self, source_id, relative_path, generation)
    }

    /// Keyed by generation so every authoritative scan rehashes a file whose
    /// identity cannot be trusted, while a repeated scan step does not.
    fn enqueue_hash(&mut self, request: &HashRequest, now: i64) -> Result<Uuid, DbError> {
        if self.source(request.source_id)?.is_none() {
            return Err(DbError::UnknownSource);
        }
        let path_hex = hex(request.relative_path.as_bytes());
        let key = format!(
            "{}:{}:{}:{path_hex}",
            JobKind::FullFileHashing.as_str(),
            request.source_id,
            request.generation
        );
        let mut payload = serde_json::json!({
            "source_id": request.source_id.to_string(),
            "relative_path_key": path_hex,
            "display_path": request.display_path,
            "generation": request.generation,
        });
        if let Some(byte_length) = request.byte_length {
            payload["byte_length"] = byte_length.into();
        }
        let payload = payload.to_string();
        self.enqueue_job(JobKind::FullFileHashing, &key, &payload, now)
    }

    fn finish_source_scan(
        &mut self,
        source_id: Uuid,
        generation: u64,
    ) -> Result<ScanSummary, DbError> {
        Database::finish_source_scan(self, source_id, generation)
    }

    fn mark_source_offline(&mut self, source_id: Uuid) -> Result<(), DbError> {
        Database::mark_source_offline(self, source_id)
    }
}

/// Decode the payload of a claimed `full_file_hashing` job.
pub fn hash_request_from_payload(payload_json: &str) -> Result<HashRequest, DbError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        source_id: String,
        relative_path_key: String,
        display_path: String,
        generation: u64,
        #[serde(default)]
        byte_length: Option<u64>,
    }

    let payload: Payload = serde_json::from_str(payload_json)?;
    let relative_path = unhex(&payload.relative_path_key).ok_or(DbError::InvalidHashRequest)?;
    if relative_path.is_empty() {
        return Err(DbError::InvalidHashRequest);
    }
    Ok(HashRequest {
        source_id: Uuid::parse_str(&payload.source_id)?,
        relative_path: PathKey::from_bytes(relative_path),
        display_path: payload.display_path,
        generation: payload.generation,
        byte_length: payload.byte_length,
    })
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    bytes.iter().fold(
        String::with_capacity(bytes.len() * 2),
        |mut output, byte| {
            write!(output, "{byte:02x}").expect("writing to String cannot fail");
            output
        },
    )
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

fn current_generation(transaction: &Transaction<'_>, source: &str) -> Result<u64, DbError> {
    let generation: Option<i64> = transaction
        .query_row(
            "SELECT scan_generation FROM library_sources WHERE id = ?1",
            [source],
            |row| row.get(0),
        )
        .optional()?;
    let generation = generation.ok_or(DbError::UnknownSource)?;
    u64::try_from(generation).map_err(|_| DbError::InvalidStoredValue("scan_generation"))
}

/// Mark an asset orphaned when none of its locations is retained. Returns
/// whether it became orphaned now. Its preview and analysis remain available
/// for a matching location to reappear.
pub(crate) fn orphan_if_unretained(
    transaction: &Transaction<'_>,
    asset_id: &str,
) -> Result<bool, DbError> {
    Ok(transaction.execute(
        "UPDATE content_assets SET orphaned_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE id = ?1 AND orphaned_at IS NULL AND NOT EXISTS \
         (SELECT 1 FROM file_locations WHERE asset_id = ?1 AND availability != 'missing')",
        [asset_id],
    )? == 1)
}

#[cfg(test)]
mod tests {
    use mochi_core::ContentHash;
    use uuid::Uuid;

    use crate::test_support::{fingerprint, key, register, register_with, time};
    use mochi_core::{HashRequest, LocationRepository, ScanSummary};

    use crate::{Database, DbError, LibraryCounts, hash_request_from_payload};

    fn availability(database: &Database, source: Uuid, path: &str) -> String {
        database
            .connection
            .query_row(
                "SELECT availability FROM file_locations \
                 WHERE source_id = ?1 AND relative_path_key = ?2",
                rusqlite::params![source.to_string(), key(path).as_bytes()],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn is_orphaned(database: &Database, asset: Uuid) -> bool {
        database
            .connection
            .query_row(
                "SELECT orphaned_at IS NOT NULL FROM content_assets WHERE id = ?1",
                [asset.to_string()],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn verified_hash_is_reused_only_for_matching_identity_size_and_time() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let hash = ContentHash::blake3([5; 32], 12);
        let observed = fingerprint(Some(b"vol:ino:birth"), 12, time(10));
        register_with(&mut database, source, "a.raw", hash, &observed, 0);

        // A hard link or rename shares the physical identity.
        assert_eq!(database.reusable_hash(&observed).unwrap(), Some(hash));
        for changed in [
            fingerprint(Some(b"vol:ino:birth"), 13, time(10)),
            fingerprint(Some(b"vol:ino:birth"), 12, time(11)),
            fingerprint(Some(b"vol:ino:other-birth"), 12, time(10)),
            fingerprint(None, 12, time(10)),
        ] {
            assert_eq!(database.reusable_hash(&changed).unwrap(), None);
        }
    }

    #[test]
    fn hash_is_reused_by_path_only_for_matching_size_time_and_retained_location() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/disk"), "/disk").unwrap();
        let other = database.add_source(&key("/other"), "/other").unwrap();
        let hash = ContentHash::blake3([7; 32], 12);
        register_with(
            &mut database,
            source,
            "a.raw",
            hash,
            &fingerprint(None, 12, time(10)),
            0,
        );
        let path_only = |byte_length, seconds| {
            let mut observed = fingerprint(None, byte_length, time(seconds));
            observed.reuse_by_path = true;
            observed
        };
        let reused = |database: &Database,
                      source,
                      path: &str,
                      observed: mochi_core::FileLocatorFingerprint| {
            database
                .reusable_hash_at_path(source, &key(path), &observed)
                .unwrap()
        };

        assert_eq!(
            reused(&database, source, "a.raw", path_only(12, 10)),
            Some(hash)
        );
        assert_eq!(reused(&database, source, "a.raw", path_only(13, 10)), None);
        assert_eq!(reused(&database, source, "a.raw", path_only(12, 11)), None);
        assert_eq!(reused(&database, source, "b.raw", path_only(12, 10)), None);
        assert_eq!(reused(&database, other, "a.raw", path_only(12, 10)), None);
        // Network and FUSE fingerprints do not allow it.
        assert_eq!(
            reused(&database, source, "a.raw", fingerprint(None, 12, time(10))),
            None
        );

        // A location a complete scan did not find is not trusted again.
        let generation = database.begin_source_scan(source).unwrap();
        database.finish_source_scan(source, generation).unwrap();
        assert_eq!(reused(&database, source, "a.raw", path_only(12, 10)), None);
    }

    #[test]
    fn untrusted_fingerprints_are_never_cached() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database
            .add_source(&key("//nas/photos"), "//nas/photos")
            .unwrap();
        register(&mut database, source, "a.raw", 1, 0);
        let cached: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM location_hash_cache", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cached, 0);
    }

    #[test]
    fn rehash_with_new_content_replaces_cached_hash() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let identity: &[u8] = b"vol:ino:birth";
        let first = ContentHash::blake3([1; 32], 12);
        let second = ContentHash::blake3([2; 32], 12);
        register_with(
            &mut database,
            source,
            "a.dng",
            first,
            &fingerprint(Some(identity), 12, time(1)),
            0,
        );
        let edited = fingerprint(Some(identity), 12, time(2));
        assert_eq!(database.reusable_hash(&edited).unwrap(), None);
        register_with(&mut database, source, "a.dng", second, &edited, 0);
        assert_eq!(database.reusable_hash(&edited).unwrap(), Some(second));
        assert_eq!(
            database
                .reusable_hash(&fingerprint(Some(identity), 12, time(1)))
                .unwrap(),
            None
        );
    }

    #[test]
    fn full_scan_marks_unseen_locations_missing_and_keeps_remaining_copies() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let first_scan = database.begin_source_scan(source).unwrap();
        let shared = register(&mut database, source, "a.raw", 1, first_scan);
        register(&mut database, source, "copy-of-a.raw", 1, first_scan);
        let lone = register(&mut database, source, "b.raw", 2, first_scan);
        register(&mut database, source, "pending.raw", 3, first_scan);
        assert_eq!(
            database.finish_source_scan(source, first_scan).unwrap(),
            ScanSummary {
                missing_locations: 0,
                orphaned_assets: 0
            }
        );

        // Second scan: the copy of a.raw and b.raw were deleted; pending.raw
        // was seen but its rehash has not finished yet.
        let second_scan = database.begin_source_scan(source).unwrap();
        assert!(second_scan > first_scan);
        register(&mut database, source, "a.raw", 1, second_scan);
        assert!(
            database
                .touch_location(source, &key("pending.raw"), second_scan)
                .unwrap()
        );
        assert!(
            !database
                .touch_location(source, &key("new.raw"), second_scan)
                .unwrap()
        );
        assert_eq!(
            database.finish_source_scan(source, second_scan).unwrap(),
            ScanSummary {
                missing_locations: 2,
                orphaned_assets: 1
            }
        );
        assert_eq!(availability(&database, source, "copy-of-a.raw"), "missing");
        assert_eq!(availability(&database, source, "pending.raw"), "online");
        assert!(!is_orphaned(&database, shared));
        assert!(is_orphaned(&database, lone));
        assert_eq!(
            database.counts().unwrap(),
            LibraryCounts {
                unique_images: 2,
                file_copies: 2,
                duplicate_copies: 0,
                offline_images: 0,
                processed_images: 0,
            }
        );

        // The deleted file reappears with the same content.
        let third_scan = database.begin_source_scan(source).unwrap();
        assert_eq!(
            register(&mut database, source, "b.raw", 2, third_scan),
            lone
        );
        assert!(!is_orphaned(&database, lone));
    }

    #[test]
    fn only_the_current_generation_may_finish_a_scan() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let stale = database.begin_source_scan(source).unwrap();
        let current = database.begin_source_scan(source).unwrap();
        assert!(matches!(
            database.finish_source_scan(source, stale),
            Err(DbError::StaleScan { scan, current: c }) if scan == stale && c == current
        ));
        assert!(matches!(
            database.begin_source_scan(Uuid::new_v4()),
            Err(DbError::UnknownSource)
        ));
    }

    #[test]
    fn offline_source_keeps_locations_without_marking_them_missing() {
        let mut database = Database::open_in_memory_for_tests();
        let internal = database.add_source(&key("/photos"), "/photos").unwrap();
        let external = database
            .add_source(&key("/media/disk"), "/media/disk")
            .unwrap();
        let scan = database.begin_source_scan(external).unwrap();
        let backed_up = register(&mut database, external, "a.raw", 1, scan);
        register(&mut database, external, "b.raw", 2, scan);
        register(&mut database, internal, "a.raw", 1, 0);

        database.mark_source_offline(external).unwrap();
        assert_eq!(availability(&database, external, "b.raw"), "offline");
        assert!(!is_orphaned(&database, backed_up));
        assert_eq!(
            database.counts().unwrap(),
            LibraryCounts {
                unique_images: 2,
                file_copies: 3,
                duplicate_copies: 1,
                offline_images: 1,
                processed_images: 0,
            }
        );

        // Reconnecting starts a scan that brings seen locations back online.
        let reconnect = database.begin_source_scan(external).unwrap();
        register(&mut database, external, "b.raw", 2, reconnect);
        database.finish_source_scan(external, reconnect).unwrap();
        assert_eq!(availability(&database, external, "b.raw"), "online");
        assert_eq!(availability(&database, external, "a.raw"), "missing");
        assert!(!is_orphaned(&database, backed_up));
        assert!(matches!(
            database.mark_source_offline(Uuid::new_v4()),
            Err(DbError::UnknownSource)
        ));
    }

    #[test]
    fn hash_jobs_round_trip_and_are_idempotent_per_generation() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let request = HashRequest {
            source_id: source,
            relative_path: mochi_core::PathKey::from_bytes(b"\x01\xffa.raw".to_vec()),
            display_path: "\u{fffd}a.raw".to_owned(),
            generation: 1,
            byte_length: Some(42),
        };
        let first = database.enqueue_hash(&request, 10).unwrap();
        assert_eq!(database.enqueue_hash(&request, 10).unwrap(), first);
        let next = HashRequest {
            generation: 2,
            ..request.clone()
        };
        assert_ne!(database.enqueue_hash(&next, 10).unwrap(), first);

        let claim = database.claim_job(10, 60).unwrap().unwrap();
        assert_eq!(claim.kind, mochi_core::JobKind::FullFileHashing);
        assert_eq!(
            hash_request_from_payload(&claim.payload_json).unwrap(),
            request
        );
        let nil = "00000000-0000-0000-0000-000000000000";
        // Requests queued before sizes were recorded still decode.
        let unsized_request = hash_request_from_payload(&format!(
            r#"{{"source_id":"{nil}","relative_path_key":"01","display_path":"a","generation":1}}"#
        ))
        .unwrap();
        assert_eq!(unsized_request.byte_length, None);
        for invalid in [
            r#"{"source_id":"x","relative_path_key":"01","display_path":"a","generation":1}"#
                .to_owned(),
            format!(
                r#"{{"source_id":"{nil}","relative_path_key":"0g","display_path":"a","generation":1}}"#
            ),
            format!(
                r#"{{"source_id":"{nil}","relative_path_key":"","display_path":"a","generation":1}}"#
            ),
            format!(
                r#"{{"source_id":"{nil}","relative_path_key":"01","display_path":"a","generation":1,"extra":1}}"#
            ),
        ] {
            assert!(hash_request_from_payload(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn stale_hash_job_cannot_roll_back_a_newer_scan_stamp() {
        let mut database = Database::open_in_memory_for_tests();
        let source = database.add_source(&key("/photos"), "/photos").unwrap();
        let first = database.begin_source_scan(source).unwrap();
        register(&mut database, source, "a.raw", 1, first);
        let second = database.begin_source_scan(source).unwrap();
        assert!(
            database
                .touch_location(source, &key("a.raw"), second)
                .unwrap()
        );
        // A hashing job queued by the first scan finishes late.
        register(&mut database, source, "a.raw", 1, first);
        assert_eq!(
            database.finish_source_scan(source, second).unwrap(),
            ScanSummary::default()
        );
        assert_eq!(availability(&database, source, "a.raw"), "online");
    }
}
