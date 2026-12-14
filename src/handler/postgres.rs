//! Request-local PostgreSQL clients for trusted handlers. No DSN crosses into JS.
mod wire;
use super::runtime::BODY_LIMIT;
use bytes::BytesMut;
use chrono::{DateTime, NaiveDateTime, Utc};
use futures_util::{TryStreamExt, pin_mut};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex;
use tokio_postgres::{
    Client, Config, Row,
    config::Host,
    types::{Format, IsNull, Kind, Timestamp, ToSql, Type, to_sql_checked},
};

pub(super) fn local_config(dsn: &str) -> Option<Config> {
    let config = dsn.parse::<Config>().ok()?;
    if !config.get_hostaddrs().is_empty()
        || config.get_ports().len() > 1
        || config.get_ssl_mode() == tokio_postgres::config::SslMode::Require
    {
        return None;
    }
    match config.get_hosts() {
        [Host::Tcp(addr)] if addr.parse::<std::net::IpAddr>().ok()?.is_loopback() => Some(config),
        #[cfg(unix)]
        [Host::Unix(path)] if path.is_absolute() => Some(config),
        _ => None,
    }
}

struct Connection {
    client: Client,
    driver: tokio::task::JoinHandle<()>,
    overflow: Arc<AtomicBool>,
    rolled_back: Arc<AtomicBool>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

type ClientSlot = Arc<Mutex<Option<Connection>>>;

#[derive(Default)]
pub(super) struct Connections {
    clients: Mutex<HashMap<u64, ClientSlot>>,
    opening: Mutex<()>,
}
impl Connections {
    pub(super) async fn execute(
        &self,
        config: &Config,
        op: &str,
        id: u64,
        data: Value,
    ) -> Option<Value> {
        if op == "pg.connect" {
            // Serialize admission without holding the registry during network I/O.
            let _opening = self.opening.lock().await;
            if self.clients.lock().await.len() >= 4 {
                return None;
            }
            let conn = wire::connect(config).await?;
            conn.client
                .batch_execute("SET statement_timeout = '10s'; SET TIME ZONE 'UTC'")
                .await
                .ok()?;
            self.clients
                .lock()
                .await
                .insert(id, Arc::new(Mutex::new(Some(conn))));
            return Some(json!(id));
        }
        let id = data.get("id")?.as_u64()?;
        // A transaction on another client may need to release a database lock.
        let entry = self.clients.lock().await.get(&id)?.clone();
        let mut slot = entry.lock().await;
        match op {
            "pg.release" => {
                // Count this connection against the limit until earlier commands finish.
                // A rejected result may already have retired the connection.
                drop(slot.take());
                self.clients.lock().await.remove(&id)?;
                Some(Value::Null)
            }
            "pg.query" => {
                let conn = slot.as_ref()?;
                let mut result =
                    query(conn, data["sql"].as_str()?, data["params"].as_array()?).await;
                if conn.overflow.load(Ordering::Acquire) {
                    result = Some(json!({"limit":true, "closed":true}));
                }
                if result.as_ref().is_some_and(|r| r["closed"] == true) {
                    // Drop the driver before allowing another query on this slot.
                    drop(slot.take());
                }
                result
            }
            _ => None,
        }
    }
}

// Use PostgreSQL's bound text parameters, including ISO timestamps from JS Date.
// Values never become SQL source. The prepared statement determines their types.
fn param_text(value: &Value, ty: &Type) -> String {
    if matches!(*ty, Type::JSON | Type::JSONB) {
        return value.to_string();
    }
    if let (Value::Array(items), Kind::Array(element)) = (value, ty.kind()) {
        let fields = items
            .iter()
            .map(|item| {
                if item.is_null() {
                    return "NULL".to_owned();
                }
                // PostgreSQL uses one array type across all dimensions.
                // A JSON array can itself be a scalar JSON/JSONB element.
                if item.is_array() && !matches!(*element, Type::JSON | Type::JSONB) {
                    return param_text(item, ty);
                }
                let text = param_text(item, element);
                format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
            })
            .collect::<Vec<_>>();
        let separator = if *element == Type::BOX { ";" } else { "," };
        return format!("{{{}}}", fields.join(separator));
    }
    match value {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

#[derive(Debug)]
struct Param<'a>(&'a Value);
impl ToSql for Param<'_> {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        match self.0 {
            Value::Null => return Ok(IsNull::Yes),
            v => out.extend_from_slice(param_text(v, ty).as_bytes()),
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

fn float_value(value: Option<f64>) -> Value {
    match value {
        Some(n) if n.is_nan() => json!("NaN"),
        Some(f64::INFINITY) => json!("Infinity"),
        Some(f64::NEG_INFINITY) => json!("-Infinity"),
        n => json!(n),
    }
}

fn timestamp<T>(value: Option<Timestamp<T>>, millis: impl FnOnce(T) -> i64) -> Value {
    match value {
        None => Value::Null,
        Some(Timestamp::PosInfinity) => json!("Infinity"),
        Some(Timestamp::NegInfinity) => json!("-Infinity"),
        Some(Timestamp::Value(time)) => json!(millis(time)),
    }
}

type Decoder = fn(&Row, usize) -> Option<Value>;

fn decoder(ty: &Type) -> Option<Decoder> {
    macro_rules! read {
        ($ty:ty) => {
            |row, index| Some(json!(row.try_get::<_, Option<$ty>>(index).ok()?))
        };
    }
    Some(match *ty {
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => read!(String),
        Type::TEXT_ARRAY => read!(Vec<Option<String>>),
        Type::BOOL => read!(bool),
        Type::INT2 => read!(i16),
        Type::INT4 => read!(i32),
        Type::INT8 => |row, index| {
            Some(json!(
                row.try_get::<_, Option<i64>>(index)
                    .ok()?
                    .map(|n| n.to_string())
            ))
        },
        Type::FLOAT4 => |row, index| {
            Some(float_value(
                row.try_get::<_, Option<f32>>(index).ok()?.map(f64::from),
            ))
        },
        Type::FLOAT8 => |row, index| Some(float_value(row.try_get(index).ok()?)),
        Type::JSON | Type::JSONB => read!(Value),
        Type::TIMESTAMP => |row, index| {
            Some(timestamp(row.try_get(index).ok()?, |t: NaiveDateTime| {
                t.and_utc().timestamp_millis()
            }))
        },
        Type::TIMESTAMPTZ => |row, index| {
            Some(timestamp(row.try_get(index).ok()?, |t: DateTime<Utc>| {
                t.timestamp_millis()
            }))
        },
        _ => return None,
    })
}

// Skip only leading trivia. PostgreSQL allows nested block comments.
fn leading_command(mut sql: &str) -> Option<String> {
    loop {
        sql = sql.trim_start();
        if let Some(line) = sql.strip_prefix("--") {
            sql = line.split_once(['\r', '\n'])?.1;
        } else if let Some(block) = sql.strip_prefix("/*") {
            let mut depth = 1;
            sql = block;
            while depth != 0 {
                let next = sql.find(['*', '/'])?;
                sql = &sql[next..];
                if let Some(rest) = sql.strip_prefix("/*") {
                    depth += 1;
                    sql = rest;
                } else if let Some(rest) = sql.strip_prefix("*/") {
                    depth -= 1;
                    sql = rest;
                } else {
                    sql = &sql[1..];
                }
            }
        } else {
            return Some(
                sql.split(|c: char| !c.is_ascii_alphabetic())
                    .next()?
                    .to_ascii_uppercase(),
            );
        }
    }
}

// Count escaped JSON bytes without allocating a second copy of the row.
struct Remaining(usize);
impl std::io::Write for Remaining {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// A later message can still trip the wire limit. Keep the client slot
// locked for a bounded drain, then retire it if the response is unfinished.
async fn reject_result(
    mut stream: std::pin::Pin<&mut tokio_postgres::RowStream>,
    mut error: Value,
) -> Option<Value> {
    let drain = async {
        for _ in 0..1024 {
            match stream.try_next().await {
                Ok(None) => return true,
                Ok(Some(_)) => {}
                Err(_) => return false,
            }
        }
        false
    };
    let finished = tokio::time::timeout(std::time::Duration::from_millis(250), drain)
        .await
        .unwrap_or(false);
    error["closed"] = json!(!finished);
    Some(error)
}

async fn query(conn: &Connection, sql: &str, params: &[Value]) -> Option<Value> {
    let mut command = leading_command(sql)?;
    let client = &conn.client;
    let stmt = client.prepare(sql).await.ok()?;
    // Only the last column of each name survives in the JavaScript object.
    let mut columns = HashMap::new();
    for (index, c) in stmt.columns().iter().enumerate() {
        columns.insert(c.name(), (index, c.type_()));
    }
    let mut dates = Vec::new();
    let mut floats = Vec::new();
    // Resolve every retained decoder before query_raw can execute a write.
    let mut fields = Vec::with_capacity(columns.len());
    for (name, (index, ty)) in columns {
        fields.push((name, index, decoder(ty)?));
        match *ty {
            Type::TIMESTAMP | Type::TIMESTAMPTZ => dates.push(name),
            Type::FLOAT4 | Type::FLOAT8 => floats.push(name),
            _ => {}
        }
    }
    if params.len() != stmt.params().len() {
        return None;
    }
    let mut values = Vec::with_capacity(params.len());
    for (param, ty) in params.iter().zip(stmt.params()) {
        // Decimal strings preserve scalar and array numeric bindings. In JSON
        // they would silently change the type of the original value.
        if param.get("specialNumber")?.as_bool()?
            && matches!(
                *ty,
                Type::JSON | Type::JSONB | Type::JSON_ARRAY | Type::JSONB_ARRAY
            )
        {
            return None;
        }
        values.push(Param(param.get("value")?));
    }
    let stream = client.query_raw(&stmt, values.iter()).await.ok()?;
    pin_mut!(stream);
    let mut rows = Vec::new();
    let mut budget = Remaining(BODY_LIMIT - 2); // opening and closing brackets
    while let Some(row) = stream.try_next().await.ok()? {
        if rows.len() >= 1024 {
            return reject_result(stream.as_mut(), json!({"limit":true})).await;
        }
        let mut obj = serde_json::Map::new();
        for &(name, i, decode) in &fields {
            let Some(value) = decode(&row, i) else {
                // The server may already have applied a write with RETURNING.
                return reject_result(stream.as_mut(), json!({"decodeFailed":true})).await;
            };
            obj.insert(name.to_owned(), value);
        }
        if (!rows.is_empty() && std::io::Write::write_all(&mut budget, b",").is_err())
            || serde_json::to_writer(&mut budget, &obj).is_err()
        {
            return reject_result(stream.as_mut(), json!({"limit":true})).await;
        }
        rows.push(obj);
    }
    // RowStream drops the command tag. Read the actual server response
    // observed by the connection, without issuing a probe inside the transaction.
    if matches!(command.as_str(), "COMMIT" | "END") {
        command = if conn.rolled_back.load(Ordering::Acquire) {
            "ROLLBACK"
        } else {
            "COMMIT"
        }
        .to_owned();
    }
    Some(
        json!({"command":command,"rowCount":stream.rows_affected(),"rows":rows,"dates":dates,"floats":floats}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::Handler;
    #[test]
    fn bound_text_and_float_encoding() {
        assert_eq!(param_text(&json!("true"), &Type::JSONB), r#""true""#);
        assert_eq!(
            param_text(
                &json!(["a,b", null, "NULL", "a\"b", r"a\b"]),
                &Type::TEXT_ARRAY
            ),
            r#"{"a,b",NULL,"NULL","a\"b","a\\b"}"#
        );
        assert_eq!(
            param_text(&json!([[1, 2], [3, null]]), &Type::INT4_ARRAY),
            r#"{{"1","2"},{"3",NULL}}"#
        );
        assert_eq!(
            leading_command("-- COMMIT\r\n/* */ /* a /* b */ c */End;").as_deref(),
            Some("END")
        );
        assert!(leading_command("/* unclosed").is_none());
        assert_eq!(float_value(Some(f64::NAN)), "NaN");
        assert_eq!(float_value(None), Value::Null);
    }

    #[test]
    fn restrict_hosts() {
        assert!(local_config("postgres://u@127.0.0.1/db").is_some());
        assert!(local_config("host=example.com").is_none());
        for dsn in [
            "host=127.0.0.1 sslmode=require",
            "host=127.0.0.1 port=5432,5433",
        ] {
            assert!(Handler::new("", json!({})).unwrap().postgres(dsn).is_err());
        }
        assert!(local_config("host=127.0.0.1 hostaddr=203.0.113.1").is_none());
        assert!(local_config("host=127.0.0.1,example.com").is_none());
    }
    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    async fn special_timestamp_writes_and_transaction_tags() {
        let handler = Handler::new(r#"const RustJXHandler={default:async()=>{
            const db=RustJX.postgres();
            const c=await db.connect();
            await c.query("create temporary table stamps (a timestamp, b timestamptz)");
            let special=false, warning=null;
            try {
                const r=await c.query("insert into stamps values ('infinity','-infinity') returning *");
                special=r.rows[0].a===Infinity && r.rows[0].b===-Infinity;
            } catch {}
            try {
                await c.query("insert into stamps values ('290000-01-01', null) returning *");
            } catch(e) { warning=e.code ?? null; }
            const n=(await c.query("select count(*) n from stamps")).rows[0].n;
            await c.query("begin isolation level serializable");
            const ended=(await c.query("end")).command;
            await c.query("begin");
            try { await c.query("select 1/0"); } catch {}
            const aborted=(await c.query("commit")).command;
            await c.release();
            return Response.json({special,warning,n,ended,aborted});
        }}"#, json!({})).unwrap().postgres(&std::env::var("RUSTJX_TEST_DATABASE_URL").unwrap()).unwrap();
        let out = handler
            .run(json!({"url":"https://example.test/"}))
            .await
            .unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({
                "special":true, "warning":"RUSTJX_RESULT_DECODE", "n":"2", "ended":"COMMIT", "aborted":"ROLLBACK"
            })
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    async fn preflight_writes_and_allow_cross_client_progress() {
        let handler=Handler::new(r#"const RustJXHandler={default:async()=>{
            const db=RustJX.postgres();
            const a=await db.connect(), b=await db.connect();
            await a.query("create temporary table writes(id uuid default gen_random_uuid())");
            let rejected=false;
            try { await a.query("insert into writes default values returning id"); }
            catch { rejected=true; }
            const n=(await a.query("select count(*) n from writes")).rows[0].n;
            const last=(await a.query("select gen_random_uuid() x, 42 x")).rows[0].x;
            // b must be able to wait on a lock while a commits on the same request.
            await b.query("set statement_timeout='1500ms'");
            await a.query("begin");
            await a.query("select 1 from pg_advisory_xact_lock(260214)");
            const waiter=b.query("select 1 from pg_advisory_xact_lock(260214)").then(()=>true,()=>false);
            await new Promise(resolve=>setTimeout(resolve,50));
            await a.query("commit");
            const completed=await waiter;
            await a.release();
            await b.release();
            return Response.json({rejected,n,last,completed});
        }}"#,json!({})).unwrap().postgres(&std::env::var("RUSTJX_TEST_DATABASE_URL").unwrap()).unwrap();
        let out = handler
            .run(json!({"url":"https://example.test/"}))
            .await
            .unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"rejected":true,"n":"0","last":42,"completed":true})
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    async fn late_wire_overflow_belongs_to_the_rejected_query() {
        let handler = Handler::new(
            r#"const RustJXHandler={default:async()=>{
                const c=await RustJX.postgres().connect();
                // Send enough small rows to flush the row limit before the large message.
                let first, second;
                try {
                    await c.query(`select case when i <= 1536 then repeat('x',256)
                        else (select repeat('y',2097152) from pg_sleep(0.1)) end as x
                        from generate_series(1,1537) as i`);
                } catch (e) { first = [e.code, e.connectionClosed]; }
                try { await c.query("select 1"); }
                catch (e) { second = e.code !== "RUSTJX_RESULT_LIMIT"; }
                await c.release();
                return Response.json([first,second]);
            }}"#,
            json!({}),
        )
        .unwrap()
        .postgres(&std::env::var("RUSTJX_TEST_DATABASE_URL").unwrap())
        .unwrap();
        let out = handler
            .run(json!({"url":"https://example.test/"}))
            .await
            .unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!([["RUSTJX_RESULT_LIMIT", true], true])
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTJX_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    async fn slow_remainder_retires_client_without_waiting_for_server() {
        let handler = Handler::new(
            r#"const RustJXHandler={default:async()=>{
                const db=RustJX.postgres();
                const c=await db.connect();
                let failure;
                try {
                    await c.query(`select case when i <= 1536 then repeat('x',256)
                        else (select 'end'::text from pg_sleep(5)) end as x
                        from generate_series(1,1537) as i`);
                } catch (e) { failure = [e.code, e.connectionClosed]; }
                await c.release();
                const fresh = await db.query("select 1 as n");
                return Response.json([failure, fresh.rows[0].n]);
            }}"#,
            json!({}),
        )
        .unwrap()
        .postgres(&std::env::var("RUSTJX_TEST_DATABASE_URL").unwrap())
        .unwrap();
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handler.run(json!({"url":"https://example.test/"})),
        )
        .await
        .expect("the client must not wait for pg_sleep")
        .unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!([["RUSTJX_RESULT_LIMIT", true], 1])
        );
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
            await c.query("begin");
            try { await c.query("select 1/0"); } catch {}
            if ((await c.query("-- note\n/* outer /* nested */ */ commit;")).command !== "ROLLBACK") throw Error("aborted commit");
            await c.query("begin");
            if ((await c.query("COMMIT")).command !== "COMMIT") throw Error("commit");
            const typed = await c.query("select $1::int8 i, $2::float8 p, $3::real n, $4::float8 m, ($5::int[])[2][1] a",
                [9223372036854775807n, Infinity, NaN, -Infinity, [[1,2],[3,4]]]);
            const t = typed.rows[0];
            if (t.i !== "9223372036854775807" || t.p !== Infinity || !Number.isNaN(t.n) || t.m !== -Infinity || t.a !== 3)
                throw Error("bound numeric values");
            for (const [sql,param] of [
                ["select $1::jsonb", {v:1n}], ["select $1::json", [Infinity]],
                ["select $1::jsonb", {nested:{x:NaN}}], ["select $1::timestamptz", new Date(NaN)]
            ]) {
                let failed = false;
                try { await c.query(sql,[param]); } catch { failed = true; }
                if (!failed) throw Error("silently coerced parameter");
            }
            // Invalid input rejects only its own query, before it enters the host batch.
            const bad = [
                ["select 1 -- \ud800", []],
                ["select $1::text", ["\udc00"]],
                ["select $1::jsonb", [{nested:["\ud800"]}]],
                ["select $1::jsonb", [{"\ud800":1}]],
                ["insert into sample(data) values ($1)", [()=>1]],
                ["insert into sample(data) values ($1)", [Symbol("value")]],
                ["select $1::jsonb", [{nested:()=>1}]],
                ["select $1::jsonb", [[Symbol("value")]]]
            ];
            const outcomes = await Promise.allSettled([
                ...bad.map(([sql,args])=>c.query(sql,args)),
                c.query("select $1::text s, $2::text z", ["\ud83d\ude00",null])
            ]);
            const good = outcomes.pop();
            if (!outcomes.every(r=>r.status==="rejected" && r.reason instanceof TypeError) ||
                good.value.rows[0].s !== "😀" || good.value.rows[0].z !== null)
                throw Error("query validation");
            const numeric = await c.query("select ($1::int8[])[1] n, ($2::float8[])[2] p, $3::jsonb j",
                [[12n],[0,Infinity],{value:null}]);
            if (numeric.rows[0].n !== "12" || numeric.rows[0].p !== Infinity || numeric.rows[0].j.value !== null)
                throw Error("numeric arrays");
            const boxes = await c.query("select cardinality($1::box[]) n", [["(1,1),(0,0)", "(4,4),(2,2)"]]);
            if (boxes.rows[0].n !== 2) throw Error("box array");
            let rejectedQuery = false;
            try { await c.query("select $1::int8",[9223372036854775808n]); } catch { rejectedQuery = true; }
            if (!rejectedQuery) throw Error("int8 overflow");
            const bound = await c.query("select $1::jsonb j, ($2::text[])[1] a, now() x, 'text'::text x", ["true",["a,b",null]]);
            const {j,a,x} = bound.rows[0];
            if (j !== "true" || a !== "a,b" || x !== "text") throw Error("typed values");
            const floats = await c.query("select 'NaN'::real n, 'Infinity'::float8 p, '-Infinity'::real m, null::float8 z");
            const {n,p,m,z} = floats.rows[0];
            if (!Number.isNaN(n) || p !== Infinity || m !== -Infinity || z !== null) throw Error("floats");
            for (const sql of ["insert into sample(data) select 'a' from generate_series(1,1025) returning data",
                               "select repeat('a',1048576)",
                               "select repeat('a',1048567) as x",
                               "select repeat('a',524279) as x from generate_series(1,2)"]) {
                let code;
                try { await c.query(sql); } catch (e) { code = e.code; }
                if (code !== "RUSTJX_RESULT_LIMIT") throw Error("limit");
            }
            if ((await c.query("select count(*) n from sample")).rows[0].n !== "1025") throw Error("write");
            const exact = await c.query("select repeat('a',1048566) as x");
            if (exact.rows[0].x.length !== 1048566) throw Error("exact row budget");
            let oversized = false;
            try { await c.query("select repeat('a',4194304)"); }
            catch(e) { oversized = e.code === "RUSTJX_RESULT_LIMIT" && e.connectionClosed; }
            if (!oversized) throw Error("wire limit");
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
