//! What scripts can call: `DB`, the query builder, models, `Cache`, `Artisan`, and helpers.

use std::sync::Arc;
use std::time::Duration;

use laravel::db::{self, AssertSqlSafe, Builder, Row, Values, col};
use rhai::{Array, Dynamic, Engine, EvalAltResult, FnPtr, Map, Module, NativeCallContext};

use crate::runtime::{block_on, script_error};
use crate::value::{row_to_map, to_json, to_value};

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

/// A model the shell knows by name, such as `User` for `User::find(1)`.
#[derive(Debug, Clone)]
pub(crate) struct ModelInfo {
    pub(crate) name: &'static str,
    pub(crate) table: &'static str,
    pub(crate) key: &'static str,
    pub(crate) connection: Option<&'static str>,
    pub(crate) columns: Vec<&'static str>,
}

/// A query a script builds, on a table or a model's table.
#[derive(Clone)]
pub(crate) struct Query {
    builder: Builder,
    key: &'static str,
    label: String,
}

impl Query {
    fn table(name: &str, connection: Option<&str>) -> Self {
        let builder = db::table(name.to_owned());
        Self {
            builder: match connection {
                Some(connection) => builder.connection(connection.to_owned()),
                None => builder,
            },
            key: "id",
            label: format!("DB::table({name:?})"),
        }
    }

    fn model(model: &ModelInfo) -> Self {
        let mut query = Self::table(model.table, model.connection);
        query.key = model.key;
        query.label = format!("{}::query()", model.name);
        query
    }

    fn map(mut self, clause: impl FnOnce(Builder) -> Builder) -> Self {
        self.builder = clause(self.builder);
        self
    }

    fn rows(&self) -> Result<Array> {
        let builder = self.builder.clone();
        let rows = block_on(async move { builder.into_query().select().await }).map_err(script_error)?;
        Ok(rows.iter().map(|row| Dynamic::from_map(row_to_map(row))).collect())
    }

    fn first(&self) -> Result<Dynamic> {
        Ok(self
            .clone()
            .map(|b| b.limit(1))
            .rows()?
            .into_iter()
            .next()
            .unwrap_or(Dynamic::UNIT))
    }

    /// One value from the first row, such as an aggregate.
    fn scalar(&self, expr: db::Expr) -> Result<Dynamic> {
        let query = self.clone().map(|b| b.unordered().select([expr.alias("aggregate")]));
        let row = query.first()?;
        Ok(row
            .try_cast::<Map>()
            .and_then(|mut map| map.remove("aggregate"))
            .unwrap_or(Dynamic::UNIT))
    }
}

fn condition(column: &str, operator: &str, value: &Dynamic) -> Result<db::Condition> {
    let value = to_value(value)?;
    let column = col(column);
    Ok(match operator.to_ascii_lowercase().as_str() {
        "=" | "==" => column.eq(value),
        "!=" | "<>" => column.ne(value),
        "<" => column.lt(value),
        "<=" => column.le(value),
        ">" => column.gt(value),
        ">=" => column.ge(value),
        "like" => column.like(value),
        other => return Err(format!("unknown operator `{other}`: use =, !=, <, <=, >, >= or like").into()),
    })
}

fn where_eq(query: Query, column: &str, value: Dynamic) -> Result<Query> {
    let condition = if value.is_unit() {
        col(column).is_null()
    } else {
        condition(column, "=", &value)?
    };
    Ok(query.map(|b| b.filter(condition)))
}

fn where_op(query: Query, column: &str, operator: &str, value: Dynamic) -> Result<Query> {
    let condition = condition(column, operator, &value)?;
    Ok(query.map(|b| b.filter(condition)))
}

fn values_list(values: &Array) -> Result<Vec<db::Value<'static>>> {
    values.iter().map(to_value).collect()
}

fn values_of(map: &Map) -> Result<Values> {
    map.iter().try_fold(Values::new(), |values, (column, value)| {
        Ok(values.set(column.as_str(), to_value(value)?))
    })
}

fn rows_of(rows: &Dynamic) -> Result<Vec<Values>> {
    if let Some(map) = rows.read_lock::<Map>() {
        return Ok(vec![values_of(&map)?]);
    }
    if let Some(array) = rows.read_lock::<Array>() {
        return array
            .iter()
            .map(|row| {
                row.read_lock::<Map>()
                    .ok_or_else(|| Box::<EvalAltResult>::from("insert takes a map or an array of maps"))
                    .and_then(|map| values_of(&map))
            })
            .collect();
    }
    Err("insert takes a map or an array of maps".into())
}

