use crate::config::DEFAULT_BLOB_QUOTA_BYTES;
use crate::error::{ServerError, ServerResult};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use keel_sync::{
    validate_cas_transition, Blake3Hash, BlobHash, EncryptedBlob, EncryptedEventBatch,
    LeaseCasOutcome, LeaseCasRequest, MailboxCapabilities, MailboxTier, MeshId, NodeId,
    PushReceipt, SingleWriterLease, SyncError, SyncMailbox, VectorFrontier,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_PULL_LIMIT: usize = 500;

/// Peer rendezvous directory entry cached by the Tier-2 Super-Node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerRecord {
    pub node_id: String,
    pub mesh_id: String,
    pub display_name: String,
    pub role: String,
    pub platform: String,
    pub endpoint_addr: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<serde_json::Value>,
    #[serde(default)]
    pub incarnation: u64,
    #[serde(default = "default_presence")]
    pub presence: String,
    pub last_seen_at: String,
}

fn default_presence() -> String {
    "online".to_string()
}

/// Persistent 7x24 Shared BOT definition stored in `hub_shared_bots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedBotSpec {
    pub id: String,
    pub name: String,
    pub handle: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub host_node_id: String,
    #[serde(default)]
    pub host_node_name: String,
    #[serde(default = "default_bot_engine")]
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Per-Bot ACP permission approval policy: `auto` (default) | `guard_destructive` | `ask_all`.
    #[serde(default = "default_bot_permission_mode")]
    pub permission_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Bounded executable + arguments (e.g. `["df", "-h"]`); optional for ACP engines.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default = "default_bot_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_bot_status")]
    pub status: String,
    #[serde(default = "default_bot_scope_summary")]
    pub scope_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default = "default_true")]
    pub notify_on_success: bool,
    #[serde(default = "default_true")]
    pub notify_on_failure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_summary: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

fn default_bot_engine() -> String {
    "DIAGNOSTIC".to_string()
}

fn default_bot_permission_mode() -> String {
    "auto".to_string()
}

fn default_bot_timeout_secs() -> u64 {
    30
}

fn default_true() -> bool {
    true
}

fn default_bot_status() -> String {
    "idle".to_string()
}

fn default_bot_scope_summary() -> String {
    "read,interact".to_string()
}

/// Execution history record stored in `hub_bot_runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubBotRun {
    pub run_id: String,
    pub bot_id: String,
    pub trigger_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_node: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub stdout_log: String,
    pub stderr_log: String,
    pub summary: String,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    pub blind_push_sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck_exit_code: Option<i32>,
}

/// Extended runtime scheduling/precheck/circuit-breaker metadata persisted in `hub_shared_bots`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubBotRuntimeMeta {
    pub timezone: String,
    pub precheck_cmd: String,
    pub runs_in: String,
    pub consecutive_failures: i64,
}

/// High-level storage and operational counters for `KeelHubStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStoreStats {
    pub event_batch_count: u64,
    pub blob_count: u64,
    pub blob_bytes_used: u64,
    pub blob_quota_bytes: u64,
    pub active_lease_count: u64,
    pub peer_count: u64,
    pub shared_bot_count: u64,
    pub bot_run_count: u64,
}

/// Persistent SQLite zero-knowledge Hub store for a Tier-2 Super-Node.
///
/// Security invariants:
/// - `hub_event_batches` and `hub_blobs` store ONLY opaque E2EE `XChaCha20-Poly1305` ciphertexts
///   plus non-sensitive routing/integrity headers. Plaintext user prompts or source code are NEVER
///   decrypted or persisted in the hub mailbox tables.
/// - `cas_lease` executes inside an explicit SQLite `BEGIN IMMEDIATE` transaction so racing
///   writers serialize atomically with a single winner and deterministic fencing token checks.
#[derive(Clone)]
pub struct KeelHubStore {
    id: String,
    db_path: Option<PathBuf>,
    conn: Arc<Mutex<Connection>>,
    blob_quota_bytes: u64,
}

impl std::fmt::Debug for KeelHubStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeelHubStore")
            .field("id", &self.id)
            .field("db_path", &self.db_path)
            .field("blob_quota_bytes", &self.blob_quota_bytes)
            .finish()
    }
}

impl KeelHubStore {
    /// Opens or creates a persistent SQLite `KeelHubStore` at `path` with the default 10 GiB blob quota.
    pub fn open(path: impl AsRef<Path>) -> ServerResult<Self> {
        Self::open_with_quota(path, DEFAULT_BLOB_QUOTA_BYTES)
    }

