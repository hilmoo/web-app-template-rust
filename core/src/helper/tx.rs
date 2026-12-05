use sqlx::{PgConnection, PgPool};

use super::dberr::DbInternal;

/// Runs `f` inside a transaction, committing only when it succeeds; an error or drop rolls back.
/// Queries inside must use the connection passed in, never the pool.
pub async fn with_tx<T, E, F>(pool: &PgPool, f: F) -> Result<T, E>
where
    E: From<DbInternal>,
    F: for<'c> AsyncFnOnce(&'c mut PgConnection) -> Result<T, E>,
{
    let mut tx = pool.begin().await.map_err(|source| DbInternal {
        op: "begin transaction",
        source,
    })?;
    let out = f(&mut tx).await?;
    tx.commit().await.map_err(|source| DbInternal {
        op: "commit transaction",
        source,
    })?;
    Ok(out)
}