fn count(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX)
}

fn int(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| "expected a number of 0 or more".into())
}

fn register_query(engine: &mut Engine) {
    engine
        .register_type_with_name::<Query>("Query")
        .register_fn("to_string", |query: &mut Query| {
            format!("{} (call .get() to run it)", query.label)
        })
        .register_fn("to_debug", |query: &mut Query| {
            format!("{} (call .get() to run it)", query.label)
        })
        // clauses
        .register_fn("where", where_eq)
        .register_fn("where", where_op)
        .register_fn("where_in", |q: Query, column: &str, values: Array| -> Result<Query> {
            let values = values_list(&values)?;
            Ok(q.map(|b| b.filter(col(column).is_in(values))))
        })
        .register_fn(
            "where_not_in",
            |q: Query, column: &str, values: Array| -> Result<Query> {
                let values = values_list(&values)?;
                Ok(q.map(|b| b.filter(col(column).is_not_in(values))))
            },
        )
        .register_fn("where_null", |q: Query, column: &str| {
            q.map(|b| b.filter(col(column).is_null()))
        })
        .register_fn("where_not_null", |q: Query, column: &str| {
            q.map(|b| b.filter(col(column).is_not_null()))
        })
        .register_fn(
            "where_between",
            |q: Query, column: &str, low: Dynamic, high: Dynamic| -> Result<Query> {
                let (low, high) = (to_value(&low)?, to_value(&high)?);
                Ok(q.map(|b| b.filter(col(column).between(low, high))))
            },
        )
        .register_fn("order_by", |q: Query, column: &str| {
            q.map(|b| b.order_by(col(column).asc()))
        })
        .register_fn("order_by", |q: Query, column: &str, direction: &str| -> Result<Query> {
            let column = col(column);
            let order = match direction.to_ascii_lowercase().as_str() {
                "asc" => column.asc(),
                "desc" => column.desc(),
                other => return Err(format!("unknown direction `{other}`: use \"asc\" or \"desc\"").into()),
            };
            Ok(q.map(|b| b.order_by(order)))
        })
        .register_fn("latest", |q: Query| q.map(|b| b.order_by(col("created_at").desc())))
        .register_fn("latest", |q: Query, column: &str| {
            q.map(|b| b.order_by(col(column).desc()))
        })
        .register_fn("oldest", |q: Query| q.map(|b| b.order_by(col("created_at").asc())))
        .register_fn("oldest", |q: Query, column: &str| {
            q.map(|b| b.order_by(col(column).asc()))
        })
        .register_fn("limit", |q: Query, n: i64| -> Result<Query> {
            let n = int(n)?;
            Ok(q.map(|b| b.limit(n)))
        })
        .register_fn("take", |q: Query, n: i64| -> Result<Query> {
            let n = int(n)?;
            Ok(q.map(|b| b.limit(n)))
        })
        .register_fn("offset", |q: Query, n: i64| -> Result<Query> {
            let n = int(n)?;
            Ok(q.map(|b| b.offset(n)))
        })
        .register_fn("skip", |q: Query, n: i64| -> Result<Query> {
            let n = int(n)?;
            Ok(q.map(|b| b.offset(n)))
        })
        .register_fn("columns", |q: Query, columns: Array| -> Result<Query> {
            let columns = columns
                .into_iter()
                .map(|column| {
                    column
                        .into_string()
                        .map_err(|_| Box::<EvalAltResult>::from("column names are strings"))
                })
                .collect::<Result<Vec<String>>>()?;
            Ok(q.map(|b| b.select(columns)))
        })
        .register_fn("columns", |q: Query, column: &str| {
            q.map(|b| b.select(vec![column.to_owned()]))
        })
        .register_fn("distinct", |q: Query| q.map(Builder::distinct))
        // reading
        .register_fn("get", |q: &mut Query| q.rows())
        .register_fn("first", |q: &mut Query| q.first())
        .register_fn("find", |q: &mut Query, id: Dynamic| -> Result<Dynamic> {
            let key = q.key;
            where_eq(q.clone(), key, id)?.first()
        })
        .register_fn("count", |q: &mut Query| -> Result<i64> {
            let builder = q.builder.clone();
            block_on(async move { builder.count().await })
                .map(count)
                .map_err(script_error)
        })
        .register_fn("exists", |q: &mut Query| -> Result<bool> {
            let builder = q.builder.clone();
            block_on(async move { builder.exists().await }).map_err(script_error)
        })
        .register_fn("pluck", |q: &mut Query, column: &str| -> Result<Array> {
            let rows = q.clone().map(|b| b.select(vec![column.to_owned()])).rows()?;
            Ok(rows
                .into_iter()
                .map(|row| {
                    row.try_cast::<Map>()
                        .and_then(|mut m| m.remove(column))
                        .unwrap_or(Dynamic::UNIT)
                })
                .collect())
        })
        .register_fn("value", |q: &mut Query, column: &str| -> Result<Dynamic> {
            let row = q.clone().map(|b| b.select(vec![column.to_owned()])).first()?;
            Ok(row
                .try_cast::<Map>()
                .and_then(|mut m| m.remove(column))
                .unwrap_or(Dynamic::UNIT))
        })
        .register_fn("sum", |q: &mut Query, column: &str| q.scalar(col(column).sum()))
        .register_fn("avg", |q: &mut Query, column: &str| q.scalar(col(column).avg()))
        .register_fn("min", |q: &mut Query, column: &str| q.scalar(col(column).min()))
        .register_fn("max", |q: &mut Query, column: &str| q.scalar(col(column).max()))
        .register_fn("to_sql", |q: &mut Query| -> Result<String> {
            let builder = q.builder.clone();
            block_on(async move { Ok(builder.to_sql()?.text().to_owned()) }).map_err(script_error)
        })
        // writing
        .register_fn("insert", |q: &mut Query, rows: Dynamic| -> Result<i64> {
            let (builder, rows) = (q.builder.clone(), rows_of(&rows)?);
            block_on(async move { builder.insert(rows).await })
                .map(count)
                .map_err(script_error)
        })
        .register_fn("insert_get_id", |q: &mut Query, row: Map| -> Result<i64> {
            let (builder, key, row) = (q.builder.clone(), q.key, values_of(&row)?);
            block_on(async move { builder.insert_get_id(row, key).await }).map_err(script_error)
        })
        .register_fn("update", |q: &mut Query, values: Map| -> Result<i64> {
            let (builder, values) = (q.builder.clone(), values_of(&values)?);
            block_on(async move { builder.update(values).await })
                .map(count)
                .map_err(script_error)
        })
        .register_fn("delete", |q: &mut Query| -> Result<i64> {
            let builder = q.builder.clone();
            block_on(async move { builder.delete().await })
                .map(count)
                .map_err(script_error)
        })
        .register_fn("increment", |q: &mut Query, column: &str| increment(q, column, 1))
        .register_fn("increment", |q: &mut Query, column: &str, by: i64| {
            increment(q, column, by)
        })
        .register_fn("decrement", |q: &mut Query, column: &str| increment(q, column, -1))
        .register_fn("decrement", |q: &mut Query, column: &str, by: i64| {
            increment(q, column, -by)
        });
}

