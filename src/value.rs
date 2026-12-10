//! Values between scripts and the database, and how the shell prints them.

use laravel::db::{Row, Value};
use rhai::{Dynamic, EvalAltResult, Map};

/// A script value as a value to bind to a query.
pub(crate) fn to_value(value: &Dynamic) -> Result<Value<'static>, Box<EvalAltResult>> {
    if value.is_unit() {
        return Ok(Value::Text(None));
    }
    if let Ok(boolean) = value.as_bool() {
        return Ok(Value::Boolean(Some(boolean)));
    }
    if let Ok(integer) = value.as_int() {
        return Ok(Value::BigInteger(Some(integer)));
    }
    if let Ok(float) = value.as_float() {
        return Ok(Value::Double(Some(float)));
    }
    if value.is_string() {
        return Ok(Value::Text(Some(value.clone().into_string()?.into())));
    }
    if value.is_blob() {
        return Ok(Value::Binary(Some(value.clone().into_blob()?.into())));
    }
    if value.is_array() || value.is_map() {
        return Ok(Value::json(to_json(value)?));
    }
    Err(format!("a {} can't be bound to a query", value.type_name()).into())
}

/// A script value as JSON.
pub(crate) fn to_json(value: &Dynamic) -> Result<serde_json::Value, Box<EvalAltResult>> {
    rhai::serde::from_dynamic(value)
}

/// A row as a map of its columns, in the order the query returned them.
pub(crate) fn row_to_map(row: &Row) -> Map {
    let names: Vec<String> = row.column_names().into_iter().map(str::to_owned).collect();
    names
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name.into(), column(row, index)))
        .collect()
}

/// A column's value, read as the first type its database type decodes as. The rows of
/// `db::table` have no Rust type, so the shell tries the common ones in turn.
fn column(row: &Row, index: usize) -> Dynamic {
    match row.try_get::<Option<i64>>(index) {
        Ok(None) => return Dynamic::UNIT,
        Ok(Some(integer)) => return integer.into(),
        Err(_) => {}
    }
    if let Ok(float) = row.try_get::<f64>(index) {
        return float.into();
    }
    if let Ok(boolean) = row.try_get::<bool>(index) {
        return boolean.into();
    }
    if let Ok(text) = row.try_get::<String>(index) {
        return text.into();
    }
    if let Ok(timestamp) = row.try_get::<laravel::time::Timestamp>(index) {
        return timestamp.to_string().into();
    }
    if let Ok(datetime) = row.try_get::<laravel::time::civil::DateTime>(index) {
        return datetime.to_string().into();
    }
    if let Ok(date) = row.try_get::<laravel::time::civil::Date>(index) {
        return date.to_string().into();
    }
    if let Ok(time) = row.try_get::<laravel::time::civil::Time>(index) {
        return time.to_string().into();
    }
    if let Ok(decimal) = row.try_get::<laravel::numeric::Decimal>(index) {
        return decimal.to_string().into();
    }
    if let Ok(uuid) = row.try_get::<laravel::str::Uuid>(index) {
        return uuid.to_string().into();
    }
    if let Ok(json) = row.try_get::<serde_json::Value>(index) {
        return rhai::serde::to_dynamic(json).unwrap_or(Dynamic::UNIT);
    }
    if let Ok(bytes) = row.try_get::<Vec<u8>>(index) {
        return Dynamic::from_blob(bytes);
    }
    "<unreadable column>".into()
}

/// Prints a value the way the shell shows a result, as script syntax the user can paste back.
pub(crate) fn render(value: &Dynamic) -> String {
    let mut out = String::new();
    write(&mut out, value, 0);
    out
}

const WIDTH: usize = 100;

fn write(out: &mut String, value: &Dynamic, indent: usize) {
    if value.is_unit() {
        out.push_str("()");
    } else if value.is_string() {
        out.push_str(&format!("{:?}", value.clone().into_string().unwrap_or_default()));
    } else if let Some(array) = value.read_lock::<rhai::Array>() {
        let items: Vec<String> = array.iter().map(|item| render_at(item, indent + 1)).collect();
        list(out, "[", "]", &items, indent);
    } else if let Some(map) = value.read_lock::<Map>() {
        // Rhai's maps sort their keys, so put a row's `id` first, where a table has it.
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_by_key(|(key, _)| key.as_str() != "id");
        let items: Vec<String> = entries
            .into_iter()
            .map(|(key, item)| format!("{}: {}", key_name(key), render_at(item, indent + 1)))
            .collect();
        list(out, "#{", "}", &items, indent);
    } else {
        out.push_str(&value.to_string());
    }
}

fn render_at(value: &Dynamic, indent: usize) -> String {
    let mut out = String::new();
    write(&mut out, value, indent);
    out
}

fn list(out: &mut String, open: &str, close: &str, items: &[String], indent: usize) {
    if items.is_empty() {
        out.push_str(open);
        out.push_str(close);
        return;
    }
    let inline = format!("{open}{}{close}", items.join(", "));
    if inline.len() + indent * 2 <= WIDTH && !inline.contains('\n') {
        out.push_str(&inline);
        return;
    }
    let pad = "  ".repeat(indent + 1);
    out.push_str(open);
    out.push('\n');
    for item in items {
        out.push_str(&pad);
        out.push_str(item);
        out.push_str(",\n");
    }
    out.push_str(&"  ".repeat(indent));
    out.push_str(close);
}

fn key_name(key: &str) -> String {
    let plain = !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.starts_with(|c: char| c.is_ascii_digit());
    if plain { key.to_owned() } else { format!("{key:?}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_values_print_on_one_line() {
        let mut map = Map::new();
        map.insert("id".into(), 1_i64.into());
        map.insert("name".into(), "Taylor".into());
        map.insert("created at".into(), Dynamic::UNIT);
        assert_eq!(render(&map.into()), r#"#{id: 1, "created at": (), name: "Taylor"}"#);
    }

    #[test]
    fn long_values_print_one_item_per_line() {
        let rows: rhai::Array = (0..6)
            .map(|id| {
                let mut map = Map::new();
                map.insert("id".into(), Dynamic::from(id as i64));
                map.insert("email".into(), format!("user{id}@example.com").into());
                Dynamic::from_map(map)
            })
            .collect();
        let printed = render(&rows.into());
        assert!(
            printed.starts_with("[\n  #{id: 0, email: \"user0@example.com\"},\n"),
            "{printed}"
        );
        assert!(printed.ends_with("},\n]"), "{printed}");
    }
}