    /// Opens or creates a persistent SQLite `KeelHubStore` at `path` with an explicit blob quota.
    pub fn open_with_quota(path: impl AsRef<Path>, blob_quota_bytes: u64) -> ServerResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&path)?;
        configure_connection(&conn, true)?;
        apply_migrations(&conn)?;
        Ok(Self {
            id: format!("keel-hub:{}", path.display()),
            db_path: Some(path),
            conn: Arc::new(Mutex::new(conn)),
            blob_quota_bytes,
        })
    }

    /// Creates an ephemeral in-memory SQLite `KeelHubStore` (primarily for fast unit tests).
    pub fn open_in_memory(blob_quota_bytes: u64) -> ServerResult<Self> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        apply_migrations(&conn)?;
        Ok(Self {
            id: "keel-hub:memory".to_string(),
            db_path: None,
            conn: Arc::new(Mutex::new(conn)),
            blob_quota_bytes,
        })
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    pub fn blob_quota_bytes(&self) -> u64 {
        self.blob_quota_bytes
    }

    fn lock_conn(&self) -> ServerResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| ServerError::InvalidRequest("hub sqlite connection lock poisoned".into()))
    }

    // =========================================================================
    // 1. Zero-Knowledge Event Batches (`hub_event_batches`)
    // =========================================================================

    /// Idempotently persists an opaque `EncryptedEventBatch` after verifying its BLAKE3 integrity.
    pub fn push_event_batch(&self, batch: EncryptedEventBatch) -> ServerResult<PushReceipt> {
        batch.verify_integrity()?;
        if batch.ciphertext.is_empty() {
            return Err(ServerError::InvalidRequest(
                "encrypted event batch ciphertext cannot be empty".into(),
            ));
        }
        if batch.batch_id.trim().is_empty() {
            return Err(ServerError::InvalidRequest(
                "encrypted event batch_id cannot be empty".into(),
            ));
        }

        let key_id_hex = hex::encode(batch.key_id);
        let nonce_hex = hex::encode(batch.nonce);
        let batch_blake3_hex = batch.batch_blake3.to_hex();
        let now = Utc::now().to_rfc3339();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing_hash: Option<String> = tx
            .query_row(
                "SELECT batch_blake3 FROM hub_event_batches WHERE batch_id = ?1",
                params![&batch.batch_id],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(prev_hash) = existing_hash {
            if prev_hash != batch_blake3_hex {
                return Err(ServerError::InvalidRequest(format!(
                    "batch_id '{}' already exists with different integrity hash",
                    batch.batch_id
                )));
            }
            tx.commit()?;
            return Ok(PushReceipt {
                batch_id: batch.batch_id,
                origin_node_id: batch.origin_node_id,
                seq_start: batch.seq_start,
                seq_end: batch.seq_end,
            });
        }

        tx.execute(
            "INSERT INTO hub_event_batches (
                batch_id, mesh_id, origin_node_id, seq_start, seq_end,
                key_id_hex, nonce_hex, compressed, ciphertext, batch_blake3, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                &batch.batch_id,
                batch.mesh_id.as_str(),
                batch.origin_node_id.as_str(),
                batch.seq_start as i64,
                batch.seq_end as i64,
                &key_id_hex,
                &nonce_hex,
                i64::from(batch.compressed),
                &batch.ciphertext,
                &batch_blake3_hex,
                &now,
            ],
        )?;
        tx.commit()?;

        Ok(PushReceipt {
            batch_id: batch.batch_id,
            origin_node_id: batch.origin_node_id,
            seq_start: batch.seq_start,
            seq_end: batch.seq_end,
        })
    }

    /// Pulls opaque encrypted event batches whose `seq_end` advances past `frontier`.
    /// Optionally restricts results to a specific `mesh_id`.
    pub fn pull_event_batches(
        &self,
        frontier: &VectorFrontier,
        mesh_id: Option<&str>,
        limit: usize,
    ) -> ServerResult<Vec<EncryptedEventBatch>> {
        let effective_limit = if limit == 0 {
            MAX_PULL_LIMIT
        } else {
            limit.min(MAX_PULL_LIMIT)
        };

        let conn = self.lock_conn()?;
        let mut results = Vec::new();

        let sql_all = "SELECT batch_id, mesh_id, origin_node_id, seq_start, seq_end,
                              key_id_hex, nonce_hex, compressed, ciphertext, batch_blake3
                       FROM hub_event_batches
                       ORDER BY seq_start ASC, seq_end ASC, origin_node_id ASC, batch_id ASC";
        let sql_mesh = "SELECT batch_id, mesh_id, origin_node_id, seq_start, seq_end,
                               key_id_hex, nonce_hex, compressed, ciphertext, batch_blake3
                        FROM hub_event_batches
                        WHERE mesh_id = ?1
                        ORDER BY seq_start ASC, seq_end ASC, origin_node_id ASC, batch_id ASC";

        struct RawBatchRow {
            batch_id: String,
            mesh_id: String,
            origin_node_id: String,
            seq_start: i64,
            seq_end: i64,
            key_id_hex: String,
            nonce_hex: String,
            compressed: i64,
            ciphertext: Vec<u8>,
            batch_blake3_hex: String,
        }

        let parse_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<RawBatchRow> {
            Ok(RawBatchRow {
                batch_id: row.get(0)?,
                mesh_id: row.get(1)?,
                origin_node_id: row.get(2)?,
                seq_start: row.get(3)?,
                seq_end: row.get(4)?,
                key_id_hex: row.get(5)?,
                nonce_hex: row.get(6)?,
                compressed: row.get(7)?,
                ciphertext: row.get(8)?,
                batch_blake3_hex: row.get(9)?,
            })
        };

        let rows: Vec<RawBatchRow> = if let Some(mid) = mesh_id {
            let mut stmt = conn.prepare(sql_mesh)?;
            let mapped = stmt.query_map(params![mid], parse_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(sql_all)?;
            let mapped = stmt.query_map([], parse_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        for row in rows {
            let origin_node_id = NodeId::new(row.origin_node_id);
            let seq_end_u64 = row.seq_end.max(0) as u64;
            if seq_end_u64 <= frontier.seq_for(&origin_node_id) {
                continue;
            }
            let batch = EncryptedEventBatch {
                mesh_id: MeshId::new(row.mesh_id),
                batch_id: row.batch_id,
                origin_node_id,
                seq_start: row.seq_start.max(0) as u64,
                seq_end: seq_end_u64,
                key_id: decode_fixed_hex::<16>(&row.key_id_hex)?,
                nonce: decode_fixed_hex::<24>(&row.nonce_hex)?,
                compressed: row.compressed != 0,
                ciphertext: row.ciphertext,
                batch_blake3: Blake3Hash::from_hex(&row.batch_blake3_hex)?,
            };
            batch.verify_integrity()?;
            results.push(batch);
            if results.len() >= effective_limit {
                break;
            }
        }

        Ok(results)
    }

    // =========================================================================
    // 2. Content-Addressed Encrypted Blob Store (`hub_blobs`) with Quota
    // =========================================================================

    /// Idempotently stores an opaque `EncryptedBlob`, enforcing `blob_quota_bytes` atomically.
    pub fn put_blob(&self, blob: EncryptedBlob) -> ServerResult<()> {
        if blob.ciphertext.is_empty() {
            return Err(ServerError::InvalidRequest(
                "encrypted blob ciphertext cannot be empty".into(),
            ));
        }
        let hash_hex = blob.blob_hash.to_hex();
        let key_id_hex = hex::encode(blob.key_id);
        let nonce_hex = hex::encode(blob.nonce);
        let ciphertext_len = blob.ciphertext.len() as u64;
        let now = Utc::now().to_rfc3339();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM hub_blobs WHERE blob_hash = ?1",
                params![&hash_hex],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            tx.execute(
                "UPDATE hub_blobs SET last_accessed_at = ?2 WHERE blob_hash = ?1",
                params![&hash_hex, &now],
            )?;
            tx.commit()?;
            return Ok(());
        }

        let current_used: i64 = tx.query_row(
            "SELECT COALESCE(SUM(ciphertext_bytes), 0) FROM hub_blobs",
            [],
            |row| row.get(0),
        )?;
        let current_used = current_used.max(0) as u64;
        if current_used.saturating_add(ciphertext_len) > self.blob_quota_bytes {
            return Err(ServerError::QuotaExceeded {
                requested: ciphertext_len,
                available: self.blob_quota_bytes.saturating_sub(current_used),
            });
        }

        tx.execute(
            "INSERT INTO hub_blobs (
                blob_hash, mesh_id, size_bytes, ciphertext_bytes,
                key_id_hex, nonce_hex, ciphertext, created_at, last_accessed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                &hash_hex,
                blob.mesh_id.as_str(),
                blob.size_bytes as i64,
                ciphertext_len as i64,
                &key_id_hex,
                &nonce_hex,
                &blob.ciphertext,
                &now,
                &now,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Retrieves an opaque `EncryptedBlob` by its BLAKE3 content address.
    pub fn get_blob(&self, hash: &BlobHash) -> ServerResult<Option<EncryptedBlob>> {
        let hash_hex = hash.to_hex();
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT mesh_id, size_bytes, key_id_hex, nonce_hex, ciphertext
                 FROM hub_blobs WHERE blob_hash = ?1",
                params![&hash_hex],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Vec<u8>>(4)?,
                    ))
                },
            )
            .optional()?;

        let Some((mesh_id_str, size_bytes, key_id_hex, nonce_hex, ciphertext)) = row else {
            return Ok(None);
        };

        let _ = conn.execute(
            "UPDATE hub_blobs SET last_accessed_at = ?2 WHERE blob_hash = ?1",
            params![&hash_hex, Utc::now().to_rfc3339()],
        );

        Ok(Some(EncryptedBlob {
            mesh_id: MeshId::new(mesh_id_str),
            blob_hash: *hash,
            size_bytes: size_bytes.max(0) as u64,
            key_id: decode_fixed_hex::<16>(&key_id_hex)?,
            nonce: decode_fixed_hex::<24>(&nonce_hex)?,
            ciphertext,
        }))
    }

    // =========================================================================
    // 3. Atomic `BEGIN IMMEDIATE` CAS Leases (`hub_leases`)
    // =========================================================================

    /// Atomically compares and swaps a single-writer thread lease inside an explicit SQLite
    /// `BEGIN IMMEDIATE` transaction, validating `expected_epoch -> next_epoch` and fencing token.
    pub fn cas_lease(&self, req: LeaseCasRequest) -> ServerResult<LeaseCasOutcome> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let current = query_lease_row(&tx, &req.thread_id)?;
        if let Err(reason) = validate_cas_transition(current.as_ref(), &req) {
            // Read-only rollback of the immediate transaction; no mutation committed.
            drop(tx);
            return Ok(LeaseCasOutcome::Conflict { current, reason });
        }

        let proposed = req.proposed;
        let updated_at_str = proposed.updated_at.to_rfc3339();
        tx.execute(
            "INSERT INTO hub_leases (
                thread_id, holder_node_id, lease_epoch, fencing_token,
                wip_commit_oid, released, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(thread_id) DO UPDATE SET
                holder_node_id = excluded.holder_node_id,
                lease_epoch = excluded.lease_epoch,
                fencing_token = excluded.fencing_token,
                wip_commit_oid = excluded.wip_commit_oid,
                released = excluded.released,
                updated_at = excluded.updated_at",
            params![
                &proposed.thread_id,
                proposed.holder_node_id.as_str(),
                proposed.lease_epoch as i64,
                &proposed.fencing_token,
                &proposed.wip_commit_oid,
                i64::from(proposed.released),
                &updated_at_str,
            ],
        )?;
        tx.commit()?;

        Ok(LeaseCasOutcome::Accepted { lease: proposed })
    }

    pub fn read_lease(&self, thread_id: &str) -> ServerResult<Option<SingleWriterLease>> {
        let conn = self.lock_conn()?;
        query_lease_row(&conn, thread_id)
    }

    pub fn list_leases(&self) -> ServerResult<Vec<SingleWriterLease>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT thread_id, holder_node_id, lease_epoch, fencing_token,
                    wip_commit_oid, released, updated_at
             FROM hub_leases ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], map_lease_row)?;
        let mut leases = Vec::new();
        for item in rows {
            leases.push(parse_lease_tuple(item?)?);
        }
        Ok(leases)
    }

    // =========================================================================
    // 4. Rendezvous Peer Directory (`hub_peer_directory`)
    // =========================================================================

    pub fn upsert_peer(&self, peer: &HubPeerRecord) -> ServerResult<()> {
        if peer.node_id.trim().is_empty() {
            return Err(ServerError::InvalidRequest("peer node_id cannot be empty".into()));
        }
        let addr_json = serde_json::to_string(&peer.endpoint_addr)?;
        let caps_json = peer
            .capabilities
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO hub_peer_directory (
                node_id, mesh_id, display_name, role, platform,
                endpoint_addr_json, capabilities_json, incarnation, presence, last_seen_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(node_id) DO UPDATE SET
                mesh_id = excluded.mesh_id,
                display_name = excluded.display_name,
                role = excluded.role,
                platform = excluded.platform,
                endpoint_addr_json = excluded.endpoint_addr_json,
                capabilities_json = COALESCE(excluded.capabilities_json, hub_peer_directory.capabilities_json),
                incarnation = MAX(hub_peer_directory.incarnation, excluded.incarnation),
                presence = excluded.presence,
                last_seen_at = excluded.last_seen_at",
            params![
                &peer.node_id,
                &peer.mesh_id,
                &peer.display_name,
                &peer.role,
                &peer.platform,
                &addr_json,
                &caps_json,
                peer.incarnation as i64,
                &peer.presence,
                &peer.last_seen_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_peer(&self, node_id: &str) -> ServerResult<Option<HubPeerRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT node_id, mesh_id, display_name, role, platform,
                        endpoint_addr_json, capabilities_json, incarnation, presence, last_seen_at
                 FROM hub_peer_directory WHERE node_id = ?1",
                params![node_id],
                map_peer_row,
            )
            .optional()?;
        row.map(parse_peer_tuple).transpose()
    }

    pub fn list_peers(&self, mesh_id: Option<&str>) -> ServerResult<Vec<HubPeerRecord>> {
        let conn = self.lock_conn()?;
        let tuples = if let Some(mid) = mesh_id {
            let mut stmt = conn.prepare(
                "SELECT node_id, mesh_id, display_name, role, platform,
                        endpoint_addr_json, capabilities_json, incarnation, presence, last_seen_at
                 FROM hub_peer_directory WHERE mesh_id = ?1 ORDER BY last_seen_at DESC",
            )?;
            let mapped = stmt.query_map(params![mid], map_peer_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT node_id, mesh_id, display_name, role, platform,
                        endpoint_addr_json, capabilities_json, incarnation, presence, last_seen_at
                 FROM hub_peer_directory ORDER BY last_seen_at DESC",
            )?;
            let mapped = stmt.query_map([], map_peer_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };
        tuples.into_iter().map(parse_peer_tuple).collect()
    }

    pub fn remove_peer(&self, node_id: &str) -> ServerResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "DELETE FROM hub_peer_directory WHERE node_id = ?1",
            params![node_id],
        )?;
        Ok(affected > 0)
    }

    // =========================================================================
    // 5. Shared BOTs & Run History (`hub_shared_bots`, `hub_bot_runs`)
    // =========================================================================

    pub fn upsert_bot(&self, mut bot: SharedBotSpec) -> ServerResult<SharedBotSpec> {
        if bot.id.trim().is_empty() {
            return Err(ServerError::InvalidRequest("bot id cannot be empty".into()));
        }
        if bot.name.trim().is_empty() {
            return Err(ServerError::InvalidRequest("bot name cannot be empty".into()));
        }
        let is_acp_engine = crate::acp_runtime::AcpEngineId::from_str_lossy(&bot.engine).is_some();
        if !is_acp_engine && (bot.command.is_empty() || bot.command[0].trim().is_empty()) {
            return Err(ServerError::InvalidRequest(
                "bot command must contain at least an executable name".into(),
            ));
        }

        let normalized_handle = normalize_bot_handle(&bot.handle, &bot.name);
        bot.handle = normalized_handle;
        bot.permission_mode =
            crate::acp_runtime::BotPermissionMode::from_str_lossy(&bot.permission_mode)
                .as_str()
                .to_string();
        bot.timeout_secs = bot.timeout_secs.clamp(1, 1800);

        let now = Utc::now().to_rfc3339();
        if bot.created_at.is_empty() {
            bot.created_at = now.clone();
        }
        bot.updated_at = now;

        let command_json = serde_json::to_string(&bot.command)?;
        let has_embedded_meta = i64::from(bot.description.contains("<!--keel-orca-bot:"));
        let (parsed_tz, parsed_precheck, parsed_runs_in) =
            extract_embedded_runtime_meta(&bot.description);
        let insert_runs_in = if parsed_runs_in.is_empty() {
            "home_chat"
        } else {
            parsed_runs_in.as_str()
        };

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO hub_shared_bots (
                id, name, handle, description, host_node_id, host_node_name, engine,
                model_id, effort, permission_mode, system_prompt,
                command_json, working_dir, timeout_secs, interval_secs, schedule_cron,
                enabled, status, scope_summary, thread_id,
                notify_on_success, notify_on_failure, last_run_at, last_summary,
                created_at, updated_at, timezone, precheck_cmd, runs_in
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24,
                ?25, ?26, ?27, ?28, ?29
             )
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                handle = excluded.handle,
                description = excluded.description,
                host_node_id = excluded.host_node_id,
                host_node_name = excluded.host_node_name,
                engine = excluded.engine,
                model_id = excluded.model_id,
                effort = excluded.effort,
                permission_mode = excluded.permission_mode,
                system_prompt = excluded.system_prompt,
                command_json = excluded.command_json,
                working_dir = excluded.working_dir,
                timeout_secs = excluded.timeout_secs,
                interval_secs = excluded.interval_secs,
                schedule_cron = excluded.schedule_cron,
                enabled = excluded.enabled,
                status = excluded.status,
                scope_summary = excluded.scope_summary,
                thread_id = excluded.thread_id,
                notify_on_success = excluded.notify_on_success,
                notify_on_failure = excluded.notify_on_failure,
                last_run_at = COALESCE(excluded.last_run_at, hub_shared_bots.last_run_at),
                last_summary = COALESCE(excluded.last_summary, hub_shared_bots.last_summary),
                updated_at = excluded.updated_at,
                timezone = CASE WHEN ?30 != 0 OR excluded.timezone != '' THEN excluded.timezone ELSE hub_shared_bots.timezone END,
                precheck_cmd = CASE WHEN ?30 != 0 OR excluded.precheck_cmd != '' THEN excluded.precheck_cmd ELSE hub_shared_bots.precheck_cmd END,
                runs_in = CASE WHEN ?30 != 0 THEN excluded.runs_in ELSE hub_shared_bots.runs_in END",
            params![
                &bot.id,
                &bot.name,
                &bot.handle,
                &bot.description,
                &bot.host_node_id,
                &bot.host_node_name,
                &bot.engine,
                &bot.model_id,
                &bot.effort,
                &bot.permission_mode,
                &bot.system_prompt,
                &command_json,
                &bot.working_dir,
                bot.timeout_secs as i64,
                bot.interval_secs.map(|v| v as i64),
                &bot.schedule_cron,
                i64::from(bot.enabled),
                &bot.status,
                &bot.scope_summary,
                &bot.thread_id,
                i64::from(bot.notify_on_success),
                i64::from(bot.notify_on_failure),
                &bot.last_run_at,
                &bot.last_summary,
                &bot.created_at,
                &bot.updated_at,
                &parsed_tz,
                &parsed_precheck,
                insert_runs_in,
                has_embedded_meta,
            ],
        )?;
        Ok(bot)
    }

    pub fn get_bot(&self, bot_id: &str) -> ServerResult<Option<SharedBotSpec>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT id, name, handle, description, host_node_id, host_node_name, engine,
                        model_id, effort, permission_mode, system_prompt,
                        command_json, working_dir, timeout_secs, interval_secs, schedule_cron,
                        enabled, status, scope_summary, thread_id,
                        notify_on_success, notify_on_failure, last_run_at, last_summary,
                        created_at, updated_at
                 FROM hub_shared_bots WHERE id = ?1",
                params![bot_id],
                map_bot_row,
            )
            .optional()?;
        row.map(parse_bot_tuple).transpose()
    }

    pub fn list_bots(&self) -> ServerResult<Vec<SharedBotSpec>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, handle, description, host_node_id, host_node_name, engine,
                    model_id, effort, permission_mode, system_prompt,
                    command_json, working_dir, timeout_secs, interval_secs, schedule_cron,
                    enabled, status, scope_summary, thread_id,
                    notify_on_success, notify_on_failure, last_run_at, last_summary,
                    created_at, updated_at
             FROM hub_shared_bots ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], map_bot_row)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(parse_bot_tuple).collect()
    }

    pub fn delete_bot(&self, bot_id: &str) -> ServerResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn.execute("DELETE FROM hub_shared_bots WHERE id = ?1", params![bot_id])?;
        Ok(affected > 0)
    }

    pub fn update_bot_run_state(
        &self,
        bot_id: &str,
        status: &str,
        last_run_at: Option<&str>,
        last_summary: Option<&str>,
    ) -> ServerResult<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE hub_shared_bots
             SET status = ?2,
                 last_run_at = COALESCE(?3, last_run_at),
                 last_summary = COALESCE(?4, last_summary),
                 updated_at = ?5
             WHERE id = ?1",
            params![bot_id, status, last_run_at, last_summary, &now],
        )?;
        Ok(())
    }

    pub fn list_all_bot_runtime_meta(
        &self,
    ) -> ServerResult<std::collections::HashMap<String, HubBotRuntimeMeta>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(timezone, ''), COALESCE(precheck_cmd, ''),
                    COALESCE(runs_in, 'home_chat'), COALESCE(consecutive_failures, 0)
             FROM hub_shared_bots",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    HubBotRuntimeMeta {
                        timezone: r.get(1)?,
                        precheck_cmd: r.get(2)?,
                        runs_in: r.get(3)?,
                        consecutive_failures: r.get(4)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().collect())
    }

    pub fn get_bot_runtime_meta(&self, bot_id: &str) -> ServerResult<HubBotRuntimeMeta> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT COALESCE(timezone, ''), COALESCE(precheck_cmd, ''),
                        COALESCE(runs_in, 'home_chat'), COALESCE(consecutive_failures, 0)
                 FROM hub_shared_bots WHERE id = ?1",
                params![bot_id],
                |r| {
                    Ok(HubBotRuntimeMeta {
                        timezone: r.get(0)?,
                        precheck_cmd: r.get(1)?,
                        runs_in: r.get(2)?,
                        consecutive_failures: r.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_else(|| HubBotRuntimeMeta {
            runs_in: "home_chat".to_string(),
            ..Default::default()
        }))
    }

    pub fn set_bot_runtime_meta(
        &self,
        bot_id: &str,
        timezone: Option<&str>,
        precheck_cmd: Option<&str>,
        runs_in: Option<&str>,
    ) -> ServerResult<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        if let Some(tz) = timezone {
            conn.execute(
                "UPDATE hub_shared_bots SET timezone = ?2, updated_at = ?3 WHERE id = ?1",
                params![bot_id, tz.trim(), &now],
            )?;
        }
        if let Some(pre) = precheck_cmd {
            conn.execute(
                "UPDATE hub_shared_bots SET precheck_cmd = ?2, updated_at = ?3 WHERE id = ?1",
                params![bot_id, pre.trim(), &now],
            )?;
        }
        if let Some(ri) = runs_in {
            let norm = if ri.trim().eq_ignore_ascii_case("new_chat")
                || ri.trim().eq_ignore_ascii_case("new")
            {
                "new_chat"
            } else {
                "home_chat"
            };
            conn.execute(
                "UPDATE hub_shared_bots SET runs_in = ?2, updated_at = ?3 WHERE id = ?1",
                params![bot_id, norm, &now],
            )?;
        }
        Ok(())
    }

    /// Updates failure counter & circuit breaker state after a bot run finishes.
    /// Returns `(new_consecutive_failures, next_bot_status)`.
    pub fn record_bot_run_outcome_state(
        &self,
        bot_id: &str,
        succeeded: bool,
        failure_threshold: i64,
        last_run_at: Option<&str>,
        last_summary: Option<&str>,
    ) -> ServerResult<(i64, String)> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let current_failures: i64 = conn
            .query_row(
                "SELECT COALESCE(consecutive_failures, 0) FROM hub_shared_bots WHERE id = ?1",
                params![bot_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let (next_failures, next_status) = if succeeded {
            (0i64, "idle".to_string())
        } else {
            let nf = current_failures.saturating_add(1);
            let st = if nf >= failure_threshold.max(1) {
                "circuit_open".to_string()
            } else {
                "error".to_string()
            };
            (nf, st)
        };
        conn.execute(
            "UPDATE hub_shared_bots
             SET status = ?2,
                 consecutive_failures = ?3,
                 last_run_at = COALESCE(?4, last_run_at),
                 last_summary = COALESCE(?5, last_summary),
                 updated_at = ?6
             WHERE id = ?1",
            params![bot_id, &next_status, next_failures, last_run_at, last_summary, &now],
        )?;
        Ok((next_failures, next_status))
    }

    pub fn reset_bot_circuit_breaker(&self, bot_id: &str) -> ServerResult<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE hub_shared_bots
             SET consecutive_failures = 0,
                 status = CASE WHEN status = 'circuit_open' THEN 'idle' ELSE status END,
                 updated_at = ?2
             WHERE id = ?1",
            params![bot_id, &now],
        )?;
        Ok(())
    }

    pub fn insert_bot_run(&self, run: &HubBotRun) -> ServerResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO hub_bot_runs (
                run_id, bot_id, trigger_source, triggered_by_node, status,
                exit_code, stdout_log, stderr_log, summary,
                started_at, finished_at, duration_ms, blind_push_sent, precheck_exit_code
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                &run.run_id,
                &run.bot_id,
                &run.trigger_source,
                &run.triggered_by_node,
                &run.status,
                &run.exit_code,
                &run.stdout_log,
                &run.stderr_log,
                &run.summary,
                &run.started_at,
                &run.finished_at,
                &run.duration_ms,
                i64::from(run.blind_push_sent),
                &run.precheck_exit_code,
            ],
        )?;
        // Rolling retention: keep latest 500 runs per bot.
        let _ = conn.execute(
            "DELETE FROM hub_bot_runs
             WHERE bot_id = ?1
               AND run_id NOT IN (
                   SELECT run_id FROM hub_bot_runs
                   WHERE bot_id = ?1
                   ORDER BY started_at DESC, run_id DESC
                   LIMIT 500
               )",
            params![&run.bot_id],
        );
        Ok(())
    }

    pub fn finish_bot_run(&self, run: &HubBotRun) -> ServerResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE hub_bot_runs
             SET status = ?2,
                 exit_code = ?3,
                 stdout_log = ?4,
                 stderr_log = ?5,
                 summary = ?6,
                 finished_at = ?7,
                 duration_ms = ?8,
                 blind_push_sent = ?9,
                 precheck_exit_code = ?10
             WHERE run_id = ?1",
            params![
                &run.run_id,
                &run.status,
                &run.exit_code,
                &run.stdout_log,
                &run.stderr_log,
                &run.summary,
                &run.finished_at,
                &run.duration_ms,
                i64::from(run.blind_push_sent),
                &run.precheck_exit_code,
            ],
        )?;
        Ok(())
    }

    pub fn list_bot_runs(&self, bot_id: &str, limit: usize) -> ServerResult<Vec<HubBotRun>> {
        let limit = limit.clamp(1, 500) as i64;
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT run_id, bot_id, trigger_source, triggered_by_node, status,
                    exit_code, stdout_log, stderr_log, summary,
                    started_at, finished_at, duration_ms, blind_push_sent, precheck_exit_code
             FROM hub_bot_runs
             WHERE bot_id = ?1
             ORDER BY started_at DESC, run_id DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![bot_id, limit], |row| {
                Ok(HubBotRun {
                    run_id: row.get(0)?,
                    bot_id: row.get(1)?,
                    trigger_source: row.get(2)?,
                    triggered_by_node: row.get(3)?,
                    status: row.get(4)?,
                    exit_code: row.get(5)?,
                    stdout_log: row.get(6)?,
                    stderr_log: row.get(7)?,
                    summary: row.get(8)?,
                    started_at: row.get(9)?,
                    finished_at: row.get(10)?,
                    duration_ms: row.get(11)?,
                    blind_push_sent: row.get::<_, i64>(12)? != 0,
                    precheck_exit_code: row.get(13).ok().flatten(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // =========================================================================
    // 6. Stats & Diagnostics
    // =========================================================================

    pub fn stats(&self) -> ServerResult<HubStoreStats> {
        let conn = self.lock_conn()?;
        let event_batch_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM hub_event_batches", [], |r| r.get(0))?;
        let blob_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM hub_blobs", [], |r| r.get(0))?;
        let blob_bytes_used: i64 = conn.query_row(
            "SELECT COALESCE(SUM(ciphertext_bytes), 0) FROM hub_blobs",
            [],
            |r| r.get(0),
        )?;
        let active_lease_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM hub_leases WHERE released = 0",
            [],
            |r| r.get(0),
        )?;
        let peer_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM hub_peer_directory", [], |r| r.get(0))?;
        let shared_bot_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM hub_shared_bots", [], |r| r.get(0))?;
        let bot_run_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM hub_bot_runs", [], |r| r.get(0))?;

        Ok(HubStoreStats {
            event_batch_count: event_batch_count.max(0) as u64,
            blob_count: blob_count.max(0) as u64,
            blob_bytes_used: blob_bytes_used.max(0) as u64,
            blob_quota_bytes: self.blob_quota_bytes,
            active_lease_count: active_lease_count.max(0) as u64,
            peer_count: peer_count.max(0) as u64,
            shared_bot_count: shared_bot_count.max(0) as u64,
            bot_run_count: bot_run_count.max(0) as u64,
        })
    }
}

#[async_trait]
impl SyncMailbox for KeelHubStore {
    fn id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> MailboxCapabilities {
        MailboxCapabilities {
            tier: MailboxTier::Tier2Hub,
            atomic_cas_lease: true,
            supports_blobs: true,
        }
    }

    async fn push_events(&self, batch: EncryptedEventBatch) -> Result<PushReceipt, SyncError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.push_event_batch(batch))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub push_events task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }

    async fn pull_events(
        &self,
        frontier: &VectorFrontier,
        limit: usize,
    ) -> Result<Vec<EncryptedEventBatch>, SyncError> {
        let store = self.clone();
        let frontier = frontier.clone();
        tokio::task::spawn_blocking(move || store.pull_event_batches(&frontier, None, limit))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub pull_events task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }

    async fn put_blob(&self, blob: EncryptedBlob) -> Result<(), SyncError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.put_blob(blob))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub put_blob task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }

    async fn get_blob(&self, hash: &BlobHash) -> Result<Option<EncryptedBlob>, SyncError> {
        let store = self.clone();
        let hash = *hash;
        tokio::task::spawn_blocking(move || store.get_blob(&hash))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub get_blob task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }

    async fn cas_lease(&self, req: LeaseCasRequest) -> Result<LeaseCasOutcome, SyncError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.cas_lease(req))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub cas_lease task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }

    async fn read_lease(&self, thread_id: &str) -> Result<Option<SingleWriterLease>, SyncError> {
        let store = self.clone();
        let thread_id = thread_id.to_string();
        tokio::task::spawn_blocking(move || store.read_lease(&thread_id))
            .await
            .map_err(|e| SyncError::Mailbox(format!("hub read_lease task join failed: {e}")))?
            .map_err(server_err_to_sync_err)
    }
}