fn increment(query: &Query, column: &str, by: i64) -> Result<i64> {
    let (builder, column) = (query.builder.clone(), column.to_owned());
    block_on(async move { builder.increment(&column, by).await })
        .map(count)
        .map_err(script_error)
}

/// A named connection, for `DB::connection("reporting").table("events")`.
#[derive(Clone)]
pub(crate) struct Connection(Option<String>);

impl Connection {
    fn connection(&self) -> laravel::Result<db::Connection> {
        match &self.0 {
            Some(name) => db::connection(name),
            None => db::default_connection(),
        }
    }

    fn raw(&self, sql: &str, bindings: &Array) -> Result<db::Query<'static>> {
        let bindings = values_list(bindings)?;
        let (this, sql) = (self.clone(), sql.to_owned());
        // Resolving the connection needs the application's context, so it runs as a task too.
        let connection = block_on(async move { this.connection() }).map_err(script_error)?;
        Ok(bindings
            .into_iter()
            .fold(connection.query(AssertSqlSafe(sql)), |query, value| query.bind(value)))
    }

    fn select(&self, sql: &str, bindings: &Array) -> Result<Array> {
        let query = self.raw(sql, bindings)?;
        let rows: Vec<Row> = block_on(async move { query.select().await }).map_err(script_error)?;
        Ok(rows.iter().map(|row| Dynamic::from_map(row_to_map(row))).collect())
    }

    fn statement(&self, sql: &str, bindings: &Array) -> Result<i64> {
        let query = self.raw(sql, bindings)?;
        block_on(async move { Ok(query.statement().await?.rows_affected()) })
            .map(count)
            .map_err(script_error)
    }
}

