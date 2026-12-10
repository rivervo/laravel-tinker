# Tinker for Laravel Rust

[![crates.io](https://img.shields.io/crates/v/laravel-tinker.svg)](https://crates.io/crates/laravel-tinker)
[![docs.rs](https://img.shields.io/docsrs/laravel-tinker)](https://docs.rs/laravel-tinker)

An unofficial port of [laravel/tinker](https://github.com/laravel/tinker) to
[Laravel Rust](https://crates.io/crates/laravel-rust), by [Rivervo](https://rivervo.com).

`tinker` opens an interactive console with your application booted: query the database, look up
models, clear the cache, run Artisan commands. Rust is compiled, so it can't run a line of Rust
the moment you type it. Tinker gives you two shells:

- **`app tinker`**: lines in [Rhai](https://rhai.rs), a small scripting language with Rust-like
  syntax. Every line runs at once, and the server needs no compiler, so it works in production.
- **`app tinker --rust`**: real Rust through [evcxr](https://github.com/evcxr/evcxr), with your
  application crate loaded. Each line compiles, so it needs the Rust toolchain and is slower.

## Installation

```sh
cargo add laravel-tinker
```

Register the provider, with the models the shell should know by name:

```rust
use laravel_tinker::TinkerServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(TinkerServiceProvider::new().model::<User>().model::<Post>());
    })
```

## Usage

```text
$ cargo run -- tinker
Tinker for Laravel Rust 0.1.0 (Rhai). Type `help` for examples and `exit` to leave.
> User::count()
= 3
> User::where("votes", ">", 100).latest().limit(2).get()
= [
  #{id: 3, name: "Dries", email: "dries@example.com", votes: 300, created_at: "2026-12-10T09:12:44Z"},
  #{id: 1, name: "Taylor", email: "taylor@example.com", votes: 120, created_at: "2026-12-09T17:03:10Z"},
]
> let user = User::find(1);
> user.email
= "taylor@example.com"
> DB::table("users").where("id", 1).update(#{name: "Otwell"})
= 1
> Cache::forget("settings")
= true
> Artisan::call("cache:clear")
= 0
```

As in PHP's Tinker, `tinker path/to/script.rhai` runs files before the prompt opens, and
`tinker --execute 'User::count()'` runs code and exits. Unlike PHP, `--execute` also prints the
value of the last expression.

The prompt keeps history in `~/.config/laravel-tinker/history`, completes names with Tab, and
continues unfinished lines, such as an open `{`. `help` shows examples, `models` the models,
`ls` the variables, and `exit` or Ctrl+D leaves.

### Database

```rhai
DB::table("users").where("active", true).where("votes", ">=", 100).order_by("id", "desc").get()
DB::table("users").where_in("id", [1, 2, 3]).where_not_null("email").columns(["id", "email"]).get()
DB::table("users").first()          DB::table("users").find(1)          DB::table("users").exists()
DB::table("users").count()          DB::table("orders").sum("total")    avg, min, max
DB::table("users").pluck("email")   DB::table("users").where("id", 1).value("email")
DB::table("users").latest().take(10).skip(20).get()
DB::table("users").where("id", 1).to_sql()

DB::table("users").insert(#{name: "Taylor", email: "taylor@example.com"})
DB::table("users").insert([#{name: "A", email: "a@x.io"}, #{name: "B", email: "b@x.io"}])
DB::table("users").insert_get_id(#{name: "Taylor", email: "taylor@example.com"})
DB::table("users").where("id", 1).update(#{name: "Otwell"})
DB::table("users").where("id", 1).increment("votes", 5)
DB::table("users").where("id", 1).delete()

DB::select("select * from users where id = ?", [1])
DB::statement("update users set votes = ? where active = ?", [0, false])
DB::connection("reporting").table("events").count()
```

Operators: `=`, `!=`, `<>`, `<`, `<=`, `>`, `>=`, `like`. `where("column", ())` matches `NULL`.
Rows come back as maps of columns, so `row.email` and `row["email"]` both work.

### Models

Each model you register gets `query()`, `all()`, `first()`, `count()`, `find(id)`,
`find_or_fail(id)`, `where(..)`, `latest()`, `columns()` and `table()`. `query()`, `where` and
`latest` return the same query as `DB::table` on the model's table, key and connection.

### Cache, Artisan and helpers

```rhai
Cache::get("key")   Cache::put("key", value, 60)   Cache::has("key")   Cache::forget("key")
Cache::pull("key")  Cache::flush()
Artisan::call("migrate:status")      // runs a command of your application, returns its exit code (also `Artisan::run`)
config("app.env")   env("APP_URL")   now()   dump(value)   to_json(value)
```

`config` reads `app.name`, `app.env`, `app.debug` and `app.url`: Laravel Rust's configuration is
typed, with no lookup by name.

### Your own functions

Add functions, types or modules to the shell's engine. Run async code with `block_on`:

```rust
TinkerServiceProvider::new().extend(|engine| {
    engine.register_fn("refund", |order_id: i64| -> Result<bool, Box<rhai::EvalAltResult>> {
        laravel_tinker::block_on(async move { crate::billing::refund(order_id).await })
            .map_err(laravel_tinker::script_error)
    });
})
```

Run a script from your own code, or test with it, through `laravel_tinker::execute("User::count()")`.

## Rust shell

```sh
cargo install evcxr_repl
cargo run -- tinker --rust
```

The session depends on your application crate (its `src/lib.rs`, as the Laravel Rust skeleton has
it) and imports `app::models::*` when the crate has a public `models` module. Run code inside the
application with `t!`, which boots it with `app::create()`. evcxr compiles each input separately,
so every `t!` boots the application again; values you keep in variables stay. evcxr needs a
variable's type when it can't infer it: `let count: u64 = ...`.

```text
>> t!(User::query().count().await)
Ok(3)
>> let user: User = t!(User::find_or_fail(1).await)?;
>> t!(laravel::cache::get::<u64>("visits").await)
Ok(None)
```

The first session builds your application into `target/tinker`, which takes a few minutes; later
sessions start in about half a minute. `tinker --rust --execute '...'` runs one input and exits. Set `TINKER_EVCXR` when `evcxr` isn't on
your `PATH`.

## Not yet ported (planned for a later release)

- Saving through models: `create`, `save` and `update` with the model's hooks and casts. Write with
  `DB::table` meanwhile; it doesn't run model hooks.
- Relations, `or_where` and nested conditions, joins and pagination in the Rhai shell.
- PsySH's `doc`, `show` and `wtf` commands, and the `tinker.php` config's aliases and casters.

## Related

- [tpharaoh/laravel-rust-tinker](https://github.com/tpharaoh/laravel-rust-tinker): an evcxr-based Rust REPL for Laravel Rust.

## License

MIT. Laravel Tinker is © Taylor Otwell; this port is © Rivervo.
