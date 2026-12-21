# Changelog

## 0.1.4

Fixes for the first community-reported issues:

- **#1 `cargo install` failed** with "set `DATABASE_URL` to use query macros
  online": schema extraction now uses runtime queries instead of compile-time
  `sqlx::query!` macros, so building/installing no longer needs a database or
  a `.sqlx` cache. A CI workflow builds and tests with no `DATABASE_URL` set.
- **#2 Migration history tables were seeded**: `flyway_schema_history` and
  other migration tables (Rails, Alembic, Django, EF Core, Diesel, goose,
  Knex, ...) are now always skipped.
- **#3 No way to specify the schema**: `--schema` is now wired through schema
  extraction, sampling, foreign-key lookup, and the generated
  `INSERT INTO "schema"."table"` statements.
- **#4 Output file was silently overwritten**: SynthDB now refuses to
  overwrite an existing output file unless `--force` is given.

Also:

- New `--exclude "logs,temp_*"` option to skip tables (with `*` wildcards).
- Table/column identifiers are quoted in sampled and generated SQL.
- `--version` now reports the real crate version.
- README advanced options now list only flags that actually exist.
- Upgraded sqlx 0.7 to 0.8: 0.7 no longer compiles on current Rust.