fn register_db(engine: &mut Engine) {
    engine
        .register_type_with_name::<Connection>("Connection")
        .register_fn("table", |c: &mut Connection, table: &str| {
            Query::table(table, c.0.as_deref())
        })
        .register_fn("select", |c: &mut Connection, sql: &str| c.select(sql, &Array::new()))
        .register_fn("select", |c: &mut Connection, sql: &str, bindings: Array| {
            c.select(sql, &bindings)
        })
        .register_fn("statement", |c: &mut Connection, sql: &str| {
            c.statement(sql, &Array::new())
        })
        .register_fn("statement", |c: &mut Connection, sql: &str, bindings: Array| {
            c.statement(sql, &bindings)
        });

    let default = Connection(None);
    let mut module = Module::new();
    module.set_native_fn("table", |table: &str| Ok(Query::table(table, None)));
    module.set_native_fn("connection", |name: &str| Ok(Connection(Some(name.to_owned()))));
    let d = default.clone();
    module.set_native_fn("select", move |sql: &str| d.select(sql, &Array::new()));
    let d = default.clone();
    module.set_native_fn("select", move |sql: &str, bindings: Array| d.select(sql, &bindings));
    let d = default.clone();
    module.set_native_fn("statement", move |sql: &str| d.statement(sql, &Array::new()));
    module.set_native_fn("statement", move |sql: &str, bindings: Array| {
        default.statement(sql, &bindings)
    });
    engine.register_static_module("DB", module.into());
}

fn register_models(engine: &mut Engine, models: &[ModelInfo]) {
    for model in models {
        let model = Arc::new(model.clone());
        let mut module = Module::new();
        let m = model.clone();
        module.set_native_fn("query", move || Ok(Query::model(&m)));
        let m = model.clone();
        module.set_native_fn("all", move || Query::model(&m).rows());
        let m = model.clone();
        module.set_native_fn("first", move || Query::model(&m).first());
        let m = model.clone();
        module.set_native_fn("count", move || {
            let builder = Query::model(&m).builder;
            block_on(async move { builder.count().await })
                .map(count)
                .map_err(script_error)
        });
        let m = model.clone();
        module.set_native_fn("find", move |id: Dynamic| {
            where_eq(Query::model(&m), m.key, id)?.first()
        });
        let m = model.clone();
        module.set_native_fn("find_or_fail", move |id: Dynamic| -> Result<Dynamic> {
            let found = where_eq(Query::model(&m), m.key, id.clone())?.first()?;
            if found.is_unit() {
                return Err(format!("No query results for model [{}] {id}", m.name).into());
            }
            Ok(found)
        });
        let m = model.clone();
        module.set_native_fn("where", move |column: &str, value: Dynamic| {
            where_eq(Query::model(&m), column, value)
        });
        let m = model.clone();
        module.set_native_fn("where", move |column: &str, operator: &str, value: Dynamic| {
            where_op(Query::model(&m), column, operator, value)
        });
        let m = model.clone();
        module.set_native_fn("latest", move || {
            Ok(Query::model(&m).map(|b| b.order_by(col("created_at").desc())))
        });
        let m = model.clone();
        module.set_native_fn("columns", move || {
            Ok(m.columns
                .iter()
                .map(|c| Dynamic::from(c.to_string()))
                .collect::<Array>())
        });
        let name = model.name;
        module.set_native_fn("table", move || Ok(model.table.to_owned()));
        engine.register_static_module(name, module.into());
    }
}

fn register_cache(engine: &mut Engine) {
    let mut module = Module::new();
    module.set_native_fn("get", |key: &str| -> Result<Dynamic> {
        let key = key.to_owned();
        let value =
            block_on(async move { laravel::cache::get::<serde_json::Value>(&key).await }).map_err(script_error)?;
        value.map_or(Ok(Dynamic::UNIT), rhai::serde::to_dynamic)
    });
    module.set_native_fn("has", |key: &str| -> Result<bool> {
        let key = key.to_owned();
        block_on(async move { laravel::cache::has(&key).await }).map_err(script_error)
    });
    module.set_native_fn("put", |key: &str, value: Dynamic, seconds: i64| -> Result<()> {
        let (key, value, ttl) = (key.to_owned(), to_json(&value)?, Duration::from_secs(int(seconds)?));
        block_on(async move { laravel::cache::put(&key, value, laravel::time::ExactDuration::from(ttl)).await })
            .map_err(script_error)
    });
    module.set_native_fn("forget", |key: &str| -> Result<bool> {
        let key = key.to_owned();
        block_on(async move { laravel::cache::forget(&key).await }).map_err(script_error)
    });
    module.set_native_fn("pull", |key: &str| -> Result<Dynamic> {
        let key = key.to_owned();
        let value =
            block_on(async move { laravel::cache::pull::<serde_json::Value>(&key).await }).map_err(script_error)?;
        value.map_or(Ok(Dynamic::UNIT), rhai::serde::to_dynamic)
    });
    module.set_native_fn("flush", || -> Result<()> {
        block_on(async move { laravel::cache::flush().await }).map_err(script_error)
    });
    engine.register_static_module("Cache", module.into());
}

