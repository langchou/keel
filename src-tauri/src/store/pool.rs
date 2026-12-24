use anyhow::{anyhow, Context, Result};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::collections::VecDeque;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Environment variable escape hatch to fall back to a single serialized SQLite connection.
pub const ENV_SINGLE_CONN: &str = "KEEL_STORE_SINGLE_CONN";

/// Writer page cache budget: 32 MiB (negative value specifies KiB in SQLite).
const WRITER_CACHE_SIZE_KIB: i64 = -32_000;

/// Per-reader page cache budget: 16 MiB.
const READER_CACHE_SIZE_KIB: i64 = -16_000;

/// Memory-mapped I/O window: 256 MiB (eliminates repeated `pread` syscalls on hot WAL pages).
const MMAP_SIZE_BYTES: i64 = 268_435_456;

/// Cap WAL journal file growth after checkpoint at 64 MiB.
const JOURNAL_SIZE_LIMIT_BYTES: i64 = 67_108_864;

/// Lock wait timeout in milliseconds for transient WAL checkpoint/write overlap.
const BUSY_TIMEOUT_MS: i64 = 5_000;

/// Bounded `PRAGMA analysis_limit` so `PRAGMA optimize` never scans entire multi-100MB tables.
const ANALYSIS_LIMIT_ROWS: i64 = 400;

/// Short lock wait cap during `Drop` so shutdown never stalls for seconds on another connection.
const DROP_OPTIMIZE_BUSY_TIMEOUT_MS: i64 = 250;

/// Cooldown after a reader pool expansion failure (e.g. `EMFILE`) before attempting `open(2)` again.
const EXPAND_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// Reader pool sizing bounds (`4..=8` concurrent read-only handles).
const MIN_READERS: usize = 4;
const MAX_READERS: usize = 8;

/// LRU prepared statement cache capacity per connection (`rusqlite::Connection::prepare_cached`).
const STMT_CACHE_CAPACITY: usize = 128;

/// Returns `true` when `KEEL_STORE_SINGLE_CONN` is enabled (`1`, `true`, `yes`).
pub fn single_conn_env_enabled() -> bool {
    std::env::var(ENV_SINGLE_CONN)
        .ok()
        .map(|raw| {
            let trimmed = raw.trim();
            trimmed == "1"
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

fn default_reader_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(MIN_READERS)
        .clamp(MIN_READERS, MAX_READERS)
}

fn is_in_memory_path(db_path: &Path) -> bool {
    let raw = db_path.to_string_lossy();
    raw == ":memory:" || raw.starts_with("file::memory:") || raw.contains("mode=memory")
}

fn configure_writer_connection(conn: &Connection) -> Result<()> {
    // Set `busy_timeout` FIRST so `journal_mode = WAL` waits cleanly if another connection holds a lock.
    conn.execute_batch(&format!(
        r#"
        PRAGMA busy_timeout = {BUSY_TIMEOUT_MS};
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        PRAGMA cache_size = {WRITER_CACHE_SIZE_KIB};
        PRAGMA temp_store = MEMORY;
        PRAGMA mmap_size = {MMAP_SIZE_BYTES};
        PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT_BYTES};
        PRAGMA analysis_limit = {ANALYSIS_LIMIT_ROWS};
        "#
    ))
    .context("configure SQLite writer pragmas")?;
    conn.set_prepared_statement_cache_capacity(STMT_CACHE_CAPACITY);
    Ok(())
}

fn configure_reader_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        r#"
        PRAGMA busy_timeout = {BUSY_TIMEOUT_MS};
        PRAGMA query_only = 1;
        PRAGMA foreign_keys = ON;
        PRAGMA cache_size = {READER_CACHE_SIZE_KIB};
        PRAGMA temp_store = MEMORY;
        PRAGMA mmap_size = {MMAP_SIZE_BYTES};
        "#
    ))
    .context("configure SQLite reader pragmas")?;
    conn.set_prepared_statement_cache_capacity(STMT_CACHE_CAPACITY);
    Ok(())
}

fn open_reader_connection(db_path: &Path) -> Result<Connection> {
    let read_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let reader = Connection::open_with_flags(db_path, read_flags)
        .with_context(|| format!("open SQLite read-only connection for {}", db_path.display()))?;
    configure_reader_connection(&reader)?;
    Ok(reader)
}

