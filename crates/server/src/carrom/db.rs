//! The Carrom Guys database: where it is, making sure it exists, and its
//! schema. Account and session queries are `crate::store`'s, run against this
//! pool (ADR 0011). Only carrom's own tables have queries in `carrom::store`.

use std::str::FromStr;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, Connection, PgPool};

/// Local development's carrom database: the same Postgres and credentials as
/// `infra/docker-compose.yml`, and a database of its own.
pub const DEFAULT_URL: &str = "postgres://chessmate:chessmate@localhost:5432/carrom";

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database url is not valid: {0}")]
    BadUrl(sqlx::Error),
    #[error("could not create database `{name}`: {source}")]
    Create { name: String, source: sqlx::Error },
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Applies carrom's migrations, which are separate from chess's and tracked in
/// this database's own `_sqlx_migrations`.
///
/// # Errors
/// If the database is unreachable or a migration fails.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::migrate!("./migrations_carrom")
        .run(pool)
        .await
        .map_err(|e| sqlx::Error::Migrate(Box::new(e)))
}

/// Creates the database `url` names if it does not exist yet.
///
/// So that a fresh checkout runs with nothing but `docker compose up`: the
/// compose file's init only makes the chess database, and only on an empty
/// volume. In production the role usually lacks `CREATEDB`; then this fails,
/// the caller logs it, and the database is created by hand once.
///
/// # Errors
/// [`DbError::Create`] if the database is missing and could not be made.
pub async fn ensure_database(url: &str) -> Result<(), DbError> {
    let options = PgConnectOptions::from_str(url).map_err(DbError::BadUrl)?;
    let Some(name) = options.get_database().map(str::to_owned) else {
        return Ok(());
    };

    match options.connect().await {
        Ok(connection) => {
            let _ = connection.close().await;
            return Ok(());
        }
        // 3D000 is invalid_catalog_name: the server is there, the database is not.
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("3D000") => {}
        // Anything else (Postgres down, bad password) is not ours to fix here,
        // and the lazy pool reports it through /carrom/v1/health.
        Err(_) => return Ok(()),
    }

    let mut admin = options
        .clone()
        .database("postgres")
        .connect()
        .await
        .map_err(|source| DbError::Create {
            name: name.clone(),
            source,
        })?;
    // Identifiers cannot be bound as parameters. The name comes from our own
    // configuration, and doubling quotes is Postgres's quoting rule.
    let statement = format!(r#"create database "{}""#, name.replace('"', "\"\""));
    let created = sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
        .execute(&mut admin)
        .await;
    let _ = admin.close().await;
    match created {
        Ok(_) => Ok(()),
        // 42P04 is duplicate_database: another instance won the race, fine.
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42P04") => Ok(()),
        Err(source) => Err(DbError::Create { name, source }),
    }
}

/// A lazy pool, like chess's: the server boots with the database down and
/// health reports it, rather than the process refusing to start.
///
/// # Errors
/// [`DbError::BadUrl`] if `url` cannot be parsed.
pub fn lazy_pool(url: &str) -> Result<PgPool, DbError> {
    PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect_lazy(url)
        .map_err(DbError::BadUrl)
}
