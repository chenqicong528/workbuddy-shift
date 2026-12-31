    /// 目标库推进 `last_message_at` / `revision` 失败时，已写入的目标正文必须回滚，不得报失败却留下正文改动。
    #[tokio::test]
    async fn plugin_db_sync_db_touch_failure_rolls_back_written_body() {
        let _env_lock = crate::modules::TEST_ENV_LOCK.lock().await;
        let fixture = Fixture::new("plugin-db-sync-touch-rollback");
        let home = fixture.base.join("sbox-home");
        std::fs::create_dir_all(&home).unwrap();
        let _guard = PdbHomeGuard::new(home.clone());
        let projects = home.join(".codebuddy").join("projects");
        pdb_write_jsonl(&projects, PDB_CBC_SRC, "marker");
        let src_db = pdb_create_db(&fixture, PDB_SRC_UID);
        let dst_db = pdb_create_db(&fixture, PDB_DST_UID);
        pdb_insert_row(&src_db, PDB_CBC_SRC, PDB_SRC_UID, "源会话", 5000, "cbc");
        write(
            &crate::modules::account::accounts_file_in(&fixture.store),
            &json!([
                {"id": "acc-src", "uid": PDB_SRC_UID, "variant": "cn"},
                {"id": "acc-dst", "uid": PDB_DST_UID, "variant": "cn"}
            ])
            .to_string(),
        );
        let report = crate::modules::vscode_session::copy_sessions_in_with(
            VSCODE_STORE,
            crate::modules::vscode_session::VSCODE_COPY,
            &fixture.root,
            &fixture.backup,
            PDB_SRC_UID,
            PDB_DST_UID,
            &[CopyItem {
                workspace_hash: PDB_WS.to_string(),
                conversation_id: PDB_CBC_SRC.to_string(),
                project_key: None,
                store: Some(crate::modules::vscode_session::plugin_db::STORE_DB.to_string()),
            }],
        )
        .expect("阶段②复制应成功");
        let dst_id = report["copied"][0]["newId"].as_str().unwrap().to_string();
        let paths = fixture.paths();
        let errors = register_copied_sessions(&fixture.root, &paths, WbVariant::Cn, &report);
        assert!(errors.is_empty(), "复制后登记关联应成功：{errors:?}");

        let src_body = projects.join("proj-a").join(format!("{PDB_CBC_SRC}.jsonl"));
        let extra = json!({
            "id": "m-extra",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": "extra-step"}],
            "sessionId": PDB_CBC_SRC,
            "timestamp": 1_700_000_000_010_i64,
        });
        let mut text = std::fs::read_to_string(&src_body).unwrap();
        text.push_str(&format!("{extra}\n"));
        std::fs::write(&src_body, &text).unwrap();

        // 归属门禁只读表/行，触发器放行 SELECT；正文追加后 DB UPDATE 才失败。
        Connection::open(&dst_db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_conversation_update BEFORE UPDATE ON conversations \
                 BEGIN SELECT RAISE(ABORT, 'simulated update failure'); END;",
            )
            .unwrap();

        let dst_body = projects.join("proj-a").join(format!("{dst_id}.jsonl"));
        let dst_before = std::fs::read_to_string(&dst_body).unwrap();
        assert_eq!(dst_before.lines().count(), 2);

        let target = json!({"id": "acc-dst", "uid": PDB_DST_UID, "nickname": "目标账号"});
        let preview = links_preview_at(&fixture.root, &paths, PDB_SRC_UID, &target).unwrap();
        let group = &preview["groups"][0];
        assert_eq!(group["verdict"], json!("fastForward"), "{preview}");
        let result = sync_selected_at(
            &fixture.root,
            &paths,
            PDB_SRC_UID,
            &target,
            &[selection(
                group["groupId"].as_str().unwrap(),
                group["previewToken"].as_str().unwrap(),
                SyncMode::FastForward,
            )],
        )
        .unwrap();
        assert_eq!(result["synced"].as_array().map(|a| a.len()), Some(0), "{result}");
        assert_eq!(result["errors"].as_array().map(|a| a.len()), Some(1), "{result}");

        assert_eq!(
            std::fs::read_to_string(&dst_body).unwrap(),
            dst_before,
            "DB 元数据推进失败导致同步报失败时，目标正文必须回滚到同步前内容"
        );
        let conn = Connection::open(&dst_db).unwrap();
        let (last_message_at, revision): (i64, i64) = conn
            .query_row(
                "SELECT last_message_at, revision FROM conversations WHERE id = ?1",
                [&dst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(last_message_at, 5000, "失败的同步不得改动目标行 last_message_at");
        assert_eq!(revision, 11, "失败的同步不得推进目标行 revision");
    }

    /// 目标库推进时间与 revision 必须单调不回退：行内当前值更大时不得被 head_revision 或墙钟覆盖变小。
    #[tokio::test]
    async fn plugin_db_sync_touch_never_regresses_revision_or_last_message_at() {
        let _env_lock = crate::modules::TEST_ENV_LOCK.lock().await;
        let fixture = Fixture::new("plugin-db-sync-monotonic-touch");
        let home = fixture.base.join("sbox-home");
        std::fs::create_dir_all(&home).unwrap();
        let _guard = PdbHomeGuard::new(home.clone());
        let projects = home.join(".codebuddy").join("projects");
        pdb_write_jsonl(&projects, PDB_CBC_SRC, "marker");
        let src_db = pdb_create_db(&fixture, PDB_SRC_UID);
        let dst_db = pdb_create_db(&fixture, PDB_DST_UID);
        pdb_insert_row(&src_db, PDB_CBC_SRC, PDB_SRC_UID, "源会话", 5000, "cbc");
        write(
            &crate::modules::account::accounts_file_in(&fixture.store),
            &json!([
                {"id": "acc-src", "uid": PDB_SRC_UID, "variant": "cn"},
                {"id": "acc-dst", "uid": PDB_DST_UID, "variant": "cn"}
            ])
            .to_string(),
        );
        let report = crate::modules::vscode_session::copy_sessions_in_with(
            VSCODE_STORE,
            crate::modules::vscode_session::VSCODE_COPY,
            &fixture.root,
            &fixture.backup,
            PDB_SRC_UID,
            PDB_DST_UID,
            &[CopyItem {
                workspace_hash: PDB_WS.to_string(),
                conversation_id: PDB_CBC_SRC.to_string(),
                project_key: None,
                store: Some(crate::modules::vscode_session::plugin_db::STORE_DB.to_string()),
            }],
        )
        .expect("阶段②复制应成功");
        let dst_id = report["copied"][0]["newId"].as_str().unwrap().to_string();
        let paths = fixture.paths();
        let errors = register_copied_sessions(&fixture.root, &paths, WbVariant::Cn, &report);
        assert!(errors.is_empty(), "复制后登记关联应成功：{errors:?}");

        // 模拟目标行已带有比 catalog_metadata 更新的修订号与更晚的消息时间。
        let future_ts = 4_100_000_000_000_i64;
        Connection::open(&dst_db)
            .unwrap()
            .execute(
                "UPDATE conversations SET revision = 900, last_message_at = ?1 WHERE id = ?2",
                rusqlite::params![future_ts, dst_id],
            )
            .unwrap();

        let src_body = projects.join("proj-a").join(format!("{PDB_CBC_SRC}.jsonl"));
        let extra = json!({
            "id": "m-extra",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": "extra-step"}],
            "sessionId": PDB_CBC_SRC,
            "timestamp": 1_700_000_000_020_i64,
        });
        let mut text = std::fs::read_to_string(&src_body).unwrap();
        text.push_str(&format!("{extra}\n"));
        std::fs::write(&src_body, &text).unwrap();

        let target = json!({"id": "acc-dst", "uid": PDB_DST_UID, "nickname": "目标账号"});
        let preview = links_preview_at(&fixture.root, &paths, PDB_SRC_UID, &target).unwrap();
        let group = &preview["groups"][0];
        assert_eq!(group["verdict"], json!("fastForward"), "{preview}");
        let result = sync_selected_at(
            &fixture.root,
            &paths,
            PDB_SRC_UID,
            &target,
            &[selection(
                group["groupId"].as_str().unwrap(),
                group["previewToken"].as_str().unwrap(),
                SyncMode::FastForward,
            )],
        )
        .unwrap();
        assert_eq!(result["synced"].as_array().map(|a| a.len()), Some(1), "{result}");

        let conn = Connection::open(&dst_db).unwrap();
        let (last_message_at, revision): (i64, i64) = conn
            .query_row(
                "SELECT last_message_at, revision FROM conversations WHERE id = ?1",
                [&dst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            last_message_at, future_ts,
            "last_message_at 不得因同步写入而倒退到更早的时刻"
        );
        assert!(revision > 900, "行内 revision 900 不得回退成 {revision}");
        let head: i64 = conn
            .query_row("SELECT head_revision FROM catalog_metadata WHERE singleton = 1", [], |r| r.get(0))
            .unwrap();
        assert!(head >= revision, "catalog head_revision 应不小于已分配的行 revision");
    }