struct ReaderPoolState {
    idle: VecDeque<Connection>,
    created: usize,
    last_expand_failure: Option<Instant>,
}

/// Panic-safe reservation guard ensuring a failed/unwinding reader open never leaks a slot.
struct ExpandSlotGuard<'a> {
    pool: &'a ReaderPool,
    committed: bool,
}

impl Drop for ExpandSlotGuard<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Ok(mut guard) = self.pool.state.lock() {
            guard.created = guard.created.saturating_sub(1);
            guard.last_expand_failure = Some(Instant::now());
            self.pool.available.notify_one();
        }
    }
}

/// On-demand scaling read-only SQLite pool:
/// - Pre-warms 1 read-only connection on open (preserving macOS's default 256 FD limit and RAM
///   when idle or running dozens of parallel unit tests).
/// - Transparently expands up to `max_readers` (`4..=8`) under concurrent read bursts.
/// - Gracefully reuses existing open readers with cooldown if the OS temporarily hits `EMFILE`.
struct ReaderPool {
    db_path: PathBuf,
    max_readers: usize,
    state: Mutex<ReaderPoolState>,
    available: Condvar,
}

impl ReaderPool {
    fn new(db_path: PathBuf, max_readers: usize, initial_reader: Connection) -> Self {
        let mut idle = VecDeque::with_capacity(max_readers);
        idle.push_back(initial_reader);
        Self {
            db_path,
            max_readers,
            state: Mutex::new(ReaderPoolState {
                idle,
                created: 1,
                last_expand_failure: None,
            }),
            available: Condvar::new(),
        }
    }

    #[cfg(test)]
    fn opened_count(&self) -> usize {
        self.state.lock().map(|s| s.created).unwrap_or(0)
    }

    fn checkout(&self) -> Result<Connection> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| anyhow!("SQLite read pool mutex poisoned"))?;

        loop {
            if let Some(conn) = guard.idle.pop_back() {
                return Ok(conn);
            }

            let expand_cooled_down = guard
                .last_expand_failure
                .map(|t| t.elapsed() >= EXPAND_RETRY_COOLDOWN)
                .unwrap_or(true);

            if guard.created < self.max_readers && (guard.created == 0 || expand_cooled_down) {
                // Reserve a slot under an unwind-safe guard before dropping the mutex to open SQLite.
                guard.created += 1;
                drop(guard);

                let mut slot_guard = ExpandSlotGuard {
                    pool: self,
                    committed: false,
                };
                match open_reader_connection(&self.db_path) {
                    Ok(conn) => {
                        slot_guard.committed = true;
                        return Ok(conn);
                    }
                    Err(err) => {
                        // Drop guard decrements `created`, stamps `last_expand_failure`, and wakes waiters.
                        drop(slot_guard);
                        guard = self
                            .state
                            .lock()
                            .map_err(|_| anyhow!("SQLite read pool mutex poisoned"))?;
                        if guard.created == 0 {
                            return Err(err);
                        }
                        tracing::warn!(
                            db = %self.db_path.display(),
                            opened_readers = guard.created,
                            "unable to expand SQLite read pool; waiting for existing reader: {err}"
                        );
                        if let Some(conn) = guard.idle.pop_back() {
                            return Ok(conn);
                        }
                        guard = self
                            .available
                            .wait(guard)
                            .map_err(|_| anyhow!("SQLite read pool condvar poisoned"))?;
                        continue;
                    }
                }
            }

            guard = self
                .available
                .wait(guard)
                .map_err(|_| anyhow!("SQLite read pool condvar poisoned"))?;
        }
    }

    fn checkin(&self, conn: Connection) {
        if let Ok(mut guard) = self.state.lock() {
            guard.idle.push_back(conn);
            self.available.notify_one();
        }
    }
}

enum PooledReadConnInner<'a> {
    Pooled {
        pool: &'a ReaderPool,
        conn: Option<Connection>,
    },
    Single(MutexGuard<'a, Connection>),
}

/// RAII handle to a read-only SQLite connection checked out from [`SqlitePool`].
/// Automatically returns the connection to the pool (or releases the writer mutex in
/// single-connection fallback mode) on drop.
pub struct PooledReadConn<'a>(PooledReadConnInner<'a>);

