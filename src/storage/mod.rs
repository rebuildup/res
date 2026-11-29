//! Persistent storage contract: schema, connections, transactions.
//!
//! Contract: `docs/specs/storage.md` (REQ-DATA-05..13, REQ-PRN-01).
//! Verified assumptions: `docs/verification/phase0/P0-01-sqlite.md`,
//! `P0-08-review-failure-modes.md`.

mod model;
mod repo;
pub mod retention;
mod schema;

pub use model::*;
pub use repo::Db;
pub use schema::SCHEMA_VERSION;

use std::fmt;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

/// Writer `busy_timeout` initial value (REQ-DATA-07: 2000–5000 ms).
const WRITER_BUSY_TIMEOUT: Duration = Duration::from_millis(3000);
/// Query `busy_timeout` (REQ-DATA-07: separated, 50–250 ms).
const QUERY_BUSY_TIMEOUT: Duration = Duration::from_millis(100);

/// Storage-layer error taxonomy (REQ-DATA-10).
#[derive(Debug)]
pub enum StorageError {
    /// Database file does not exist (query-side only; writers create it).
    Missing,
    /// File exists but is not a readable SQLite database.
    Corrupt(String),
    /// Lock could not be acquired within `busy_timeout`.
    Busy,
    /// Write capacity exhausted (`SQLITE_FULL`).
    Full,
    /// Schema migration failure.
    Migration(String),
    /// Any other failure.
    Other(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "database does not exist"),
            Self::Corrupt(e) => write!(f, "database is corrupt: {e}"),
            Self::Busy => write!(f, "database is locked"),
            Self::Full => write!(f, "database is full"),
            Self::Migration(e) => write!(f, "migration failed: {e}"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::SqliteFailure(err, _) => match err.code {
                rusqlite::ErrorCode::DatabaseBusy => Self::Busy,
                rusqlite::ErrorCode::DiskFull => Self::Full,
                rusqlite::ErrorCode::NotADatabase => Self::Corrupt(err.extended_code.to_string()),
                _ => Self::Other(format!("sqlite error {:?}: {}", err.code, err)),
            },
            rusqlite::Error::QueryReturnedNoRows => Self::Other(e.to_string()),
            other => Self::Other(other.to_string()),
        }
    }
}

pub type StorageResult<T> = Result<T, StorageError>;

/// Map a storage error to the CLI exit-code contract (REQ-CLI-04).
pub fn exit_code_for(e: &StorageError) -> crate::output::ExitCode {
    use crate::output::ExitCode;
    match e {
        StorageError::Missing => ExitCode::NotFound,
        StorageError::Corrupt(_) | StorageError::Migration(_) => ExitCode::Database,
        StorageError::Busy | StorageError::Full | StorageError::Other(_) => ExitCode::Database,
    }
}

/// Which side of the read/write contract a connection serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbKind {
    /// Creates/initializes the DB; runs migrations; may change journal state.
    Writer,
    /// Read-only semantics: never creates, migrates, or changes journal
    /// settings; opened `READWRITE` without `CREATE` + `query_only=ON`
    /// (REQ-DATA-06, review R1).
    Query,
}

/// Open a connection with the contract pragmas for its kind.
///
/// Writers get WAL/NORMAL/FK/autocheckpoint + busy_timeout. Query
/// connections only get `query_only=ON` + their own busy_timeout and MUST
/// NOT run DDL or journal-changing pragmas.
pub fn open_connection(path: &Path, kind: DbKind) -> StorageResult<Connection> {
    if kind == DbKind::Query && !path.exists() {
        return Err(StorageError::Missing);
    }
    let flags = match kind {
        DbKind::Writer => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        DbKind::Query => OpenFlags::SQLITE_OPEN_READ_WRITE,
    };
    let conn = Connection::open_with_flags(path, flags).map_err(StorageError::from)?;
    match kind {
        DbKind::Writer => {
            conn.busy_timeout(WRITER_BUSY_TIMEOUT)
                .map_err(StorageError::from)?;
            conn.execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA synchronous=NORMAL;
                 PRAGMA foreign_keys=ON;
                 PRAGMA wal_autocheckpoint=256;",
            )
            .map_err(StorageError::from)?;
        }
        DbKind::Query => {
            conn.execute_batch("PRAGMA query_only=ON;")
                .map_err(StorageError::from)?;
            conn.busy_timeout(QUERY_BUSY_TIMEOUT)
                .map_err(StorageError::from)?;
        }
    }
    Ok(conn)
}

/// Verify the file at `path` is a readable SQLite database without creating
/// it (used by `doctor`/diagnostics).
pub fn probe_readable(path: &Path) -> StorageResult<()> {
    if !path.exists() {
        return Err(StorageError::Missing);
    }
    let conn = open_connection(path, DbKind::Query)?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(StorageError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-storage-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    use std::path::PathBuf;

    #[test]
    fn writer_initializes_and_query_reads() {
        let dir = tmpdir();
        let db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let journal: String = db
            .conn()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal.to_lowercase(), "wal");
        drop(db);

        // After clean close, -wal/-shm are gone; query open still works (R1).
        let shm = dir.join("t.sqlite3-shm");
        let wal = dir.join("t.sqlite3-wal");
        assert!(!shm.exists() && !wal.exists());
        let q = Db::open_query(&dir.join("t.sqlite3")).unwrap();
        assert!(q.conn().is_autocommit());
    }

    #[test]
    fn query_connection_rejects_writes() {
        let dir = tmpdir();
        let path = dir.join("t.sqlite3");
        drop(Db::open_writer(&path).unwrap());
        let q = Db::open_query(&path).unwrap();
        let res = q.conn().execute(
            "INSERT INTO environment (environment_id, created_at) VALUES ('x', 0)",
            [],
        );
        assert!(res.is_err());
    }

    #[test]
    fn query_open_missing_db_fails() {
        let dir = tmpdir();
        let res = Db::open_query(&dir.join("nope.sqlite3"));
        assert!(matches!(res, Err(StorageError::Missing)));
    }

    #[test]
    fn corrupt_file_is_reported() {
        let dir = tmpdir();
        let path = dir.join("bad.sqlite3");
        std::fs::write(&path, b"this is not sqlite").unwrap();
        let res = probe_readable(&path);
        assert!(matches!(
            res,
            Err(StorageError::Corrupt(_)) | Err(StorageError::Other(_))
        ));
    }
}
