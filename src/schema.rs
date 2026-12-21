use serde::{Deserialize, Serialize};
use sqlx::postgres::PgPool;
use sqlx::Row;
use anyhow::Result;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Column {
    pub name: String,
    pub data_type: String, // "integer", "text", "numeric", "ARRAY"
    pub is_nullable: bool,
    pub numeric_precision: Option<i32>, // Total digits
    pub numeric_scale: Option<i32>,     // Decimal places
    pub distinct_values: Vec<String>,   // Sampled data
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ForeignKey {
    pub column: String,
    pub ref_table: String,
    pub ref_column: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Table {
    pub table_name: String,
    pub columns: Vec<Column>,
    pub foreign_keys: Vec<ForeignKey>,
}

/// Tables owned by database migration tools. Seeding them would corrupt the
/// migration history, so they are always skipped (issue #2).
const MIGRATION_TABLES: &[&str] = &[
    "flyway_schema_history",       // Flyway
    "schema_migrations",           // Rails, dbmate, golang-migrate, ...
    "ar_internal_metadata",        // Rails
    "alembic_version",             // Alembic (SQLAlchemy)
    "django_migrations",           // Django
    "__efmigrationshistory",       // Entity Framework Core
    "__diesel_schema_migrations",  // Diesel
    "goose_db_version",            // goose
    "knex_migrations",             // Knex.js
    "knex_migrations_lock",        // Knex.js
    "migration_history",           // generic
    "migrations",                  // generic
    "refinery_schema_history",     // refinery
    "seaql_migrations",            // SeaORM
];

pub fn is_migration_table(table_name: &str) -> bool {
    let lower = table_name.to_lowercase();
    MIGRATION_TABLES.contains(&lower.as_str())
}

/// Match a table name against `--exclude` patterns. A pattern may contain a
/// single `*` wildcard at the start, the end, or both (e.g. `temp_*`).
pub fn is_excluded(table_name: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return false;
        }
        match (pattern.starts_with('*'), pattern.ends_with('*')) {
            (true, true) => table_name.contains(pattern.trim_matches('*')),
            (true, false) => table_name.ends_with(pattern.trim_start_matches('*')),
            (false, true) => table_name.starts_with(pattern.trim_end_matches('*')),
            (false, false) => table_name == pattern,
        }
    })
}

/// Quote a PostgreSQL identifier (schema, table or column name) so reserved
/// words and mixed-case names survive, and names cannot break out of the SQL.
pub fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