fn server_err_to_sync_err(err: ServerError) -> SyncError {
    match err {
        ServerError::Sync(s) => s,
        other => SyncError::Mailbox(other.to_string()),
    }
}

fn configure_connection(conn: &Connection, file_backed: bool) -> ServerResult<()> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))?;
    if file_backed {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

fn apply_migrations(conn: &Connection) -> ServerResult<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS hub_event_batches (
            batch_id       TEXT PRIMARY KEY,
            mesh_id        TEXT NOT NULL,
            origin_node_id TEXT NOT NULL,
            seq_start      INTEGER NOT NULL,
            seq_end        INTEGER NOT NULL,
            key_id_hex     TEXT NOT NULL,
            nonce_hex      TEXT NOT NULL,
            compressed     INTEGER NOT NULL,
            ciphertext     BLOB NOT NULL,
            batch_blake3   TEXT NOT NULL,
            created_at     TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_hub_event_batches_frontier
            ON hub_event_batches (mesh_id, origin_node_id, seq_end);
        CREATE INDEX IF NOT EXISTS idx_hub_event_batches_seq
            ON hub_event_batches (seq_start, seq_end);

        CREATE TABLE IF NOT EXISTS hub_blobs (
            blob_hash        TEXT PRIMARY KEY,
            mesh_id          TEXT NOT NULL,
            size_bytes       INTEGER NOT NULL,
            ciphertext_bytes INTEGER NOT NULL,
            key_id_hex       TEXT NOT NULL,
            nonce_hex        TEXT NOT NULL,
            ciphertext       BLOB NOT NULL,
            created_at       TEXT NOT NULL,
            last_accessed_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_hub_blobs_lru
            ON hub_blobs (last_accessed_at);

        CREATE TABLE IF NOT EXISTS hub_leases (
            thread_id      TEXT PRIMARY KEY,
            holder_node_id TEXT NOT NULL,
            lease_epoch    INTEGER NOT NULL,
            fencing_token  TEXT NOT NULL,
            wip_commit_oid TEXT,
            released       INTEGER NOT NULL DEFAULT 0,
            updated_at     TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS hub_peer_directory (
            node_id            TEXT PRIMARY KEY,
            mesh_id            TEXT NOT NULL,
            display_name       TEXT NOT NULL,
            role               TEXT NOT NULL,
            platform           TEXT NOT NULL,
            endpoint_addr_json TEXT NOT NULL,
            capabilities_json  TEXT,
            incarnation        INTEGER NOT NULL DEFAULT 0,
            presence           TEXT NOT NULL DEFAULT 'online',
            last_seen_at       TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_hub_peer_directory_mesh
            ON hub_peer_directory (mesh_id, last_seen_at DESC);

        CREATE TABLE IF NOT EXISTS hub_shared_bots (
            id                TEXT PRIMARY KEY,
            name              TEXT NOT NULL,
            handle            TEXT NOT NULL UNIQUE,
            description       TEXT NOT NULL DEFAULT '',
            host_node_id      TEXT NOT NULL DEFAULT '',
            host_node_name    TEXT NOT NULL DEFAULT '',
            engine            TEXT NOT NULL DEFAULT 'DIAGNOSTIC',
            model_id          TEXT,
            effort            TEXT,
            permission_mode   TEXT NOT NULL DEFAULT 'auto',
            system_prompt     TEXT,
            command_json      TEXT NOT NULL DEFAULT '[]',
            working_dir       TEXT,
            timeout_secs      INTEGER NOT NULL DEFAULT 30,
            interval_secs     INTEGER,
            schedule_cron     TEXT,
            enabled           INTEGER NOT NULL DEFAULT 1,
            status            TEXT NOT NULL DEFAULT 'idle',
            scope_summary     TEXT NOT NULL DEFAULT 'read,interact',
            thread_id         TEXT,
            notify_on_success INTEGER NOT NULL DEFAULT 1,
            notify_on_failure INTEGER NOT NULL DEFAULT 1,
            last_run_at       TEXT,
            last_summary      TEXT,
            created_at        TEXT NOT NULL,
            updated_at        TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS hub_bot_runs (
            run_id            TEXT PRIMARY KEY,
            bot_id            TEXT NOT NULL,
            trigger_source    TEXT NOT NULL,
            triggered_by_node TEXT,
            status            TEXT NOT NULL,
            exit_code         INTEGER,
            stdout_log        TEXT NOT NULL DEFAULT '',
            stderr_log        TEXT NOT NULL DEFAULT '',
            summary           TEXT NOT NULL DEFAULT '',
            started_at        TEXT NOT NULL,
            finished_at       TEXT,
            duration_ms       INTEGER,
            blind_push_sent   INTEGER NOT NULL DEFAULT 0,
            FOREIGN KEY (bot_id) REFERENCES hub_shared_bots(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_hub_bot_runs_bot_time
            ON hub_bot_runs (bot_id, started_at DESC);
        ",
    )?;
    // Idempotent column migrations for existing `hub.db` installations upgrading to ACP Bots
    // and Orca Bot v2 scheduling (IANA timezone, precheck_cmd, runs_in, circuit breaker).
    for stmt in [
        "ALTER TABLE hub_shared_bots ADD COLUMN model_id TEXT",
        "ALTER TABLE hub_shared_bots ADD COLUMN effort TEXT",
        "ALTER TABLE hub_shared_bots ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'auto'",
        "ALTER TABLE hub_shared_bots ADD COLUMN system_prompt TEXT",
        "ALTER TABLE hub_shared_bots ADD COLUMN timezone TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE hub_shared_bots ADD COLUMN precheck_cmd TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE hub_shared_bots ADD COLUMN runs_in TEXT NOT NULL DEFAULT 'home_chat'",
        "ALTER TABLE hub_shared_bots ADD COLUMN consecutive_failures INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE hub_bot_runs ADD COLUMN precheck_exit_code INTEGER",
    ] {
        let _ = conn.execute(stmt, []);
    }
    Ok(())
}

fn extract_embedded_runtime_meta(description: &str) -> (String, String, String) {
    const PREFIX: &str = "<!--keel-orca-bot:v1:";
    const SUFFIX: &str = "-->";
    let Some(start) = description.find(PREFIX) else {
        return (String::new(), String::new(), String::new());
    };
    let json_start = start + PREFIX.len();
    let Some(rel_end) = description[json_start..].find(SUFFIX) else {
        return (String::new(), String::new(), String::new());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&description[json_start..json_start + rel_end]) else {
        return (String::new(), String::new(), String::new());
    };
    let tz = val
        .get("timezone")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let precheck = val
        .get("precheckCmd")
        .or_else(|| val.get("precheck_cmd"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let runs_in_raw = val
        .get("runsIn")
        .or_else(|| val.get("runs_in"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("home_chat");
    let runs_in = if runs_in_raw.eq_ignore_ascii_case("new_chat")
        || runs_in_raw.eq_ignore_ascii_case("new")
    {
        "new_chat".to_string()
    } else {
        "home_chat".to_string()
    };
    (tz, precheck, runs_in)
}

type LeaseTuple = (String, String, i64, String, Option<String>, i64, String);

fn map_lease_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LeaseTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn parse_lease_tuple(t: LeaseTuple) -> ServerResult<SingleWriterLease> {
    let updated_at = DateTime::parse_from_rfc3339(&t.6)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    Ok(SingleWriterLease {
        thread_id: t.0,
        holder_node_id: NodeId::new(t.1),
        lease_epoch: t.2.max(0) as u64,
        fencing_token: t.3,
        wip_commit_oid: t.4,
        released: t.5 != 0,
        updated_at,
    })
}

fn query_lease_row(conn: &Connection, thread_id: &str) -> ServerResult<Option<SingleWriterLease>> {
    let row = conn
        .query_row(
            "SELECT thread_id, holder_node_id, lease_epoch, fencing_token,
                    wip_commit_oid, released, updated_at
             FROM hub_leases WHERE thread_id = ?1",
            params![thread_id],
            map_lease_row,
        )
        .optional()?;
    row.map(parse_lease_tuple).transpose()
}

type PeerTuple = (
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    String,
    String,
);

fn map_peer_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PeerTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

fn parse_peer_tuple(t: PeerTuple) -> ServerResult<HubPeerRecord> {
    let endpoint_addr: serde_json::Value = serde_json::from_str(&t.5)?;
    let capabilities = t
        .6
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    Ok(HubPeerRecord {
        node_id: t.0,
        mesh_id: t.1,
        display_name: t.2,
        role: t.3,
        platform: t.4,
        endpoint_addr,
        capabilities,
        incarnation: t.7.max(0) as u64,
        presence: t.8,
        last_seen_at: t.9,
    })
}

struct BotRowData {
    id: String,
    name: String,
    handle: String,
    description: String,
    host_node_id: String,
    host_node_name: String,
    engine: String,
    model_id: Option<String>,
    effort: Option<String>,
    permission_mode: String,
    system_prompt: Option<String>,
    command_json: String,
    working_dir: Option<String>,
    timeout_secs: i64,
    interval_secs: Option<i64>,
    schedule_cron: Option<String>,
    enabled: i64,
    status: String,
    scope_summary: String,
    thread_id: Option<String>,
    notify_on_success: i64,
    notify_on_failure: i64,
    last_run_at: Option<String>,
    last_summary: Option<String>,
    created_at: String,
    updated_at: String,
}

fn map_bot_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BotRowData> {
    Ok(BotRowData {
        id: row.get(0)?,
        name: row.get(1)?,
        handle: row.get(2)?,
        description: row.get(3)?,
        host_node_id: row.get(4)?,
        host_node_name: row.get(5)?,
        engine: row.get(6)?,
        model_id: row.get(7)?,
        effort: row.get(8)?,
        permission_mode: row
            .get::<_, Option<String>>(9)?
            .unwrap_or_else(|| "auto".to_string()),
        system_prompt: row.get(10)?,
        command_json: row.get(11)?,
        working_dir: row.get(12)?,
        timeout_secs: row.get(13)?,
        interval_secs: row.get(14)?,
        schedule_cron: row.get(15)?,
        enabled: row.get(16)?,
        status: row.get(17)?,
        scope_summary: row.get(18)?,
        thread_id: row.get(19)?,
        notify_on_success: row.get(20)?,
        notify_on_failure: row.get(21)?,
        last_run_at: row.get(22)?,
        last_summary: row.get(23)?,
        created_at: row.get(24)?,
        updated_at: row.get(25)?,
    })
}

fn parse_bot_tuple(t: BotRowData) -> ServerResult<SharedBotSpec> {
    let command: Vec<String> = serde_json::from_str(&t.command_json)?;
    Ok(SharedBotSpec {
        id: t.id,
        name: t.name,
        handle: t.handle,
        description: t.description,
        host_node_id: t.host_node_id,
        host_node_name: t.host_node_name,
        engine: t.engine,
        model_id: t.model_id,
        effort: t.effort,
        permission_mode: t.permission_mode,
        system_prompt: t.system_prompt,
        command,
        working_dir: t.working_dir,
        timeout_secs: t.timeout_secs.max(1) as u64,
        interval_secs: t.interval_secs.map(|v| v.max(1) as u64),
        schedule_cron: t.schedule_cron,
        enabled: t.enabled != 0,
        status: t.status,
        scope_summary: t.scope_summary,
        thread_id: t.thread_id,
        notify_on_success: t.notify_on_success != 0,
        notify_on_failure: t.notify_on_failure != 0,
        last_run_at: t.last_run_at,
        last_summary: t.last_summary,
        created_at: t.created_at,
        updated_at: t.updated_at,
    })
}

fn decode_fixed_hex<const N: usize>(hex_str: &str) -> ServerResult<[u8; N]> {
    let raw = hex::decode(hex_str)
        .map_err(|e| ServerError::InvalidRequest(format!("invalid hex in hub store: {e}")))?;
    if raw.len() != N {
        return Err(ServerError::InvalidRequest(format!(
            "expected {N} decoded bytes, got {}",
            raw.len()
        )));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&raw);
    Ok(out)
}

pub fn normalize_bot_handle(raw: &str, fallback_name: &str) -> String {
    let source = if raw.trim().is_empty() {
        fallback_name
    } else {
        raw
    };
    let cleaned: String = source
        .trim()
        .trim_start_matches('@')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "ops-bot".to_string()
    } else {
        trimmed
    }
}
