use crate::data::{ColumnInfo, DataConnector, RowsResult};
use postgres::types::Type;
use serde_json::Value;
use std::sync::Mutex;

/// Types the row decoder reads directly. Every other type (numeric, date,
/// timestamp, uuid, ...) is cast to text by Postgres, otherwise it would come
/// back as an empty value.
fn is_read_natively(ty: &Type) -> bool {
    [
        Type::BOOL,
        Type::INT4,
        Type::INT8,
        Type::FLOAT8,
        Type::TEXT,
        Type::VARCHAR,
        Type::BPCHAR,
        Type::NAME,
    ]
    .contains(ty)
}

fn select_expr(name: &str, ty: &Type) -> String {
    let ident = format!("\"{}\"", name.replace('"', "\"\""));
    if is_read_natively(ty) {
        ident
    } else {
        format!("{ident}::text AS {ident}")
    }
}

pub struct PostgresConnector {
    client: Mutex<postgres::Client>,
}

impl PostgresConnector {
    pub fn new(connection_string: &str) -> Result<Self, String> {
        let client = postgres::Client::connect(connection_string, postgres::NoTls)
            .map_err(|e| format!("Postgres connection failed: {}", e))?;
        Ok(Self {
            client: Mutex::new(client),
        })
    }
}

impl DataConnector for PostgresConnector {
    fn tables(&self) -> Result<Vec<String>, String> {
        let mut client = self.client.lock().map_err(|e| e.to_string())?;
        let rows = client
            .query(
                "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' ORDER BY table_name",
                &[],
            )
            .map_err(|e| format!("Query failed: {}", e))?;
        Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
    }

    fn columns(&self, table: &str) -> Result<Vec<ColumnInfo>, String> {
        let mut client = self.client.lock().map_err(|e| e.to_string())?;
        let rows = client
            .query(
                "SELECT column_name, data_type FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1 ORDER BY ordinal_position",
                &[&table],
            )
            .map_err(|e| format!("Query failed: {}", e))?;
        Ok(rows
            .iter()
            .map(|r| ColumnInfo {
                name: r.get(0),
                data_type: r.get(1),
            })
            .collect())
    }

    fn rows(&self, table: &str, offset: u32, limit: u32) -> Result<RowsResult, String> {
        let total = self.row_count(table)?;
        let mut client = self.client.lock().map_err(|e| e.to_string())?;
        let safe_table = table.replace(|c: char| !c.is_alphanumeric() && c != '_', "");
        let described = client
            .prepare(&format!("SELECT * FROM \"{}\"", safe_table))
            .map_err(|e| format!("Query failed: {}", e))?;
        let select_list = described
            .columns()
            .iter()
            .map(|c| select_expr(c.name(), c.type_()))
            .collect::<Vec<_>>()
            .join(", ");
        let query = format!(
            "SELECT {} FROM \"{}\" LIMIT {} OFFSET {}",
            select_list, safe_table, limit, offset
        );
        let rows = client
            .query(&query, &[])
            .map_err(|e| format!("Query failed: {}", e))?;

        let mut result_rows = Vec::new();
        for row in &rows {
            let mut map = serde_json::Map::new();
            for (i, col) in row.columns().iter().enumerate() {
                let val: Value = if let Ok(v) = row.try_get::<_, String>(i) {
                    Value::String(v)
                } else if let Ok(v) = row.try_get::<_, i32>(i) {
                    Value::Number(serde_json::Number::from(v))
                } else if let Ok(v) = row.try_get::<_, i64>(i) {
                    Value::Number(serde_json::Number::from(v))
                } else if let Ok(v) = row.try_get::<_, f64>(i) {
                    serde_json::Number::from_f64(v)
                        .map(Value::Number)
                        .unwrap_or(Value::Null)
                } else if let Ok(v) = row.try_get::<_, bool>(i) {
                    Value::Bool(v)
                } else {
                    Value::Null
                };
                map.insert(col.name().to_string(), val);
            }
            result_rows.push(map);
        }

        Ok(RowsResult {
            rows: result_rows,
            total,
        })
    }

    fn row_count(&self, table: &str) -> Result<u32, String> {
        let mut client = self.client.lock().map_err(|e| e.to_string())?;
        let safe_table = table.replace(|c: char| !c.is_alphanumeric() && c != '_', "");
        let query = format!("SELECT COUNT(*) FROM \"{}\"", safe_table);
        let row = client
            .query_one(&query, &[])
            .map_err(|e| format!("Count failed: {}", e))?;
        let count: i64 = row.get(0);
        Ok(count as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_select_expr_casts_only_unsupported_types() {
        assert_eq!(select_expr("name", &Type::TEXT), "\"name\"");
        assert_eq!(select_expr("qty", &Type::INT4), "\"qty\"");
        assert_eq!(select_expr("price", &Type::NUMERIC), "\"price\"::text AS \"price\"");
        assert_eq!(select_expr("a\"b", &Type::UUID), "\"a\"\"b\"::text AS \"a\"\"b\"");
    }

    /// Needs a throwaway database:
    /// CITCAT_TEST_POSTGRES="host=127.0.0.1 port=... user=postgres password=..."
    /// cargo test -- --ignored
    #[test]
    #[ignore = "needs a throwaway Postgres in CITCAT_TEST_POSTGRES"]
    fn test_postgres_column_types_are_not_blank() -> Result<(), String> {
        let conn = std::env::var("CITCAT_TEST_POSTGRES").map_err(|e| e.to_string())?;
        let connector = PostgresConnector::new(&conn)?;
        connector
            .client
            .lock()
            .map_err(|e| e.to_string())?
            .batch_execute(
                "DROP TABLE IF EXISTS citcat_types;
                 CREATE TABLE citcat_types (
                    t text, i2 smallint, i4 integer, i8 bigint, f4 real, f8 double precision,
                    b boolean, price numeric(10,2), d date, ts timestamp, tstz timestamptz,
                    id uuid, j jsonb, \"Mixed Case\" numeric);
                 SET TIME ZONE 'UTC';
                 INSERT INTO citcat_types VALUES (
                    'Widget', 7, 42, 9000000000, 1.5, 2.25, true, 12.50, '2027-01-01',
                    '2027-01-01 12:34:56', '2027-01-01 12:34:56+00',
                    '123e4567-e89b-12d3-a456-426614174000', '{\"a\": 1}', 3);
                 INSERT INTO citcat_types DEFAULT VALUES;",
            )
            .map_err(|e| e.to_string())?;

        let result = connector.rows("citcat_types", 0, 10)?;
        assert_eq!(result.total, 2);
        let expected = serde_json::json!({
            "t": "Widget", "i2": "7", "i4": 42, "i8": 9000000000u64, "f4": "1.5", "f8": 2.25,
            "b": true, "price": "12.50", "d": "2027-01-01", "ts": "2027-01-01 12:34:56",
            "tstz": "2027-01-01 12:34:56+00",
            "id": "123e4567-e89b-12d3-a456-426614174000", "j": "{\"a\": 1}", "Mixed Case": "3"
        });
        assert_eq!(Value::Object(result.rows[0].clone()), expected);
        // SQL NULL stays empty, whatever the type.
        assert!(result.rows[1].values().all(Value::is_null));

        connector
            .client
            .lock()
            .map_err(|e| e.to_string())?
            .batch_execute("DROP TABLE citcat_types")
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
