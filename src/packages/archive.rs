//! The agent's packages as one archive, in and out of the cache.
//!
//! The archive is [`BASE`], whole, as `tar` writes it, gzipped. It is
//! never a file: `tar` writes it into a pipe that is read a piece at a
//! time, each piece a row, and reads it from a pipe the rows are
//! written to. So an archive of any size costs one piece of memory
//! and no disk beyond the packages themselves.

use std::process::Stdio;

use futures_util::StreamExt as _;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{ChildStderr, Command};

use super::{BASE, Error, Key};

/// The bytes of one piece: 4 MiB.
const PIECE: usize = 4 * 1024 * 1024;

/// The reader's view: one moment of the database for the whole read.
const SNAPSHOT: &str = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY";

/// Which generation of a set's archive is the current one.
const GENERATION: &str = "SELECT generation FROM requirements WHERE hash = $1";

/// A generation's pieces, in order.
const PIECES: &str = "SELECT bytes FROM requirements_chunks \
    WHERE hash = $1 AND generation = $2 ORDER BY position";

/// The generation after every one the set has had.
const NEXT: &str = "SELECT COALESCE(MAX(generation), 0) + 1 FROM requirements_chunks WHERE hash = $1";

/// One piece.
const PUT: &str = "INSERT INTO requirements_chunks (hash, generation, position, bytes) \
    VALUES ($1, $2, $3, $4)";

/// The set's row, at the new generation, checked now.
const CURRENT: &str = "INSERT INTO requirements (hash, generation, updated) VALUES ($1, $2, now()) \
    ON CONFLICT (hash) DO UPDATE SET generation = EXCLUDED.generation, updated = EXCLUDED.updated";

/// Every generation but the new one.
const FORGET: &str = "DELETE FROM requirements_chunks WHERE hash = $1 AND generation <> $2";

/// Unpack the set's archive into [`BASE`]: whether there was one.
///
/// The rules:
///
/// 1. **One moment of the database.** The row and every piece are
///    read in one transaction that sees the database as it was when
///    it began. A container replacing the archive meanwhile changes
///    nothing this read sees, so what is unpacked is one whole
///    archive, the old or the new, and never part of each.
/// 2. **No lock.** Reading waits for nothing and holds nothing, so
///    any number of containers unpack one archive at once.
/// 3. **Into nothing.** What [`BASE`] held is removed first: what is
///    there after is the archive's files and no other.
pub async fn restore(pool: &PgPool, key: &Key) -> Result<bool, Error> {
    let mut transaction = pool.begin().await?;
    // Rule 1.
    sqlx::query(SNAPSHOT).execute(&mut *transaction).await?;
    let generation: Option<(i64,)> = sqlx::query_as(GENERATION)
        .bind(key.hex())
        .fetch_optional(&mut *transaction)
        .await?;
    let Some((generation,)) = generation else {
        return Ok(false);
    };
    // Rule 3.
    empty().await?;

    let mut tar = Command::new("tar")
        .args(["-xzf", "-", "-C", BASE])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Tar)?;
    let mut pipe = tar.stdin.take().expect("stdin was piped");
    let stderr = tar.stderr.take();

    // The pieces are written and what tar says is read TOGETHER, so
    // neither pipe fills against the other. A tar that dies early
    // closes the pipe under the write, which is the exit's to report.
    let feed = async {
        let mut pieces = sqlx::query_as::<_, (Vec<u8>,)>(PIECES)
            .bind(key.hex())
            .bind(generation)
            .fetch(&mut *transaction);
        let mut outcome = Ok(());
        while let Some(piece) = pieces.next().await {
            match piece {
                Ok((bytes,)) => {
                    if pipe.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
        }
        let _ = pipe.shutdown().await;
        drop(pipe);
        outcome
    };
    let (fed, said) = futures_util::future::join(feed, said(stderr)).await;
    let status = tar.wait().await.map_err(Error::Tar)?;
    fed?;
    if !status.success() {
        return Err(Error::Archive {
            status: status.code(),
            output: said,
        });
    }
    transaction.commit().await?;
    Ok(true)
}

/// Pack [`BASE`] and make it the set's archive, checked now.
///
/// The rules:
///
/// 1. **Under the set's lock.** The caller holds it, so one container
///    writes a set at a time.
/// 2. **One transaction.** The new pieces, the row turned to them,
///    and the old pieces deleted are committed together or not at
///    all. A container that dies part way leaves the cache as it was.
/// 3. **Whole, every time.** An update writes the whole directory
///    again, and not what changed in it: a changed package removes
///    files as well as adding them, and a reader then needs one
///    archive and never a history of them.
pub async fn save(pool: &PgPool, key: &Key) -> Result<(), Error> {
    let mut transaction = pool.begin().await?;
    let (generation,): (i64,) = sqlx::query_as(NEXT)
        .bind(key.hex())
        .fetch_one(&mut *transaction)
        .await?;

    // gzip at its fastest: the archive is written once and read many
    // times, by containers that are waiting to start.
    let mut tar = Command::new("tar")
        .args(["-I", "gzip -1", "-cf", "-", "-C", BASE, "."])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Tar)?;
    let mut pipe = tar.stdout.take().expect("stdout was piped");
    let stderr = tar.stderr.take();

    let store = async {
        let mut position: i32 = 0;
        loop {
            let mut piece = vec![0u8; PIECE];
            let mut filled = 0;
            while filled < PIECE {
                let read = pipe.read(&mut piece[filled..]).await.map_err(Error::Tar)?;
                if read == 0 {
                    break;
                }
                filled += read;
            }
            if filled == 0 {
                return Ok::<(), Error>(());
            }
            piece.truncate(filled);
            sqlx::query(PUT)
                .bind(key.hex())
                .bind(generation)
                .bind(position)
                .bind(piece)
                .execute(&mut *transaction)
                .await?;
            position += 1;
            if filled < PIECE {
                return Ok(());
            }
        }
    };
    let (stored, said) = futures_util::future::join(store, said(stderr)).await;
    let status = tar.wait().await.map_err(Error::Tar)?;
    stored?;
    if !status.success() {
        return Err(Error::Archive {
            status: status.code(),
            output: said,
        });
    }

    sqlx::query(CURRENT)
        .bind(key.hex())
        .bind(generation)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(FORGET)
        .bind(key.hex())
        .bind(generation)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// [`BASE`], there and empty.
pub async fn empty() -> Result<(), Error> {
    match tokio::fs::remove_dir_all(BASE).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::Files(error)),
    }
    tokio::fs::create_dir_all(BASE).await.map_err(Error::Files)
}

/// Everything tar said on its stderr.
async fn said(stderr: Option<ChildStderr>) -> String {
    let mut text = Vec::new();
    if let Some(mut stderr) = stderr {
        let _ = stderr.read_to_end(&mut text).await;
    }
    String::from_utf8_lossy(&text).into_owned()
}
