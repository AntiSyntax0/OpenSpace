//! Thin portable database layer over sqlx's `Any` driver.

use sqlx::any::{AnyPoolOptions, AnyRow};
use sqlx::{AnyPool, Row};
use std::time::Duration;

const SCHEMA: &str = include_str!("../migrations/schema.sql");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

/// A bindable value.
#[derive(Clone, Debug)]
pub enum V {
    I(i64),
    S(String),
}
impl From<i64> for V {
    fn from(v: i64) -> Self {
        V::I(v)
    }
}
impl From<u32> for V {
    fn from(v: u32) -> Self {
        V::I(v as i64)
    }
}
impl From<u8> for V {
    fn from(v: u8) -> Self {
        V::I(v as i64)
    }
}
impl From<u64> for V {
    fn from(v: u64) -> Self {
        V::I(v as i64)
    }
}
impl From<bool> for V {
    fn from(v: bool) -> Self {
        V::I(v as i64)
    }
}
impl From<String> for V {
    fn from(v: String) -> Self {
        V::S(v)
    }
}
impl From<&str> for V {
    fn from(v: &str) -> Self {
        V::S(v.to_string())
    }
}
impl From<&String> for V {
    fn from(v: &String) -> Self {
        V::S(v.clone())
    }
}

/// Build a `Vec<V>` of bind arguments.
#[macro_export]
macro_rules! args {
    ($($x:expr),* $(,)?) => { vec![$($crate::db::V::from($x)),*] };
}

/// A fetched row with convenience accessors by column name.
pub struct Row_(pub AnyRow);
impl Row_ {
    pub fn i(&self, col: &str) -> i64 {
        self.0
            .try_get::<i64, _>(col)
            .unwrap_or_else(|e| panic!("column {col}: {e}"))
    }
    pub fn s(&self, col: &str) -> String {
        self.0
            .try_get::<String, _>(col)
            .unwrap_or_else(|e| panic!("column {col}: {e}"))
    }
    pub fn b(&self, col: &str) -> bool {
        self.i(col) != 0
    }
}

#[derive(Clone)]
pub struct Db {
    pub pool: AnyPool,
    pub backend: Backend,
}

fn bind_all<'q>(
    mut q: sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments>,
    args: Vec<V>,
) -> sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments> {
    for a in args {
        q = match a {
            V::I(i) => q.bind(i),
            V::S(s) => q.bind(s),
        };
    }
    q
}

impl Db {
    pub async fn connect(url: &str) -> anyhow::Result<Db> {
        sqlx::any::install_default_drivers();
        let backend = if url.starts_with("postgres") {
            Backend::Postgres
        } else if url.starts_with("sqlite") {
            Backend::Sqlite
        } else {
            anyhow::bail!("unsupported database url (use sqlite:// or postgres://): {url}");
        };
        #[cfg(not(feature = "postgres"))]
        if backend == Backend::Postgres {
            anyhow::bail!(
                "this build has no postgres support (enable the `postgres` cargo feature)"
            );
        }
        let mut opts = AnyPoolOptions::new().acquire_timeout(Duration::from_secs(30));
        if backend == Backend::Sqlite {
            opts = opts.max_connections(4).after_connect(|conn, _meta| {
                Box::pin(async move {
                    use sqlx::Executor;
                    conn.execute("PRAGMA busy_timeout = 15000").await?;
                    conn.execute("PRAGMA journal_mode = WAL").await?;
                    conn.execute("PRAGMA synchronous = NORMAL").await?;
                    Ok(())
                })
            });
        } else {
            opts = opts.max_connections(10);
        }
        let pool = opts.connect(url).await?;
        let db = Db { pool, backend };
        db.migrate().await?;
        Ok(db)
    }

    async fn migrate(&self) -> anyhow::Result<()> {
        let pk = match self.backend {
            Backend::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
            Backend::Postgres => "BIGSERIAL PRIMARY KEY",
        };
        let sql = SCHEMA.replace("{PK}", pk);
        for stmt in sql.split(';') {
            let stmt: String = stmt
                .lines()
                .filter(|l| !l.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n");
            if stmt.trim().is_empty() {
                continue;
            }
            sqlx::query(sqlx::AssertSqlSafe(stmt))
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn exec(&self, sql: &str, args: Vec<V>) -> Result<u64, sqlx::Error> {
        Ok(
            bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.to_string())), args)
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }

    pub async fn all(&self, sql: &str, args: Vec<V>) -> Result<Vec<Row_>, sqlx::Error> {
        Ok(
            bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.to_string())), args)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(Row_)
                .collect(),
        )
    }

    pub async fn one(&self, sql: &str, args: Vec<V>) -> Result<Option<Row_>, sqlx::Error> {
        Ok(
            bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.to_string())), args)
                .fetch_optional(&self.pool)
                .await?
                .map(Row_),
        )
    }

    /// Insert and return the generated id (`sql` must end with `RETURNING id`).
    pub async fn insert(&self, sql: &str, args: Vec<V>) -> Result<i64, sqlx::Error> {
        let row = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.to_string())), args)
            .fetch_one(&self.pool)
            .await?;
        row.try_get::<i64, _>(0)
    }

    pub async fn count(&self, sql: &str, args: Vec<V>) -> Result<i64, sqlx::Error> {
        let rows = self.all(sql, args).await?;
        Ok(rows
            .first()
            .map(|r| r.0.try_get::<i64, _>(0).unwrap_or(0))
            .unwrap_or(0))
    }
}

/// Build a SQLite connection URL for a file path that works on every OS
/// (Windows drive letters, spaces and other special characters included).
pub fn sqlite_url(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut enc = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '/' | ':' | '.' | '-' | '_' | '~' => enc.push(ch),
            _ => {
                let mut buf = [0u8; 4];
                for b in ch.encode_utf8(&mut buf).bytes() {
                    enc.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    format!("sqlite:{enc}?mode=rwc")
}

#[cfg(test)]
mod url_tests {
    #[test]
    fn sqlite_urls() {
        let u = super::sqlite_url(std::path::Path::new("C:\\Users\\Jo Doe\\db.sqlite"));
        assert_eq!(u, "sqlite:C:/Users/Jo%20Doe/db.sqlite?mode=rwc");
    }
}
