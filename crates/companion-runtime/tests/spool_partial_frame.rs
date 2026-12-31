//! 跨行脚本帧在 drain 与 daemon 重启之间的 checkpoint 语义。

use companion_runtime::hook_frame::SOURCE_DIRECTIVE;
use companion_runtime::hook_spool::{spool_path, HookSpool};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

fn temp_home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("spool-frame-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(spool_path(&home).parent().unwrap()).unwrap();
    home
}

fn append_text(home: &Path, text: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(spool_path(home))
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

#[test]
fn a_partial_multi_line_frame_is_not_committed_past_its_directive() {
    let home = temp_home("restart");
    append_text(
        &home,
        &format!("{SOURCE_DIRECTIVE} workbuddy domestic\n{{\n  \"session_id\": \"s-multi\",\n"),
    );

    // 前半帧已经带换行落盘，worker 消费了一轮但还没拼出事件。
    let mut spool = HookSpool::new(&home);
    assert_eq!(spool.drain(|_| {}).unwrap(), 0);

    // 写完后半帧与下一条旧格式事件后 daemon 重启。
    append_text(
        &home,
        "  \"hook_event_name\": \"Stop\"\n}\n{\"agent_source\":\"workbuddy\",\"session_id\":\"s-legacy\"}\n",
    );
    drop(spool);

    let mut restarted = HookSpool::new(&home);
    let mut events = Vec::new();
    assert_eq!(restarted.drain(|v| events.push(v)).unwrap(), 2);
    assert_eq!(events[0]["session_id"], "s-multi");
    assert_eq!(events[0]["agent_source"], "workbuddy");
    assert_eq!(events[0]["agent_edition"], "domestic");
    assert_eq!(events[1]["session_id"], "s-legacy");
    assert_eq!(restarted.drain(|_| panic!("不得重复投递")).unwrap(), 0);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_open_frame_rewinds_without_redelivering_earlier_committed_lines() {
    let home = temp_home("tail");
    let legacy = json!({"agent_source":"workbuddy","session_id":"s-first"}).to_string();
    append_text(
        &home,
        &format!("{legacy}\n{SOURCE_DIRECTIVE} codebuddy-ide international\n{{\n"),
    );

    let mut spool = HookSpool::new(&home);
    let mut first = Vec::new();
    assert_eq!(spool.drain(|v| first.push(v)).unwrap(), 1);
    assert_eq!(first[0]["session_id"], "s-first");

    // 未完成帧尚未写完又 drain 了一次，随后重启补齐剩余行。
    assert_eq!(spool.drain(|_| {}).unwrap(), 0);
    drop(spool);
    append_text(&home, "  \"session_id\": \"s-second\"\n}\n");

    let mut restarted = HookSpool::new(&home);
    let mut second = Vec::new();
    assert_eq!(restarted.drain(|v| second.push(v)).unwrap(), 1);
    assert_eq!(second[0]["session_id"], "s-second");
    assert_eq!(second[0]["agent_source"], "codebuddy-ide");
    assert_eq!(second[0]["agent_edition"], "international");
    assert_eq!(restarted.drain(|_| {}).unwrap(), 0);
    std::fs::remove_dir_all(&home).unwrap();
}
