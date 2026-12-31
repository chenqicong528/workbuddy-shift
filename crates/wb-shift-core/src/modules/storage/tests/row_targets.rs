//! `sessionPaths` 的行删除库定位与回收站行快照契约。

use super::fixture::{fingerprinted, list_backup_dbs, lock_snapshot, paths_target, Sandbox};
use crate::modules::storage::{restore_entry, StorageRoots};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::Path;

fn make_db_with_rows(db: &Path, ids: &[&str]) {
    if let Some(parent) = db.parent() {
        std::fs::create_dir_all(parent).expect("建数据库目录");
    }
    let conn = Connection::open(db).expect("建库");
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY, cwd TEXT NOT NULL, user_id TEXT NOT NULL,
            title TEXT, custom_title TEXT, status TEXT NOT NULL DEFAULT 'Completed',
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            deleted_at INTEGER, is_playground INTEGER NOT NULL DEFAULT 0
        );",
    )
    .expect("建表");
    for id in ids {
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, deleted_at, is_playground)
             VALUES (?1, 'D:/proj', 'u1', 't', 1, 2, NULL, 0)",
            rusqlite::params![id],
        )
        .expect("写行");
    }
}

fn row_count(db: &Path, id: &str) -> i64 {
    Connection::open(db)
        .expect("开库")
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get(0),
        )
        .expect("查行")
}

fn restore_ok(roots: &StorageRoots, result: &Value) {
    let trash_id = result["trashId"].as_str().expect("trashId");
    let restored = restore_entry(roots, trash_id).expect("恢复调用成功");
    assert_eq!(
        restored["failures"],
        json!([]),
        "恢复不应失败（尤其不能把未删的行重复插回）：{restored}"
    );
    assert_eq!(restored["purged"], json!(true), "{restored}");
}

#[test]
fn session_paths_row_is_deleted_backed_up_and_restored_in_target_variant_db() {
    let _guard = lock_snapshot();
    let sandbox = Sandbox::new("paths-cross-variant-db");
    sandbox.make_db(&[("shared", None), ("cn-only", None)]);
    let cn_db = sandbox.data_root.join("workbuddy.db");

    let ai_root = sandbox.roots.client_ai.clone();
    let ai_db = ai_root.join("workbuddy.db");
    make_db_with_rows(&ai_db, &["shared", "ai-only"]);
    let ai_body = ai_root.join("projects/ws/shared.jsonl");
    std::fs::create_dir_all(ai_body.parent().expect("父目录")).expect("建国际版正文目录");
    std::fs::write(&ai_body, b"{\"type\":\"user\"}\n").expect("写国际版正文");

    let mut target = paths_target(
        "shared",
        vec![fingerprinted(&ai_body, "body")],
        true,
        Some(json!({"updatedAt": 2, "deletedAt": 0})),
    );
    target["variant"] = json!("ai");

    let result = sandbox
        .session_clean(json!([target]), false)
        .expect("跨档 sessionPaths 执行成功");

    assert_eq!(
        row_count(&ai_db, "shared"),
        0,
        "目标档位（ai）库里的行必须被删除"
    );
    assert_eq!(
        row_count(&cn_db, "shared"),
        1,
        "国内版同 id 行不得因目标指定 ai 而被误删"
    );
    assert_eq!(row_count(&ai_db, "ai-only"), 1);
    assert!(!ai_body.exists(), "国际版正文应已移入回收站");
    assert!(
        list_backup_dbs(&sandbox.roots)
            .iter()
            .any(|path| path.ends_with("ai.db")),
        "删国际版行前必须备份国际版库：{:?}",
        list_backup_dbs(&sandbox.roots)
    );

    assert_eq!(result["deletedRows"], json!(1), "{result}");
    restore_ok(&sandbox.roots, &result);
    assert_eq!(row_count(&ai_db, "shared"), 1, "恢复必须回到国际版库");
    assert_eq!(row_count(&cn_db, "shared"), 1);
    assert!(ai_body.exists(), "正文恢复到原路径");
}

#[test]
fn row_guard_mismatch_does_not_put_unremoved_row_into_trash_manifest() {
    let _guard = lock_snapshot();
    let sandbox = Sandbox::new("paths-mismatch-no-row-snapshot");
    sandbox.make_db(&[("s1", None)]);
    sandbox.write_session_assets("s1");
    let body = sandbox.data_root.join("projects/ws/s1.jsonl");
    let db = sandbox.data_root.join("workbuddy.db");

    let target = paths_target(
        "s1",
        vec![fingerprinted(&body, "body")],
        true,
        Some(json!({"updatedAt": 999_999, "deletedAt": 0})),
    );
    let result = sandbox
        .session_clean(json!([target]), false)
        .expect("guard 不一致只跳过行、文件照移");
    assert_eq!(result["deletedRows"], json!(0));
    assert_eq!(row_count(&db, "s1"), 1);

    restore_ok(&sandbox.roots, &result);
    assert!(body.exists(), "文件恢复");
    assert_eq!(row_count(&db, "s1"), 1, "原行未删也仍在库中");
}