fn register_artisan(engine: &mut Engine) {
    let mut module = Module::new();
    module.set_native_fn("run", |command_line: &str| -> Result<i64> {
        let args: Vec<std::ffi::OsString> = command_line.split_whitespace().map(Into::into).collect();
        let invoke = crate::runtime::invoke().ok_or_else(|| {
            Box::<EvalAltResult>::from("Artisan::call works when Tinker runs as the `tinker` command")
        })?;
        block_on(async move { Ok(crate::artisan::call(invoke, args).await) })
            .map(i64::from)
            .map_err(script_error)
    });
    engine.register_static_module("Artisan", module.into());
}

fn register_helpers(engine: &mut Engine) {
    engine
        .register_fn("env", |key: &str| {
            std::env::var(key).map_or(Dynamic::UNIT, Dynamic::from)
        })
        .register_fn("env", |key: &str, default: Dynamic| {
            std::env::var(key).map_or(default, Dynamic::from)
        })
        .register_fn("now", || -> Result<String> {
            block_on(async { Ok(laravel::now().to_string()) }).map_err(script_error)
        })
        .register_fn("config", |key: &str| -> Result<Dynamic> {
            let wanted = key.to_owned();
            let value = block_on(async move { Ok(config_value(&wanted)) }).map_err(script_error)?;
            value.map_or_else(
                || Err(format!("Tinker reads app.name, app.env, app.debug and app.url, not `{key}`").into()),
                rhai::serde::to_dynamic,
            )
        })
        .register_fn("to_json", |value: Dynamic| -> Result<String> {
            serde_json::to_string_pretty(&to_json(&value)?).map_err(script_error)
        })
        .register_fn(
            "tap",
            |context: NativeCallContext, value: Dynamic, callback: FnPtr| -> Result<Dynamic> {
                let _ = callback.call_within_context::<Dynamic>(&context, (value.clone(),))?;
                Ok(value)
            },
        );
}

/// The framework's typed configuration has no lookup by name, so Tinker reads the common keys.
fn config_value(key: &str) -> Option<serde_json::Value> {
    let config = laravel::config();
    Some(match key {
        "app.name" => config.app.name.clone().into(),
        "app.env" => config.app.env.to_string().into(),
        "app.debug" => config.app.debug.into(),
        "app.url" => config.app.url.clone().into(),
        _ => return None,
    })
}

/// Registers everything Tinker gives scripts.
pub(crate) fn register(engine: &mut Engine, models: &[ModelInfo]) {
    register_query(engine);
    register_db(engine);
    register_models(engine, models);
    register_cache(engine);
    register_artisan(engine);
    register_helpers(engine);
}

/// The names the shell completes, besides the variables in scope.
pub(crate) fn completions(models: &[ModelInfo]) -> Vec<String> {
    let statics = [
        "DB::table(",
        "DB::select(",
        "DB::statement(",
        "DB::connection(",
        "Cache::get(",
        "Cache::put(",
        "Cache::has(",
        "Cache::forget(",
        "Cache::pull(",
        "Cache::flush()",
        "Artisan::call(",
        "config(",
        "env(",
        "now()",
        "to_json(",
        "where(",
        "where_in(",
        "where_not_in(",
        "where_null(",
        "where_not_null(",
        "where_between(",
        "order_by(",
        "latest(",
        "oldest(",
        "limit(",
        "offset(",
        "columns(",
        "distinct()",
        "get()",
        "first()",
        "find(",
        "count()",
        "exists()",
        "pluck(",
        "value(",
        "sum(",
        "avg(",
        "min(",
        "max(",
        "to_sql()",
        "insert(",
        "insert_get_id(",
        "update(",
        "delete()",
        "increment(",
        "decrement(",
        "exit",
        "help",
        "models",
    ];
    let mut names: Vec<String> = statics.iter().map(|name| (*name).to_owned()).collect();
    for model in models {
        for function in [
            "query()",
            "all()",
            "first()",
            "count()",
            "find(",
            "find_or_fail(",
            "where(",
            "latest()",
            "columns()",
        ] {
            names.push(format!("{}::{function}", model.name));
        }
    }
    names
}
