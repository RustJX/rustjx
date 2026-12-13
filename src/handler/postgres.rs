//! Request-local PostgreSQL clients for trusted handlers. No DSN crosses into JS.
use super::runtime::BODY_LIMIT;
use bytes::BytesMut;
use chrono::{DateTime, NaiveDateTime, Utc};
use futures_util::{TryStreamExt, pin_mut};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::Mutex;
use tokio_postgres::{
    Client, Config, NoTls, Row,
    config::Host,
    types::{Format, IsNull, ToSql, Type, to_sql_checked},
};

pub(super) fn local_config(dsn: &str) -> Option<Config> {
    let config = dsn.parse::<Config>().ok()?;
    if !config.get_hostaddrs().is_empty() {
        return None;
    }
    match config.get_hosts() {
        [Host::Tcp(addr)] if addr.parse::<std::net::IpAddr>().ok()?.is_loopback() => Some(config),
        #[cfg(unix)]
        [Host::Unix(path)] if path.is_absolute() => Some(config),
        _ => None,
    }
}

struct Connection(Client, tokio::task::JoinHandle<()>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.1.abort();
    }
}

#[derive(Default)]
pub(super) struct Connections(Mutex<HashMap<u64, Connection>>);
impl Connections {
    pub(super) async fn execute(
        &self,
        config: &Config,
        op: &str,
        id: u64,
        data: Value,
    ) -> Option<Value> {
        // Serialize commands in this request, including release, to preserve transaction order.
        let mut clients = self.0.lock().await;
        if op == "pg.connect" {
            if clients.len() >= 4 {
                return None;
            }
            let (client, driver) = config.connect(NoTls).await.ok()?;
            let conn = Connection(
                client,
                tokio::spawn(async move {
                    let _ = driver.await;
                }),
            );
            conn.0
                .batch_execute("SET statement_timeout = '10s'; SET TIME ZONE 'UTC'")
                .await
                .ok()?;
            clients.insert(id, conn);
            return Some(json!(id));
        }
        let id = data.get("id")?.as_u64()?;
        match op {
            "pg.release" => {
                clients.remove(&id)?;
                Some(Value::Null)
            }
            "pg.query" => {
                query(
                    &clients.get(&id)?.0,
                    data["sql"].as_str()?,
                    data["params"].as_array()?,
                )
                .await
            }
            _ => None,
        }
    }
}

// Use PostgreSQL's bound text parameters, including ISO timestamps from JS Date.
// Values never become SQL source. The prepared statement determines their types.
#[derive(Debug)]
struct Param<'a>(&'a Value);
impl ToSql for Param<'_> {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        match self.0 {
            Value::Null => return Ok(IsNull::Yes),
            Value::String(s) => out.extend_from_slice(s.as_bytes()),
            v => out.extend_from_slice(v.to_string().as_bytes()),
        }
        Ok(IsNull::No)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }
    to_sql_checked!();
}

fn field(row: &Row, index: usize, ty: &Type) -> Option<Value> {
    macro_rules! read {
        ($ty:ty) => {
            json!(row.try_get::<_, Option<$ty>>(index).ok()?)
        };
    }
    Some(match *ty {
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => read!(String),
        Type::TEXT_ARRAY => read!(Vec<Option<String>>),
        Type::BOOL => read!(bool),
        Type::INT2 => read!(i16),
        Type::INT4 => read!(i32),
        Type::INT8 => json!(
            row.try_get::<_, Option<i64>>(index)
                .ok()?
                .map(|n| n.to_string())
        ),
        Type::FLOAT4 => read!(f32),
        Type::FLOAT8 => read!(f64),
        Type::JSON | Type::JSONB => read!(Value),
        Type::TIMESTAMP => json!(
            row.try_get::<_, Option<NaiveDateTime>>(index)
                .ok()?
                .map(|t| t.and_utc().to_rfc3339())
        ),
        Type::TIMESTAMPTZ => json!(
            row.try_get::<_, Option<DateTime<Utc>>>(index)
                .ok()?
                .map(|t| t.to_rfc3339())
        ),
        _ => return None,
    })
}

async fn query(client: &Client, sql: &str, params: &[Value]) -> Option<Value> {
    let stmt = client.prepare(sql).await.ok()?;
    let dates: Vec<_> = stmt
        .columns()
        .iter()
        .filter(|c| matches!(*c.type_(), Type::TIMESTAMP | Type::TIMESTAMPTZ))
        .map(|c| c.name())
        .collect();
    let values: Vec<_> = params.iter().map(Param).collect();
    let stream = client.query_raw(&stmt, values.iter()).await.ok()?;
    pin_mut!(stream);
    let mut rows = Vec::new();
    let mut budget = BODY_LIMIT;
    while let Some(row) = stream.try_next().await.ok()? {
        if rows.len() >= 1024 {
            return None;
        }
        let mut obj = serde_json::Map::new();
        for (i, c) in row.columns().iter().enumerate() {
            obj.insert(c.name().to_owned(), field(&row, i, c.type_())?);
        }
        budget = budget.checked_sub(serde_json::to_vec(&obj).ok()?.len())?;
        rows.push(obj);
    }
    let command = sql.split_whitespace().next()?.to_ascii_uppercase();
    Some(json!({"command":command,"rowCount":stream.rows_affected(),"rows":rows,"dates":dates}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::Handler;
    #[test]
    fn restrict_hosts() {
        assert!(local_config("postgres://u@127.0.0.1/db").is_some());
        assert!(local_config("host=example.com").is_none());
        assert!(local_config("host=127.0.0.1 hostaddr=203.0.113.1").is_none());
        assert!(local_config("host=127.0.0.1,example.com").is_none());
    }
    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    async fn transactions_and_bound_values() {
        let handler=Handler::new(r#"const RustJXHandler={default:async()=>{
            const db=RustJX.postgres();
            const c=await db.connect();
            await c.query("create temporary table sample (data text, stamp timestamptz)");
            await c.query("begin");
            const input="quote's $1";
            const result=await c.query("insert into sample values ($1,$2) returning *",[input,new Date(12345)]);
            await c.query("rollback");
            const check=await c.query("select * from sample");
            await c.release();
            let rejected=false;
            try{await c.query("select 1")}catch{rejected=true}
            return Response.json([result.rowCount,result.rows[0].data,result.rows[0].stamp.getTime(),check.rows.length,rejected]);
        }}"#,json!({})).unwrap().postgres(&std::env::var("RUSTJX_TEST_DATABASE_URL").unwrap()).unwrap();
        let out = handler
            .run(json!({"url":"https://example.org"}))
            .await
            .unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!([1, "quote's $1", 12345, 0, true])
        );
    }
}