// NOTE: These are runtime queries (`sqlx::query`), not compile-time checked
// `sqlx::query!` macros. The macros need `DATABASE_URL` or a `.sqlx` cache at
// build time, which broke `cargo install synthdb` for end users (issue #1).
pub async fn extract_schema(
    pool: &PgPool,
    schema_name: &str,
    exclude_patterns: &[String],
) -> Result<Vec<Table>> {
    // 1. Get all tables in the requested schema (issue #3)
    let tables = sqlx::query(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = $1 AND table_type = 'BASE TABLE' \
         ORDER BY table_name",
    )
    .bind(schema_name)
    .fetch_all(pool)
    .await?;

    let mut schema = Vec::new();

    for t in tables {
        let t_name: String = t.try_get("table_name")?;

        if is_migration_table(&t_name) {
            println!("   ...skipping migration table: {}", t_name);
            continue;
        }
        if is_excluded(&t_name, exclude_patterns) {
            println!("   ...skipping excluded table: {}", t_name);
            continue;
        }
        println!("   ...analyzing table: {}", t_name);

        // 2. Get columns with precision details
        // We look at udt_name to detect Arrays (usually starts with _)
        let cols_raw = sqlx::query(
            "SELECT column_name, data_type, is_nullable, numeric_precision, numeric_scale, udt_name \
             FROM information_schema.columns \
             WHERE table_name = $1 AND table_schema = $2 \
             ORDER BY ordinal_position",
        )
        .bind(&t_name)
        .bind(schema_name)
        .fetch_all(pool)
        .await?;

        let mut columns = Vec::new();

        for c in cols_raw {
            let col_name: String = c.try_get("column_name")?;
            let mut data_type: String = c.try_get("data_type")?;
            let is_nullable_raw: String = c.try_get("is_nullable")?;
            let numeric_precision: Option<i32> = c.try_get("numeric_precision")?;
            let numeric_scale: Option<i32> = c.try_get("numeric_scale")?;
            let udt_name: String = c
                .try_get::<Option<String>, _>("udt_name")?
                .unwrap_or_default();

            // Detect Postgres Arrays (e.g. _text, _int4)
            if udt_name.starts_with('_') {
                data_type = "ARRAY".to_string();
            }

            let is_nullable = is_nullable_raw == "YES";

            // 3. THE SAMPLER: Only sample if it makes sense
            let mut distinct_values = Vec::new();
            // Avoid sampling IDs or massive text fields
            if (data_type == "text" || data_type.contains("char"))
                && !col_name.contains("id")
                && !col_name.contains("email")
                && !col_name.contains("name")
                && !col_name.contains("url")
            {
                let query = format!(
                    "SELECT DISTINCT {col} FROM {schema}.{table} WHERE {col} IS NOT NULL LIMIT 20",
                    col = quote_ident(&col_name),
                    schema = quote_ident(schema_name),
                    table = quote_ident(&t_name),
                );
                if let Ok(rows) = sqlx::query(&query).fetch_all(pool).await {
                    for row in rows {
                        if let Ok(val) = row.try_get::<String, _>(0) {
                            if !val.trim().is_empty() {
                                distinct_values.push(val);
                            }
                        }
                    }
                }
            }

            columns.push(Column {
                name: col_name,
                data_type,
                is_nullable,
                numeric_precision,
                numeric_scale,
                distinct_values,
            });
        }

        // 4. Get Foreign Keys (scoped to the requested schema)
        let fks = sqlx::query(
            r#"
            SELECT
                kcu.column_name,
                ccu.table_name AS foreign_table_name,
                ccu.column_name AS foreign_column_name
            FROM information_schema.key_column_usage AS kcu
            JOIN information_schema.constraint_column_usage AS ccu
              ON kcu.constraint_name = ccu.constraint_name
             AND kcu.constraint_schema = ccu.constraint_schema
            JOIN information_schema.table_constraints AS tc
              ON kcu.constraint_name = tc.constraint_name
             AND kcu.constraint_schema = tc.constraint_schema
            WHERE kcu.table_name = $1
              AND kcu.table_schema = $2
              AND tc.constraint_type = 'FOREIGN KEY'
            "#,
        )
        .bind(&t_name)
        .bind(schema_name)
        .fetch_all(pool)
        .await?;

        let mut foreign_keys = Vec::new();
        for f in fks {
            foreign_keys.push(ForeignKey {
                column: f.try_get("column_name")?,
                ref_table: f.try_get("foreign_table_name")?,
                ref_column: f.try_get("foreign_column_name")?,
            });
        }

        schema.push(Table {
            table_name: t_name,
            columns,
            foreign_keys,
        });
    }

    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_tables_are_detected() {
        assert!(is_migration_table("flyway_schema_history"));
        assert!(is_migration_table("Flyway_Schema_History"));
        assert!(is_migration_table("schema_migrations"));
        assert!(is_migration_table("alembic_version"));
        assert!(is_migration_table("__EFMigrationsHistory"));
        assert!(!is_migration_table("users"));
        assert!(!is_migration_table("orders"));
    }

    #[test]
    fn exclude_patterns_match() {
        let patterns = vec!["logs".to_string(), "temp_*".to_string(), "*_archive".to_string()];
        assert!(is_excluded("logs", &patterns));
        assert!(is_excluded("temp_imports", &patterns));
        assert!(is_excluded("users_archive", &patterns));
        assert!(!is_excluded("users", &patterns));
        assert!(!is_excluded("logins", &patterns));
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote_ident("users"), "\"users\"");
        assert_eq!(quote_ident("weird\"name"), "\"weird\"\"name\"");
    }
}
