# Changelog

## Unreleased

- Supports laravel-rust 0.4: the requirement is now `>=0.3, <1`. Applications on laravel-rust 0.3 keep working.

## 0.1.1

- `sqlite`, `postgres` and `mysql` features for when nothing else selects a database driver; docs.rs builds with `sqlite`.

## 0.1.0

- The `tinker` command: an interactive Rhai shell with history, completion and multi-line input; `include` files and `--execute`.
- `DB::table` query builder, raw `DB::select` / `DB::statement`, named connections.
- Registered models: `find`, `where`, `count`, `all` and more.
- `Cache`, `Artisan::call`, `config`, `env`, `now`, `dump`; your own functions through `extend`.
- `tinker --rust`: a Rust session through evcxr with the application loaded.
