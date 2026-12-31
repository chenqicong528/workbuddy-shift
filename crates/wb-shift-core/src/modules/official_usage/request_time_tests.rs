//! `requestTime` 归一化输出契约：`YYYY-MM-DD HH:mm:ss` 本地时间文本（供明细展示与积分账本入库）。

use super::aggregate::request_value;
use super::parse::normalize_row;
use chrono::{Local, TimeZone};
use serde_json::{json, Value};

fn local_text(ts: i64) -> String {
    Local
        .timestamp_millis_opt(ts)
        .earliest()
        .expect("valid timestamp")
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

#[test]
fn normalized_request_time_is_local_datetime_text_for_all_supported_inputs() {
    let local_ts = Local
        .with_ymd_and_hms(2026, 9, 16, 16, 20, 31)
        .earliest()
        .expect("local time")
        .timestamp_millis();
    let rfc3339 = "2026-09-16T20:00:00+02:00";
    let rfc3339_ts = chrono::DateTime::parse_from_rfc3339(rfc3339)
        .expect("rfc3339")
        .timestamp_millis();
    let cases: Vec<(Value, i64)> = vec![
        (json!(local_ts), local_ts),
        (json!(local_ts.to_string()), local_ts),
        (json!(local_ts / 1000), local_ts / 1000 * 1000),
        (json!(rfc3339), rfc3339_ts),
        (json!("2026-09-16T16:20:31"), local_ts),
        (json!("2026-09-16 16:20:31.789"), local_ts + 789),
    ];

    for (input, expected_ts) in cases {
        let row = normalize_row(&json!({
            "requestId": "req-time",
            "credit": 1.25,
            "requestTime": input,
        }))
        .expect("row should normalize");
        assert_eq!(row.request_ts, expected_ts, "input={input}");
        assert_eq!(
            row.request_time,
            local_text(expected_ts),
            "requestTime 必须是 YYYY-MM-DD HH:mm:ss 本地时间文本，input={input}"
        );
        assert_eq!(
            request_value("acc-1", "one@example.com", &row)["requestTime"],
            json!(local_text(expected_ts))
        );
    }
}

#[test]
fn numeric_and_fractional_request_time_rows_are_stored_in_local_ledger() {
    let local_ts = Local
        .with_ymd_and_hms(2026, 9, 16, 16, 20, 31)
        .earliest()
        .expect("local time")
        .timestamp_millis();
    let values = [
        json!({"requestId": "req-num", "credit": 1.0, "requestTime": local_ts}),
        json!({"requestId": "req-frac", "credit": 2.0, "requestTime": "2026-09-16 16:20:31.500"}),
    ];
    let rows: Vec<Value> = values
        .iter()
        .map(|value| {
            let row = normalize_row(value).expect("row should normalize");
            request_value("acc-ledger", "one@example.com", &row)
        })
        .collect();

    let dir = std::env::temp_dir().join(format!(
        "wb-official-usage-time-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let db_path = dir.join("ledger.db");
    let inserted =
        crate::modules::credit_ledger::record_requests_at(&db_path, &rows, local_ts + 60_000)
            .expect("ledger write should succeed");
    assert_eq!(inserted, 2, "数字与带毫秒时间戳的明细都不得被账本丢弃");

    let conn = rusqlite::Connection::open(&db_path).expect("open ledger db");
    let mut statement = conn
        .prepare("SELECT request_id, request_ts FROM requests ORDER BY request_id")
        .expect("prepare query");
    let stored: Vec<(String, i64)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query rows")
        .map(|item| item.expect("row item"))
        .collect();
    drop(statement);
    drop(conn);
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(
        stored,
        vec![
            ("req-frac".to_string(), local_ts),
            ("req-num".to_string(), local_ts),
        ],
        "账本里的 request_ts 必须与秒级 requestTime 文本一致，不能退化成午夜零点"
    );
}