impl Deref for PooledReadConn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        match &self.0 {
            PooledReadConnInner::Pooled { conn, .. } => conn
                .as_ref()
                .expect("pooled SQLite reader connection present until Drop"),
            PooledReadConnInner::Single(guard) => guard,
        }
    }
}

impl Drop for PooledReadConn<'_> {
    fn drop(&mut self) {
        if let PooledReadConnInner::Pooled { pool, conn } = &mut self.0 {
            if let Some(c) = conn.take() {
                pool.checkin(c);
            }
        }
    }
}

/// Physical SQLite WAL connection pool with:
/// - 1 serialized writer handle (`Mutex<Connection>`) using `TransactionBehavior::Immediate`
/// - `4..=8` lock-free read-only handles (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`,
///   `PRAGMA query_only = 1`) managed via a zero-head-of-line-blocking lazy-scaling checkout pool
/// - Automatic single-connection fallback for `:memory:` databases or `KEEL_STORE_SINGLE_CONN=1`.
pub struct SqlitePool {
    writer: Mutex<Connection>,
    readers: Option<ReaderPool>,
    single_conn: bool,
}

impl SqlitePool {
    /// Open a file-backed (or `:memory:`) SQLite WAL pool and run `init_fn` on the writer
    /// before initializing the read-only pool connections.
    pub fn open_with_init<F>(db_path: &Path, init_fn: F) -> Result<Self>
    where
        F: FnOnce(&mut Connection) -> Result<()>,
    {
        Self::open_with_options(db_path, single_conn_env_enabled(), None, init_fn)
    }

    /// Open a SQLite pool with explicit single-connection override and optional reader pool size.
    pub fn open_with_options<F>(
        db_path: &Path,
        force_single_conn: bool,
        reader_count_override: Option<usize>,
        init_fn: F,
    ) -> Result<Self>
    where
        F: FnOnce(&mut Connection) -> Result<()>,
    {
        let in_memory = is_in_memory_path(db_path);
        let single_conn = force_single_conn || in_memory;

        let mut writer = if in_memory {
            Connection::open_in_memory().context("open in-memory SQLite database")?
        } else {
            let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            Connection::open_with_flags(db_path, flags)
                .with_context(|| format!("open SQLite writer database {}", db_path.display()))?
        };

        configure_writer_connection(&writer)?;
        init_fn(&mut writer)?;
        // Refresh SQLite query planner statistics for newly created/un-analyzed tables within
        // `analysis_limit = 400` rows per index (SQLite recommended startup mask 0x10002).
        let _ = writer.execute_batch("PRAGMA optimize = 0x10002;");

        let readers = if !single_conn {
            let max_readers = reader_count_override
                .unwrap_or_else(default_reader_count)
                .clamp(MIN_READERS, MAX_READERS);
            let initial_reader = open_reader_connection(db_path)?;
            Some(ReaderPool::new(
                db_path.to_path_buf(),
                max_readers,
                initial_reader,
            ))
        } else {
            None
        };

        Ok(Self {
            writer: Mutex::new(writer),
            readers,
            single_conn,
        })
    }

    /// Open an in-memory SQLite pool (always runs in single-connection fallback mode).
    #[cfg(test)]
    pub fn open_in_memory_with_init<F>(init_fn: F) -> Result<Self>
    where
        F: FnOnce(&mut Connection) -> Result<()>,
    {
        Self::open_with_options(Path::new(":memory:"), true, None, init_fn)
    }

    /// Whether the pool is currently running in single-connection fallback mode.
    pub fn is_single_conn(&self) -> bool {
        self.single_conn
    }

    /// Configured maximum read-only pool capacity (`0` when running in single-connection fallback).
    pub fn reader_count(&self) -> usize {
        self.readers.as_ref().map(|r| r.max_readers).unwrap_or(0)
    }

    /// Number of read-only connections currently opened in the lazy-scaling reader pool.
    #[cfg(test)]
    pub fn opened_reader_count(&self) -> usize {
        self.readers.as_ref().map(|r| r.opened_count()).unwrap_or(0)
    }

