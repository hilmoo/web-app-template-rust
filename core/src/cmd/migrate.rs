use std::collections::HashSet;

use anyhow::{Context, bail};
use clap::Subcommand;
use sqlx::Connection;
use sqlx::PgConnection;
use sqlx::migrate::Migrate;

use crate::config::Config;
use crate::db::MIGRATOR;

const MIGRATIONS_TABLE: &str = "_sqlx_migrations";

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Migrate the DB to the most recent version available
    Up,
    /// Migrate the DB to a specific version
    UpTo { version: i64 },
    /// Print the current migration version
    Version,
    /// Force set a migration version (clears dirty state)
    Force { version: i64 },
}

pub async fn run(cfg: &Config, action: Action) -> anyhow::Result<()> {
    let mut conn = PgConnection::connect(&cfg.database_url)
        .await
        .context("connect to database")?;
    match action {
        Action::Up => up(&mut conn, None).await,
        Action::UpTo { version } => up(&mut conn, Some(version)).await,
        Action::Version => version(&mut conn).await,
        Action::Force { version } => force(&mut conn, version).await,
    }
}

async fn pending_versions(conn: &mut PgConnection, target: Option<i64>) -> anyhow::Result<Vec<i64>> {
    conn.ensure_migrations_table(MIGRATIONS_TABLE).await?;
    let applied: HashSet<i64> = conn
        .list_applied_migrations(MIGRATIONS_TABLE)
        .await?
        .iter()
        .map(|m| m.version)
        .collect();
    Ok(MIGRATOR
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
        .map(|m| m.version)
        .filter(|v| !applied.contains(v) && target.is_none_or(|t| *v <= t))
        .collect())
}

async fn up(conn: &mut PgConnection, target: Option<i64>) -> anyhow::Result<()> {
    let label = target.map_or_else(|| "up".to_string(), |v| format!("up-to {v}"));
    if pending_versions(conn, target).await?.is_empty() {
        output(&format!("migrate {label}: no changes"));
        return Ok(());
    }
    match target {
        Some(v) => MIGRATOR.run_to(v, &mut *conn).await,
        None => MIGRATOR.run(&mut *conn).await,
    }
    .with_context(|| format!("migrate {label}"))
}

async fn version(conn: &mut PgConnection) -> anyhow::Result<()> {
    conn.ensure_migrations_table(MIGRATIONS_TABLE).await?;
    let applied = conn.list_applied_migrations(MIGRATIONS_TABLE).await?;
    let Some(latest) = applied.iter().map(|m| m.version).max() else {
        bail!("version: no migration applied");
    };
    let dirty = conn.dirty_version(MIGRATIONS_TABLE).await?.is_some();
    output(&format!("current version: {latest} (dirty={dirty})"));
    Ok(())
}

/// Marks `version` as successfully applied without running it, discarding any failed attempt.
async fn force(conn: &mut PgConnection, version: i64) -> anyhow::Result<()> {
    let Some(migration) = MIGRATOR.iter().find(|m| m.version == version) else {
        bail!("unknown migration version {version}");
    };
    conn.ensure_migrations_table(MIGRATIONS_TABLE).await?;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES ($1, $2, TRUE, $3, 0) \
         ON CONFLICT (version) DO UPDATE SET success = TRUE",
    )
    .bind(version)
    .bind(migration.description.as_ref())
    .bind(migration.checksum.as_ref())
    .execute(conn)
    .await?;
    Ok(())
}

#[expect(clippy::print_stdout, reason = "CLI output")]
fn output(msg: &str) {
    println!("{msg}");
}
