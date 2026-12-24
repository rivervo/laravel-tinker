# Changelog

## 0.3.0 — 2026-12-24

- Requires laravel-rust 0.5 and laravel-rust-console 0.5 (`"0.5"`). Tinker uses none of the APIs 0.5 changed, so its code doesn't change. Applications on laravel-rust 0.4 keep using 0.2.x. Applications follow the [laravel-rust upgrade guide](https://github.com/laravel/rust-framework/blob/v0.5.0/docs/upgrade.md).
- Dependency updates in the lockfile, including tokio 1.55.0 and libc 0.2.192.

## 0.2.0 — 2026-12-17

- Requires laravel-rust 0.4 and laravel-rust-console 0.4 (`"0.4"`). Tinker uses none of the APIs 0.4 changed, so its code doesn't change. Thanks @MElkmeshi (#1). Applications follow the [laravel-rust upgrade guide](https://github.com/laravel/rust-framework/blob/v0.4.0/docs/upgrade.md).
- Dependencies: tokio 1.54.2, indexmap 2.15 (lockfile).

## 0.1.1

- `sqlite`, `postgres` and `mysql` features for when nothing else selects a database driver; docs.rs builds with `sqlite`.

## 0.1.0

- The `tinker` command: an interactive Rhai shell with history, completion and multi-line input; `include` files and `--execute`.
- `DB::table` query builder, raw `DB::select` / `DB::statement`, named connections.
- Registered models: `find`, `where`, `count`, `all` and more.
- `Cache`, `Artisan::call`, `config`, `env`, `now`, `dump`; your own functions through `extend`.
- `tinker --rust`: a Rust session through evcxr with the application loaded.
