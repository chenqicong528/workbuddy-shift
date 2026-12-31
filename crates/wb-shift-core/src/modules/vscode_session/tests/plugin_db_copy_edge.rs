// 阶段②边界：复制源行的活跃/通道判据必须与只读列表（`plugin_db::load_rows_in` / `is_cbc`）一致。

#[tokio::test]
async fn plugin_db_copy_accepts_zero_deleted_and_archived_timestamps() {
    let _lock = crate::modules::TEST_ENV_LOCK.lock().await;
    let fx = PluginCopyFixture::new("zero-deleted-archived");
    let src_db = fx.create_db(DB_SRC_UID, 10);
    let _dst_db = fx.create_db(DB_DST_UID, 10);
    fx.insert_cbc_row(&src_db, DB_SRC_UID, DB_SRC_UUID);
    // 0 时间戳代表未删除/未归档（`load_rows_in` 用 COALESCE(col, 0) = 0，`gone_session_ids_in` 同理）。
    Connection::open(&src_db)
        .unwrap()
        .execute(
            "UPDATE conversations SET deleted_at = 0, archived_at = 0 WHERE id = ?1",
            [DB_SRC_UUID],
        )
        .unwrap();
    fx.write_body("proj-a", DB_SRC_UUID, "零时间戳正文");

    let listed = list_sessions_in(&fx.root, DB_SRC_UID);
    let listed_row = listed["sessions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == DB_SRC_UUID))
        .expect("只读列表应把 deleted_at=0 / archived_at=0 视为未删除活跃行");
    assert_eq!(listed_row["hasHistory"], serde_json::json!(true));

    let report = copy_sessions_in_with(
        VSCODE_STORE,
        VSCODE_COPY,
        &fx.root,
        &fx.backup,
        DB_SRC_UID,
        DB_DST_UID,
        &[CopyItem {
            workspace_hash: DB_WORKSPACE_HASH.to_string(),
            conversation_id: DB_SRC_UUID.to_string(),
            project_key: None,
            store: Some(super::plugin_db::STORE_DB.to_string()),
        }],
    )
    .expect("复制接口整体不应报错");
    assert_eq!(
        report["copied"].as_array().map(|rows| rows.len()),
        Some(1),
        "只读列表判定活跃的会话必须能复制：{report}"
    );
    assert!(report.get("errors").is_none(), "{report}");
}

#[tokio::test]
async fn plugin_db_copy_matches_trimmed_case_insensitive_cbc_provider_like_list() {
    let _lock = crate::modules::TEST_ENV_LOCK.lock().await;
    let fx = PluginCopyFixture::new("provider-case-space");
    let src_db = fx.create_db(DB_SRC_UID, 10);
    let _dst_db = fx.create_db(DB_DST_UID, 10);
    fx.insert_cbc_row(&src_db, DB_SRC_UID, DB_SRC_UUID);
    Connection::open(&src_db)
        .unwrap()
        .execute(
            "UPDATE conversations SET runtime_provider = 'CBC ' WHERE id = ?1",
            [DB_SRC_UUID],
        )
        .unwrap();
    fx.write_body("proj-a", DB_SRC_UUID, "大小写与空白形态 provider 正文");

    let listed = list_sessions_in(&fx.root, DB_SRC_UID);
    let listed_row = listed["sessions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == DB_SRC_UUID))
        .expect("只读列表应包含该行");
    assert_eq!(listed_row["store"], serde_json::json!(super::plugin_db::STORE_DB));
    assert_eq!(
        listed_row["hasHistory"],
        serde_json::json!(true),
        "is_cbc 按 trim + 忽略大小写判定，列表应按 JSONL 正文给出 hasHistory"
    );

    let report = copy_sessions_in_with(
        VSCODE_STORE,
        VSCODE_COPY,
        &fx.root,
        &fx.backup,
        DB_SRC_UID,
        DB_DST_UID,
        &[CopyItem {
            workspace_hash: DB_WORKSPACE_HASH.to_string(),
            conversation_id: DB_SRC_UUID.to_string(),
            project_key: None,
            store: Some(super::plugin_db::STORE_DB.to_string()),
        }],
    )
    .expect("复制接口整体不应报错");
    assert_eq!(
        report["copied"].as_array().map(|rows| rows.len()),
        Some(1),
        "列表按 is_cbc 识别为插件 5.x JSONL 的会话必须能走插件库复制：{report}"
    );
}