    /// Acquire the serialized writer handle directly.
    pub fn lock_write(&self) -> Result<MutexGuard<'_, Connection>> {
        self.writer
            .lock()
            .map_err(|_| anyhow!("SQLite store writer mutex poisoned"))
    }

    /// Check out an idle read-only connection from the reader pool (or fall back to the writer
    /// handle in single-connection mode). Returns automatically on drop.
    pub fn lock_read(&self) -> Result<PooledReadConn<'_>> {
        match self.readers {
            Some(ref pool) => {
                let conn = pool.checkout()?;
                Ok(PooledReadConn(PooledReadConnInner::Pooled {
                    pool,
                    conn: Some(conn),
                }))
            }
            None => Ok(PooledReadConn(PooledReadConnInner::Single(
                self.lock_write()?,
            ))),
        }
    }

    /// Execute a read-only closure on a pooled reader connection.
    pub fn read<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.lock_read()?;
        f(&conn)
    }

    /// Execute a closure on the exclusive writer connection.
    pub fn write<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T>,
    {
        let mut conn = self.lock_write()?;
        f(&mut conn)
    }

    /// Execute a closure inside a `BEGIN IMMEDIATE` write transaction on the exclusive writer.
    pub fn write_tx<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T>,
    {
        let mut conn = self.lock_write()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate SQLite write transaction")?;
        let out = f(&tx)?;
        tx.commit().context("commit SQLite write transaction")?;
        Ok(out)
    }
}

impl Drop for SqlitePool {
    fn drop(&mut self) {
        if let Ok(conn) = self.writer.lock() {
            // Bound both lock wait and planner scan work during shutdown so Drop never stalls.
            let _ = conn.execute_batch(&format!(
                "PRAGMA busy_timeout = {DROP_OPTIMIZE_BUSY_TIMEOUT_MS}; \
                 PRAGMA analysis_limit = {ANALYSIS_LIMIT_ROWS}; \
                 PRAGMA optimize;"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::sync::{Arc, Barrier};
    use tempfile::TempDir;

    #[test]
    fn test_pool_pragmas_lazy_scaling_and_query_only_enforcement() -> Result<()> {
        let tmp = TempDir::new()?;
        let db_path = tmp.path().join("pool_test.db");

        let pool = Arc::new(SqlitePool::open_with_options(
            &db_path,
            false,
            Some(4),
            |conn| {
                conn.execute_batch("CREATE TABLE kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);")?;
                Ok(())
            },
        )?);

        assert!(!pool.is_single_conn());
        assert_eq!(pool.reader_count(), 4);
        assert_eq!(
            pool.opened_reader_count(),
            1,
            "pool pre-warms 1 reader on open and scales lazily up to max_readers"
        );

        // Verify writer pragmas
        pool.write(|conn| {
            let journal: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            let cache: i64 = conn.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
            let temp_store: i64 = conn.query_row("PRAGMA temp_store", [], |r| r.get(0))?;
            let journal_limit: i64 =
                conn.query_row("PRAGMA journal_size_limit", [], |r| r.get(0))?;
            let analysis_limit: i64 =
                conn.query_row("PRAGMA analysis_limit", [], |r| r.get(0))?;
            assert_eq!(journal.to_ascii_lowercase(), "wal");
            assert_eq!(cache, WRITER_CACHE_SIZE_KIB);
            assert_eq!(temp_store, 2); // 2 == MEMORY
            assert_eq!(journal_limit, JOURNAL_SIZE_LIMIT_BYTES);
            assert_eq!(analysis_limit, ANALYSIS_LIMIT_ROWS);
            Ok(())
        })?;

        // Verify write_tx uses BEGIN IMMEDIATE and persists cleanly
        pool.write_tx(|tx| {
            tx.execute(
                "INSERT INTO kv (k, v) VALUES (?1, ?2)",
                params!["hello", "world"],
            )?;
            Ok(())
        })?;

        // Verify reader pragmas and query_only = 1 enforcement
        pool.read(|conn| {
            let query_only: i64 = conn.query_row("PRAGMA query_only", [], |r| r.get(0))?;
            let cache: i64 = conn.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
            let temp_store: i64 = conn.query_row("PRAGMA temp_store", [], |r| r.get(0))?;
            assert_eq!(query_only, 1);
            assert_eq!(cache, READER_CACHE_SIZE_KIB);
            assert_eq!(temp_store, 2);

            let val: String = conn
                .prepare_cached("SELECT v FROM kv WHERE k = ?1")?
                .query_row(params!["hello"], |r| r.get(0))?;
            assert_eq!(val, "world");

            // Attempting to write on a read pool handle must fail cleanly.
            let write_attempt =
                conn.execute("INSERT INTO kv (k, v) VALUES ('bad', 'write')", []);
            assert!(
                write_attempt.is_err(),
                "read pool handle must reject writes due to SQLITE_OPEN_READ_ONLY + query_only=1"
            );
            Ok(())
        })?;

        // Verify 4 concurrent readers expand the pool up to capacity = 4 cleanly.
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let p = pool.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || -> Result<String> {
                let conn = p.lock_read()?;
                b.wait();
                let v: String = conn
                    .prepare_cached("SELECT v FROM kv WHERE k = ?1")?
                    .query_row(params!["hello"], |r| r.get(0))?;
                Ok(v)
            }));
        }
        for h in handles {
            assert_eq!(h.join().unwrap()?, "world");
        }
        assert_eq!(pool.opened_reader_count(), 4);

        Ok(())
    }

    #[test]
    fn test_pool_in_memory_and_single_conn_fallback() -> Result<()> {
        assert!(is_in_memory_path(Path::new(":memory:")));
        assert!(is_in_memory_path(Path::new("file:memdb1?mode=memory&cache=shared")));

        let mem = SqlitePool::open_in_memory_with_init(|conn| {
            conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY);")?;
            Ok(())
        })?;
        assert!(mem.is_single_conn());
        assert_eq!(mem.reader_count(), 0);
        mem.write_tx(|tx| {
            tx.execute("INSERT INTO t (id) VALUES (1)", [])?;
            Ok(())
        })?;
        let count: i64 = mem.read(|conn| {
            Ok(conn
                .prepare_cached("SELECT COUNT(*) FROM t")?
                .query_row([], |r| r.get(0))?)
        })?;
        assert_eq!(count, 1);

        let tmp = TempDir::new()?;
        let db_path = tmp.path().join("single_fallback.db");
        let fallback = SqlitePool::open_with_options(&db_path, true, None, |conn| {
            conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY);")?;
            Ok(())
        })?;
        assert!(fallback.is_single_conn());
        assert_eq!(fallback.reader_count(), 0);
        fallback.write_tx(|tx| {
            tx.execute("INSERT INTO t (id) VALUES (42)", [])?;
            Ok(())
        })?;
        let fetched: i64 = fallback.read(|conn| {
            Ok(conn.query_row("SELECT id FROM t WHERE id = 42", [], |r| r.get(0))?)
        })?;
        assert_eq!(fetched, 42);

