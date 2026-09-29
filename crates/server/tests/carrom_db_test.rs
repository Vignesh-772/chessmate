//! The carrom database: that it can be made from nothing, that its platform
//! tables are chess's, and that its money tables refuse what they must.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use server::carrom::db;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

fn url_for(name: &str) -> String {
    ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + name
}

async fn drop_database(name: &str) {
    let statement: &'static str =
        Box::leak(format!(r#"drop database if exists "{name}" with (force)"#).into_boxed_str());
    if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
        let _ = admin.execute(statement).await;
    }
}

/// A fresh carrom database, made the way the server makes it.
async fn carrom_db() -> (PgPool, String) {
    let name = format!("carrom_test_{}", Uuid::new_v4().simple());
    db::ensure_database(&url_for(&name))
        .await
        .expect("the server must be able to create its own carrom database locally");
    let pool = PgPool::connect(&url_for(&name)).await.expect("connect");
    db::migrate(&pool).await.expect("carrom migrations apply");
    (pool, name)
}

#[tokio::test]
async fn a_missing_carrom_database_is_created_and_a_present_one_is_left_alone() {
    let name = format!("carrom_test_{}", Uuid::new_v4().simple());
    db::ensure_database(&url_for(&name)).await.expect("created");
    db::ensure_database(&url_for(&name))
        .await
        .expect("a second boot against an existing database must not fail");
    let pool = PgPool::connect(&url_for(&name))
        .await
        .expect("the database ensure_database made is connectable");
    db::migrate(&pool).await.expect("and migratable");
    db::migrate(&pool)
        .await
        .expect("re-running migrations on every boot is a no-op");
    pool.close().await;
    drop_database(&name).await;
}

type Column = (String, String, String, String, Option<String>);

async fn columns(pool: &PgPool, table: &str) -> Vec<Column> {
    sqlx::query_as(
        "select table_name::text, column_name::text, data_type::text, is_nullable::text, \
                column_default::text \
           from information_schema.columns \
          where table_schema = 'public' and table_name = $1 \
          order by column_name",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .expect("read columns")
}

#[tokio::test]
async fn the_platform_tables_have_identical_columns_in_both_databases() {
    // The same `store::*` SQL runs against both databases (ADR 0011). A chess
    // migration that changes one of these tables must be copied into
    // migrations_carrom, and this is what notices when it was not.
    let chess_name = format!("chessmate_platform_{}", Uuid::new_v4().simple());
    let create: &'static str =
        Box::leak(format!(r#"create database "{chess_name}""#).into_boxed_str());
    let mut admin = PgConnection::connect(ADMIN_URL)
        .await
        .expect("reach Postgres");
    admin.execute(create).await.expect("create chess database");
    let chess = PgPool::connect(&url_for(&chess_name))
        .await
        .expect("connect");
    server::store::migrate(&chess)
        .await
        .expect("chess migrations");
    let (carrom, carrom_name) = carrom_db().await;

    for table in [
        "users",
        "identities",
        "refresh_tokens",
        "app_config",
        "deletion_requests",
        "push_tokens",
        "blocks",
        "reports",
    ] {
        let expected = columns(&chess, table).await;
        assert!(!expected.is_empty(), "chess has a `{table}` table");
        assert_eq!(
            columns(&carrom, table).await,
            expected,
            "carrom's `{table}` must match chess's column for column, or shared store code \
             breaks on one database only"
        );
    }

    chess.close().await;
    carrom.close().await;
    drop_database(&chess_name).await;
    drop_database(&carrom_name).await;
}

async fn a_user(pool: &PgPool) -> Uuid {
    server::store::create_user_with_identity(
        pool,
        "Tester",
        server::auth::jwt::AgeBracket::Adult,
        "device",
        &format!("carrom-db-test-{}", Uuid::new_v4().simple()),
    )
    .await
    .expect("the shared account code works against the carrom database")
    .id
}

async fn balance(pool: &PgPool, user: Uuid) -> (i64, i64) {
    sqlx::query_as("select coins, room_cards from wallets where user_id = $1")
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
        .unwrap_or((0, 0))
}

async fn entry(pool: &PgPool, user: Uuid, coins: i64, key: &str) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "insert into ledger (user_id, delta_coins, reason, idempotency_key) \
         values ($1, $2, 'admin', $3) on conflict (idempotency_key) do nothing",
    )
    .bind(user)
    .bind(coins)
    .bind(key)
    .execute(pool)
    .await
    .map(|done| done.rows_affected())
}

#[tokio::test]
async fn a_ledger_entry_moves_the_wallet_and_a_replay_moves_nothing() {
    let (pool, name) = carrom_db().await;
    let user = a_user(&pool).await;

    entry(&pool, user, 300, "test:grant").await.expect("grant");
    assert_eq!(
        balance(&pool, user).await,
        (300, 0),
        "the wallet follows the ledger"
    );

    let replayed = entry(&pool, user, 300, "test:grant").await.expect("replay");
    assert_eq!(replayed, 0, "a replayed key inserts nothing");
    assert_eq!(
        balance(&pool, user).await,
        (300, 0),
        "and so changes no balance: money moves once per key"
    );

    pool.close().await;
    drop_database(&name).await;
}

#[tokio::test]
async fn an_entry_that_would_overdraw_fails_whole() {
    let (pool, name) = carrom_db().await;
    let user = a_user(&pool).await;
    entry(&pool, user, 100, "test:grant").await.unwrap();

    let overdraw = entry(&pool, user, -101, "test:spend").await;
    assert!(
        overdraw.is_err(),
        "the wallet CHECK must refuse a negative balance"
    );
    assert_eq!(
        balance(&pool, user).await,
        (100, 0),
        "the balance is untouched"
    );
    let recorded: Option<(i64,)> =
        sqlx::query_as("select id from ledger where idempotency_key = 'test:spend'")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert!(
        recorded.is_none(),
        "a refused spend leaves no entry behind, or the ledger and wallet disagree"
    );

    pool.close().await;
    drop_database(&name).await;
}

#[tokio::test]
async fn the_ledger_is_append_only() {
    let (pool, name) = carrom_db().await;
    let user = a_user(&pool).await;
    entry(&pool, user, 50, "test:grant").await.unwrap();

    let edited =
        sqlx::query("update ledger set delta_coins = 5000 where idempotency_key = 'test:grant'")
            .execute(&pool)
            .await;
    assert!(
        edited.is_err(),
        "editing an entry rewrites history the wallet was built from; corrections are new entries"
    );

    pool.close().await;
    drop_database(&name).await;
}
