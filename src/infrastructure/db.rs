//! One small query layer over PostgreSQL and SQLite.
//!
//! Queries are written once, with `?` for each value, and work on both. Values travel as
//! bound parameters, never as SQL text. Identifiers and dates are stored in SQLite in the
//! same text form this server has always written, so an existing file keeps working.

use std::str::FromStr;
use std::time::Duration;

use chrono::DateTime;
use futures::future::BoxFuture;
use serde_json::Value;
use sqlx::postgres::{PgArguments, PgConnectOptions, PgPool, PgPoolOptions, PgRow, PgSslMode};
use sqlx::sqlite::{SqliteArguments, SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::{AssertSqlSafe, Column, Executor, Postgres, Row as _, Sqlite, TypeInfo};
use uuid::Uuid;

use crate::config::{Config, Database};
use crate::core::time::{Time, iso, now};

pub type Id = Uuid;
pub type DbResult<T> = std::result::Result<T, sqlx::Error>;

const SQLITE_TIME: &str = "%Y-%m-%d %H:%M:%S%.3f +00:00";

/// A value bound into a query.
#[derive(Debug, Clone)]
pub enum Val {
    Null,
    Text(String),
    Int(i64),
    Bool(bool),
    Time(Time),
    Id(Id),
    /// PostgreSQL type name and value. SQLite stores the value as text.
    Enum(&'static str, &'static str),
}

/// A type that can be a column.
pub trait Field: Sized {
    fn to_val(&self) -> Val;
    /// The form the value takes in a response.
    fn json(&self) -> Value;
    fn from_row(row: &Row, column: &str) -> DbResult<Self>;
}

impl<T: Field> From<&T> for Val {
    fn from(value: &T) -> Self {
        value.to_val()
    }
}

impl From<&str> for Val {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

/// Builds the values of a query: `vals![id, "TEXT", 5i64]`.
#[macro_export]
macro_rules! vals {
    ($($value:expr),* $(,)?) => { vec![$($crate::infrastructure::db::Val::from(&$value)),*] };
}

impl From<&&str> for Val {
    fn from(value: &&str) -> Self {
        Self::Text((*value).to_owned())
    }
}

pub enum Row {
    Pg(PgRow),
    Lite(SqliteRow),
}

impl Row {
    pub fn get<T: Field>(&self, column: &str) -> DbResult<T> {
        T::from_row(self, column)
    }

    fn is_null(&self, column: &str) -> DbResult<bool> {
        use sqlx::ValueRef;
        Ok(match self {
            Self::Pg(row) => row.try_get_raw(column)?.is_null(),
            Self::Lite(row) => row.try_get_raw(column)?.is_null(),
        })
    }

    fn text(&self, column: &str) -> DbResult<String> {
        // Unchecked, so a PostgreSQL enumeration reads as its label.
        match self {
            Self::Pg(row) => row.try_get_unchecked(column),
            Self::Lite(row) => row.try_get_unchecked(column),
        }
    }
}

fn unreadable(column: &str, error: impl std::error::Error + Send + Sync + 'static) -> sqlx::Error {
    sqlx::Error::ColumnDecode { index: column.to_owned(), source: Box::new(error) }
}

impl Field for String {
    fn to_val(&self) -> Val {
        Val::Text(self.clone())
    }
    fn json(&self) -> Value {
        self.as_str().into()
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        row.text(column)
    }
}

impl Field for i64 {
    fn to_val(&self) -> Val {
        Val::Int(*self)
    }
    fn json(&self) -> Value {
        (*self).into()
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        match row {
            Row::Pg(row) if row.column(column).type_info().name() == "INT4" => {
                row.try_get::<i32, _>(column).map(Self::from)
            }
            Row::Pg(row) => row.try_get(column),
            Row::Lite(row) => row.try_get_unchecked(column),
        }
    }
}

impl Field for bool {
    fn to_val(&self) -> Val {
        Val::Bool(*self)
    }
    fn json(&self) -> Value {
        (*self).into()
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        match row {
            Row::Pg(row) => row.try_get(column),
            Row::Lite(row) => row.try_get_unchecked(column),
        }
    }
}

impl Field for Time {
    fn to_val(&self) -> Val {
        Val::Time(*self)
    }
    fn json(&self) -> Value {
        iso(*self).into()
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        match row {
            Row::Pg(row) => row.try_get(column),
            Row::Lite(_) => {
                let raw = row.text(column)?;
                DateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M:%S%.f %:z")
                    .map(|time| time.to_utc())
                    .map_err(|error| unreadable(column, error))
            }
        }
    }
}

impl Field for Id {
    fn to_val(&self) -> Val {
        Val::Id(*self)
    }
    fn json(&self) -> Value {
        self.to_string().into()
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        match row {
            Row::Pg(row) => row.try_get(column),
            Row::Lite(_) => Self::from_str(&row.text(column)?).map_err(|error| unreadable(column, error)),
        }
    }
}

impl<T: Field> Field for Option<T> {
    fn to_val(&self) -> Val {
        self.as_ref().map_or(Val::Null, T::to_val)
    }
    fn json(&self) -> Value {
        self.as_ref().map_or(Value::Null, T::json)
    }
    fn from_row(row: &Row, column: &str) -> DbResult<Self> {
        if row.is_null(column)? { Ok(None) } else { T::from_row(row, column).map(Some) }
    }
}

/// Fills in each `?`. A null is written as `NULL`, because PostgreSQL would otherwise need
/// to be told the type of an absent value.
fn render(sql: &str, values: &[Val], postgres: bool) -> String {
    let mut output = String::with_capacity(sql.len() + values.len() * 3);
    let mut bound = 0;
    let mut pieces = sql.split('?');
    output.push_str(pieces.next().unwrap_or_default());
    for (piece, value) in pieces.zip(values) {
        match value {
            Val::Null => output.push_str("NULL"),
            _ if !postgres => output.push('?'),
            other => {
                bound += 1;
                output.push_str(&format!("${bound}"));
                if let Val::Enum(name, _) = other {
                    output.push_str(&format!("::\"{name}\""));
                }
            }
        }
        output.push_str(piece);
    }
    output
}

type PgQuery = sqlx::query::Query<'static, Postgres, PgArguments>;
type LiteQuery = sqlx::query::Query<'static, Sqlite, SqliteArguments>;

/// A statement with hundreds of rows is not worth keeping prepared.
const MAX_CACHED_VALUES: usize = 60;

fn pg_query(sql: &str, values: &[Val]) -> PgQuery {
    debug_assert_eq!(sql.matches('?').count(), values.len(), "{sql}");
    let mut query = sqlx::query(AssertSqlSafe(render(sql, values, true))).persistent(values.len() <= MAX_CACHED_VALUES);
    for value in values {
        query = match value {
            Val::Null => query,
            Val::Text(text) => query.bind(text.clone()),
            Val::Int(number) => query.bind(*number),
            Val::Bool(flag) => query.bind(*flag),
            Val::Time(time) => query.bind(*time),
            Val::Id(id) => query.bind(*id),
            Val::Enum(_, label) => query.bind(*label),
        };
    }
    query
}

fn lite_query(sql: &str, values: &[Val]) -> LiteQuery {
    debug_assert_eq!(sql.matches('?').count(), values.len(), "{sql}");
    let mut query =
        sqlx::query(AssertSqlSafe(render(sql, values, false))).persistent(values.len() <= MAX_CACHED_VALUES);
    for value in values {
        query = match value {
            Val::Null => query,
            Val::Text(text) => query.bind(text.clone()),
            Val::Int(number) => query.bind(*number),
            Val::Bool(flag) => query.bind(*flag),
            Val::Time(time) => query.bind(time.format(SQLITE_TIME).to_string()),
            Val::Id(id) => query.bind(id.to_string()),
            Val::Enum(_, label) => query.bind(*label),
        };
    }
    query
}

/// Runs statements, on the pool or inside a transaction.
pub trait Exec: Send {
    fn rows<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<Vec<Row>>>;
    /// Returns how many rows changed.
    fn run<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<u64>>;
    fn is_postgres(&self) -> bool;
}

#[derive(Clone)]
pub enum Db {
    Pg(PgPool),
    Lite(SqlitePool),
}

pub enum Tx {
    Pg(sqlx::Transaction<'static, Postgres>),
    Lite(sqlx::Transaction<'static, Sqlite>),
}

impl Exec for &Db {
    fn rows<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<Vec<Row>>> {
        Box::pin(async move {
            Ok(match self {
                Db::Pg(pool) => pool.fetch_all(pg_query(sql, &values)).await?.into_iter().map(Row::Pg).collect(),
                Db::Lite(pool) => pool.fetch_all(lite_query(sql, &values)).await?.into_iter().map(Row::Lite).collect(),
            })
        })
    }

    fn run<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<u64>> {
        Box::pin(async move {
            Ok(match self {
                Db::Pg(pool) => pool.execute(pg_query(sql, &values)).await?.rows_affected(),
                Db::Lite(pool) => pool.execute(lite_query(sql, &values)).await?.rows_affected(),
            })
        })
    }

    fn is_postgres(&self) -> bool {
        matches!(self, Db::Pg(_))
    }
}

impl Exec for &mut Tx {
    fn rows<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<Vec<Row>>> {
        Box::pin(async move {
            Ok(match self {
                Tx::Pg(tx) => (**tx).fetch_all(pg_query(sql, &values)).await?.into_iter().map(Row::Pg).collect(),
                Tx::Lite(tx) => (**tx).fetch_all(lite_query(sql, &values)).await?.into_iter().map(Row::Lite).collect(),
            })
        })
    }

    fn run<'a>(&'a mut self, sql: &'a str, values: Vec<Val>) -> BoxFuture<'a, DbResult<u64>> {
        Box::pin(async move {
            Ok(match self {
                Tx::Pg(tx) => (**tx).execute(pg_query(sql, &values)).await?.rows_affected(),
                Tx::Lite(tx) => (**tx).execute(lite_query(sql, &values)).await?.rows_affected(),
            })
        })
    }

    fn is_postgres(&self) -> bool {
        matches!(self, Tx::Pg(_))
    }
}

impl Db {
    pub async fn connect(config: &Config) -> DbResult<Self> {
        match &config.database {
            Database::Postgres(pg) => {
                let options = PgConnectOptions::new_without_pgpass()
                    .host(&pg.host)
                    .port(pg.port)
                    .database(&pg.database)
                    .username(&pg.username)
                    .password(&pg.password)
                    .ssl_mode(if pg.ssl { PgSslMode::VerifyFull } else { PgSslMode::Disable });
                let pool = PgPoolOptions::new()
                    .max_connections(pg.pool_max)
                    .min_connections(pg.pool_min.min(pg.pool_max))
                    .idle_timeout(Duration::from_millis(pg.pool_idle_ms))
                    .connect_with(options)
                    .await?;
                Ok(Self::Pg(pool))
            }
            Database::Sqlite(path) => {
                let options = if path == ":memory:" {
                    SqliteConnectOptions::from_str("sqlite::memory:")?
                } else {
                    let file = std::path::absolute(path).map_err(sqlx::Error::Io)?;
                    if let Some(directory) = file.parent() {
                        std::fs::create_dir_all(directory).map_err(sqlx::Error::Io)?;
                    }
                    SqliteConnectOptions::new().filename(file).create_if_missing(true)
                };
                // One connection, so writers queue instead of failing on a locked file, and
                // an in memory database is one database.
                let pool = SqlitePoolOptions::new()
                    .max_connections(1)
                    .idle_timeout(None)
                    .max_lifetime(None)
                    .connect_with(options.foreign_keys(true).busy_timeout(Duration::from_secs(5)))
                    .await?;
                Ok(Self::Lite(pool))
            }
        }
    }

    /// Creates every missing table. It never changes one that exists.
    pub async fn create_tables(&self) -> DbResult<()> {
        let schema = match self {
            Self::Pg(_) => include_str!("schema_postgres.sql"),
            Self::Lite(_) => include_str!("schema_sqlite.sql"),
        };
        for statement in schema.lines().filter(|line| !line.is_empty()) {
            // Not a prepared statement: PostgreSQL cannot prepare a DO block.
            match self {
                Self::Pg(pool) => pool.execute(sqlx::raw_sql(statement)).await.map(drop)?,
                Self::Lite(pool) => pool.execute(sqlx::raw_sql(statement)).await.map(drop)?,
            }
        }
        Ok(())
    }

    /// On SQLite nothing else can query until the transaction ends, so use only `Tx` inside one.
    pub async fn begin(&self) -> DbResult<Tx> {
        Ok(match self {
            Self::Pg(pool) => Tx::Pg(pool.begin().await?),
            Self::Lite(pool) => Tx::Lite(pool.begin().await?),
        })
    }

    pub async fn close(&self) {
        match self {
            Self::Pg(pool) => pool.close().await,
            Self::Lite(pool) => pool.close().await,
        }
    }

    pub fn dialect(&self) -> &'static str {
        match self {
            Self::Pg(_) => "postgres",
            Self::Lite(_) => "sqlite",
        }
    }
}

impl Tx {
    pub async fn commit(self) -> DbResult<()> {
        match self {
            Self::Pg(tx) => tx.commit().await,
            Self::Lite(tx) => tx.commit().await,
        }
    }
}

/// True when a write lost to a unique index.
pub fn is_duplicate(error: &sqlx::Error) -> bool {
    error.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

/// Changes the named columns, and `updated_at`, of the rows `rest` matches.
pub async fn update(
    mut exec: impl Exec,
    table: &str,
    changes: Vec<(&str, Val)>,
    rest: &str,
    values: Vec<Val>,
) -> DbResult<u64> {
    let (mut columns, mut bound): (Vec<&str>, Vec<Val>) = changes.into_iter().unzip();
    columns.push("updated_at");
    bound.push(now().to_val());
    bound.extend(values);
    exec.run(&format!("UPDATE \"{table}\" SET \"{}\" = ? {rest}", columns.join("\" = ?, \"")), bound).await
}

/// Counts what `query` selects, where `query` starts at `FROM`.
pub async fn count(mut exec: impl Exec, query: &str, values: Vec<Val>) -> DbResult<i64> {
    let rows = exec.rows(&format!("SELECT COUNT(*) AS total {query}"), values).await?;
    rows.first().map_or(Ok(0), |row| row.get("total"))
}

/// `?, ?, ?` for a list of `length` values.
pub fn marks(length: usize) -> String {
    vec!["?"; length].join(", ")
}

/// Rows written or looked up by one statement. Both databases limit the values in one.
pub const BATCH: usize = 500;

/// The columns of a table, and how a row becomes a value of the type. See `models.rs`.
pub trait Model: Sized + Send + Sync {
    const TABLE: &'static str;
    const COLUMNS: &'static [&'static str];
    /// The first column is a number the database assigns.
    const SERIAL: bool;
    fn read(row: &Row) -> DbResult<Self>;
    fn values(&self) -> Vec<Val>;

    fn find(mut exec: impl Exec, rest: &str, values: Vec<Val>) -> impl Future<Output = DbResult<Vec<Self>>> + Send {
        let sql = format!("SELECT \"{}\" FROM \"{}\" {rest}", Self::COLUMNS.join("\", \""), Self::TABLE);
        async move { exec.rows(&sql, values).await?.iter().map(Self::read).collect() }
    }

    fn first(exec: impl Exec, rest: &str, values: Vec<Val>) -> impl Future<Output = DbResult<Option<Self>>> + Send {
        let found = Self::find(exec, rest, values);
        async move { Ok(found.await?.into_iter().next()) }
    }

    fn insert(&self, mut exec: impl Exec) -> impl Future<Output = DbResult<()>> + Send {
        async move { insert_rows(&mut exec, std::slice::from_ref(self)).await }
    }

    /// Inserts a row whose number the database assigns, and returns that number.
    fn insert_serial(&self, mut exec: impl Exec) -> impl Future<Output = DbResult<i64>> + Send {
        async move {
            let sql = format!("{} RETURNING \"id\"", insert_sql::<Self>(1));
            let rows = exec.rows(&sql, insert_values(self).collect()).await?;
            rows.first().ok_or(sqlx::Error::RowNotFound)?.get("id")
        }
    }

    fn insert_all(rows: &[Self], mut exec: impl Exec) -> impl Future<Output = DbResult<()>> + Send {
        async move { insert_rows(&mut exec, rows).await }
    }
}

/// `INSERT` for `count` rows. A numeric identifier is left out for the database to assign.
fn insert_sql<M: Model>(count: usize) -> String {
    let columns = if M::SERIAL { &M::COLUMNS[1..] } else { M::COLUMNS };
    let one = format!("({})", marks(columns.len()));
    format!("INSERT INTO \"{}\" (\"{}\") VALUES {}", M::TABLE, columns.join("\", \""), vec![one; count].join(", "))
}

fn insert_values<M: Model>(row: &M) -> impl Iterator<Item = Val> {
    row.values().into_iter().skip(usize::from(M::SERIAL))
}

async fn insert_rows<M: Model>(exec: &mut impl Exec, rows: &[M]) -> DbResult<()> {
    for batch in rows.chunks(BATCH) {
        exec.run(&insert_sql::<M>(batch.len()), batch.iter().flat_map(insert_values).collect()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_skip_nulls_and_cast_enumerations() {
        let values = [Val::Int(1), Val::Null, Val::Enum("enum_x", "A"), Val::Bool(true)];
        assert_eq!(render("a=? b=? c=? d=?", &values, true), "a=$1 b=NULL c=$2::\"enum_x\" d=$3");
        assert_eq!(render("a=? b=? c=? d=?", &values, false), "a=? b=NULL c=? d=?");
    }
}