        Ok(())
    }

    #[test]
    fn test_reader_pool_expansion_failure_no_slot_leak_and_cooldown() -> Result<()> {
        let tmp = TempDir::new()?;
        let real_db = tmp.path().join("real.db");
        {
            let writer = Connection::open(&real_db)?;
            configure_writer_connection(&writer)?;
            writer.execute_batch("CREATE TABLE t (v INTEGER PRIMARY KEY); INSERT INTO t VALUES (7);")?;
        }
        let initial_reader = open_reader_connection(&real_db)?;
        let missing_db = tmp.path().join("does-not-exist-subdir").join("missing.db");
        let pool = Arc::new(ReaderPool::new(missing_db, 4, initial_reader));

        // Hold the sole live reader in the main thread so a second checkout attempts expansion.
        let held = pool.checkout()?;
        assert_eq!(pool.opened_count(), 1);

        let pool_bg = pool.clone();
        let waiter = std::thread::spawn(move || -> Result<i64> {
            let conn = pool_bg.checkout()?;
            let v: i64 = conn.query_row("SELECT v FROM t", [], |r| r.get(0))?;
            pool_bg.checkin(conn);
            Ok(v)
        });

        // Wait briefly until the waiter hits the failed expansion, arms cooldown, and blocks.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let armed = pool
                .state
                .lock()
                .map(|st| st.last_expand_failure.is_some())
                .unwrap_or(false);
            if armed {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        {
            let st = pool.state.lock().unwrap();
            assert_eq!(
                st.created, 1,
                "ExpandSlotGuard must restore created count after open failure (no slot leak)"
            );
            assert!(
                st.last_expand_failure.is_some(),
                "failed expansion must arm EXPAND_RETRY_COOLDOWN"
            );
        }

        // Returning the held reader wakes the waiting thread cleanly without retrying open.
        pool.checkin(held);
        assert_eq!(waiter.join().unwrap()?, 7);
        assert_eq!(pool.opened_count(), 1);

        Ok(())
    }
}
