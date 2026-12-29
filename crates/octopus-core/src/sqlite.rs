//! SQLite files that several connections and processes share: the journal,
//! memory and the Orchestrator's board.
//!
//! They use write-ahead logging, which lets readers go on while one writes.
//! The mode is kept in the file. Set on every new connection, as a pool
//! does when it opens one, it needs a lock that `busy_timeout` does not
//! wait for, and fails with "database is locked" while another connection
//! writes. So it is set once, on a connection of its own, trying again
//! while the file is busy.

use std::time::Duration;

use sqlx::{
    ConnectOptions, Connection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous},
};

/// How long a connection waits for another's write.
/// SQLite keeps no queue of writers: on a slow disk one can wait long
/// while others take turns.
pub const BUSY: Duration = Duration::from_secs(30);

/// How long a connection may do nothing before it is closed. Each has a
/// thread, a cache and its own reading of the schema, 0.4 MB in all, and an
/// agent that waits for its model needs none. The next use opens one again,
/// in about a millisecond.
const IDLE: Duration = Duration::from_secs(3);

/// A pool of `connections` on the file `opts` names, in WAL mode. `opts`
/// sets no journal mode; a busy timeout is added, and commits wait for the
/// disk only at checkpoints (`synchronous = NORMAL`): with WAL that cannot
/// corrupt the file, and loses only the last commits, and only when the
/// computer itself stops. Each commit waiting for the disk made writers on
/// a slow one wait past any limit.
pub async fn wal_pool(
    opts: SqliteConnectOptions,
    connections: u32,
) -> Result<SqlitePool, sqlx::Error> {
    let opts = opts
        .busy_timeout(BUSY)
        .synchronous(SqliteSynchronous::Normal);
    let until = std::time::Instant::now() + BUSY;
    loop {
        match set_wal(&opts).await {
            Ok(()) => break,
            Err(e) if busy(&e) && std::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    }
    SqlitePoolOptions::new()
        .max_connections(connections)
        .idle_timeout(IDLE)
        .connect_with(opts)
        .await
}

async fn set_wal(opts: &SqliteConnectOptions) -> Result<(), sqlx::Error> {
    let mut c = opts.connect().await?;
    // Reading the mode takes no lock; most opens stop here.
    let now: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut c)
        .await?;
    let r = if now.eq_ignore_ascii_case("wal") {
        Ok(())
    } else {
        let set: String = sqlx::query_scalar("PRAGMA journal_mode = WAL")
            .fetch_one(&mut c)
            .await?;
        if set.eq_ignore_ascii_case("wal") {
            Ok(())
        } else {
            // SQLite answers with the mode it kept when it could not change.
            Err(sqlx::Error::Protocol(format!(
                "the database stayed in journal mode {set}"
            )))
        }
    };
    let _ = c.close().await;
    r
}

/// SQLITE_BUSY or SQLITE_LOCKED, in any of their extended forms.
fn busy(e: &sqlx::Error) -> bool {
    match e {
        sqlx::Error::Database(d) => d
            .code()
            .and_then(|c| c.parse::<i32>().ok())
            .is_some_and(|c| matches!(c & 0xff, 5 | 6)),
        // Where it could not change the mode, another held the file.
        sqlx::Error::Protocol(m) => m.contains("journal mode"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool that rests has no connection, and works again when used.
    #[tokio::test]
    async fn connections_nobody_uses_are_closed() {
        let d = tempfile::tempdir().expect("tmp");
        let opts = SqliteConnectOptions::new()
            .filename(d.path().join("rests.db"))
            .create_if_missing(true);
        let pool = wal_pool(opts, 4).await.expect("open");
        sqlx::query("CREATE TABLE t (n INTEGER)")
            .execute(&pool)
            .await
            .expect("write");
        let until = std::time::Instant::now() + 6 * IDLE;
        while pool.size() > 0 {
            assert!(std::time::Instant::now() < until, "{} left", pool.size());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM t")
            .fetch_one(&pool)
            .await
            .expect("read");
        assert_eq!(n, 0);
    }

    /// Many pools open one file and write to it at once; none fails for
    /// the lock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn many_pools_write_one_file_at_once() {
        let d = tempfile::tempdir().expect("tmp");
        let path = d.path().join("shared.db");
        let mut all = Vec::new();
        for w in 0..8 {
            let path = path.clone();
            all.push(tokio::spawn(async move {
                let opts = SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true);
                let pool = wal_pool(opts, 4).await.expect("open");
                sqlx::raw_sql("CREATE TABLE IF NOT EXISTS t (w INTEGER, i INTEGER)")
                    .execute(&pool)
                    .await
                    .expect("schema");
                for i in 0..50 {
                    sqlx::query("INSERT INTO t VALUES (?, ?)")
                        .bind(w)
                        .bind(i)
                        .execute(&pool)
                        .await
                        .expect("insert");
                }
            }));
        }
        for t in all {
            t.await.expect("writer");
        }
        let opts = SqliteConnectOptions::new().filename(&path);
        let pool = wal_pool(opts, 1).await.expect("open");
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(n, 8 * 50);
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .expect("mode");
        assert_eq!(mode, "wal");
    }
}
