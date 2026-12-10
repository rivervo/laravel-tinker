//! The shell against a real application: queries, models, writes, the cache, helpers, errors, and
//! the `tinker` command itself.

use laravel::model::model;
use laravel::testing::prelude::*;
use laravel_tinker::{TinkerServiceProvider, execute};

laravel::db::migrations!(fn migrations = "tests/database/migrations");

#[model(table = "users")]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub votes: i64,
    pub active: bool,
}

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([("DATABASE_URL", "sqlite::memory:"), ("APP_NAME", "Tinker Test")])
        .with_providers(|providers| {
            providers.add(TinkerServiceProvider::new().model::<User>().extend(|engine| {
                engine.register_fn("double", |x: i64| x * 2);
            }));
        })
        .with_migrations(migrations())
        .refresh_database()
        .create()
}

async fn seed() -> laravel::Result<()> {
    execute(
        r#"DB::table("users").insert([
            #{name: "Taylor", email: "taylor@example.com", votes: 120, active: true},
            #{name: "Abigail", email: "abigail@example.com", votes: 40, active: false},
            #{name: "Dries", email: "dries@example.com", votes: 300, active: true},
        ])"#,
    )
    .await
    .map(drop)
}

#[laravel::test(app = create)]
async fn it_evaluates_expressions(_app: Application) -> laravel::Result<()> {
    assert_eq!(execute("1 + 2").await?, "3");
    assert_eq!(execute("let x = [1, 2]; x.len()").await?, "2");
    assert_eq!(execute(r#"print("hi"); "done""#).await?, "hi\n\"done\"");
    Ok(())
}

#[laravel::test(app = create)]
async fn it_queries_tables(_app: Application) -> laravel::Result<()> {
    seed().await?;
    assert_eq!(execute(r#"DB::table("users").count()"#).await?, "3");
    assert_eq!(
        execute(r#"DB::table("users").where("votes", ">", 100).order_by("votes", "desc").pluck("name")"#).await?,
        r#"["Dries", "Taylor"]"#
    );
    assert_eq!(
        execute(r#"DB::table("users").where("email", "taylor@example.com").first().name"#).await?,
        r#""Taylor""#
    );
    assert_eq!(execute(r#"DB::table("users").sum("votes")"#).await?, "460");
    assert_eq!(
        execute(r#"DB::table("users").where_in("id", [1, 3]).count()"#).await?,
        "2"
    );
    assert_eq!(
        execute(r#"DB::table("users").where("active", false).value("name")"#).await?,
        r#""Abigail""#
    );
    assert_eq!(execute(r#"DB::table("users").find(99)"#).await?, "");
    assert_eq!(
        execute(r#"DB::select("select name from users where votes > ? order by id", [100])"#).await?,
        r#"[#{name: "Taylor"}, #{name: "Dries"}]"#
    );
    Ok(())
}

#[laravel::test(app = create)]
async fn it_reads_through_models(_app: Application) -> laravel::Result<()> {
    seed().await?;
    assert_eq!(execute("User::count()").await?, "3");
    assert_eq!(execute("User::find(2).email").await?, r#""abigail@example.com""#);
    assert_eq!(
        execute(r#"User::where("votes", ">=", 120).order_by("id").pluck("id")"#).await?,
        "[1, 3]"
    );
    let missing = execute("User::find_or_fail(42)").await.unwrap_err().to_string();
    assert!(missing.contains("No query results for model [User] 42"), "{missing}");
    assert_eq!(
        execute("User::columns()").await?,
        r#"["id", "name", "email", "votes", "active"]"#
    );
    Ok(())
}

#[laravel::test(app = create)]
async fn it_writes(_app: Application) -> laravel::Result<()> {
    seed().await?;
    assert_eq!(
        execute(r#"DB::table("users").where("id", 1).update(#{name: "Otwell"})"#).await?,
        "1"
    );
    assert_eq!(execute("User::find(1).name").await?, r#""Otwell""#);
    assert_eq!(
        execute(r#"DB::table("users").where("id", 1).increment("votes", 5)"#).await?,
        "1"
    );
    assert_eq!(execute("User::find(1).votes").await?, "125");
    assert_eq!(
        execute(r#"DB::table("users").insert_get_id(#{name: "Jess", email: "jess@example.com"})"#).await?,
        "4"
    );
    assert_eq!(
        execute(r#"DB::table("users").where("active", false).delete()"#).await?,
        "1"
    );
    assert_eq!(
        execute(r#"DB::statement("update users set votes = ?", [0])"#).await?,
        "3"
    );
    Ok(())
}

#[laravel::test(app = create)]
async fn it_uses_the_cache_and_helpers(_app: Application) -> laravel::Result<()> {
    assert_eq!(
        execute(r#"Cache::put("visits", #{count: 3}, 60); Cache::get("visits").count"#).await?,
        "3"
    );
    assert_eq!(
        execute(r#"Cache::forget("visits"); Cache::has("visits")"#).await?,
        "false"
    );
    assert_eq!(execute(r#"config("app.name")"#).await?, r#""Tinker Test""#);
    assert_eq!(execute("double(21)").await?, "42");
    Ok(())
}

#[laravel::test(app = create)]
async fn it_reports_errors(_app: Application) -> laravel::Result<()> {
    let error = execute(r#"DB::table("missing").count()"#)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing"), "{error}");
    let error = execute(r#"DB::table("users").where("id", "~", 1)"#)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("unknown operator"), "{error}");
    let error = execute("let = ;").await.unwrap_err().to_string();
    assert!(!error.is_empty());
    Ok(())
}

#[laravel::test(app = create)]
async fn the_command_executes_code(app: Application) -> laravel::Result<()> {
    seed().await?;
    app.command(r#"tinker --execute User::count()"#)
        .await
        .assert_successful()
        .assert_output_contains("3");
    app.command(r#"tinker --execute nope()"#).await.assert_exit_code(1);
    Ok(())
}
