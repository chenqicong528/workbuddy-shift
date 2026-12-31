//! 关联组与配对基线的实现；经 `session_link` 重新导出为 crate 公开 API。

mod baseline;
mod sanitize;
mod store;

pub use baseline::{
    baseline_memo, inheritable_baseline, load_baseline, load_pair_baseline,
    load_pair_baseline_cached, safe_baseline_ref, save_baseline, BaselineRecord, BaselineState,
    BASELINE_VERSION,
};
// 单测直接构造备忘（`baseline_memo` 的返回类型不需要被生产代码命名）；只在测试构建重导出，
// 避免非测试构建出现「导出了但没人用」的 unused_imports。
#[cfg(test)]
pub use baseline::BaselineMemo;
pub use sanitize::{audit_links, sanitize_store, LinkAudit};
pub use store::{
    active_member_for, add_active_member, find_group_for_identity, find_member, find_pair_base,
    load_store, load_store_with_repairs, member_variant, pair_key, representative_member,
    set_member_state, set_pair_base, validate_store, with_link_store_write, LinkGroup, LinkMember,
    LinkStore, MemberState, PairBase, StoreState, LINK_STORE_VERSION,
};

#[cfg(test)]
mod pair_order_tests {
    use super::*;
    use crate::modules::session::{LinkNamespace, SessionPaths};
    use crate::modules::session_link::{normalize_jsonl, BaselineState, NORMALIZATION_VERSION};
    use crate::modules::variant::WbVariant;
    use std::path::PathBuf;

    fn member(id: &str, uid: &str, sid: &str) -> LinkMember {
        LinkMember {
            member_id: id.to_string(),
            account_id: None,
            uid: uid.to_string(),
            session_id: sid.to_string(),
            variant: None,
            state: MemberState::Active,
            linked_at: 1,
            last_synced_at: None,
        }
    }

    /// 成员对是无序集合：`["m-b", "m-a"]` 与 `["m-a", "m-b"]` 是同一对。
    fn unsorted_group() -> LinkGroup {
        LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![
                member("m-b", "uid-b", "sess-b"),
                member("m-a", "uid-a", "sess-a"),
            ],
            pair_bases: vec![PairBase {
                member_ids: ["m-b".to_string(), "m-a".to_string()],
                baseline_ref: "base-ab".to_string(),
                normalization_version: NORMALIZATION_VERSION,
            }],
        }
    }

    fn temp_paths(tag: &str) -> (PathBuf, SessionPaths) {
        let root = std::env::temp_dir().join(format!(
            "wb_shift_pair_order_{tag}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).expect("create temp root");
        let paths = SessionPaths {
            store_root: root.join("store"),
            data_root: root.join("data"),
            link_namespace: LinkNamespace::WorkBuddy,
            auth_file: root.join("auth.info"),
        };
        (root, paths)
    }

    #[test]
    fn unsorted_stored_pair_is_found_and_updated_in_place() {
        let mut group = unsorted_group();
        let store = LinkStore {
            version: LINK_STORE_VERSION,
            revision: 1,
            groups: vec![group.clone()],
        };
        assert!(validate_store(&store).is_ok(), "无序成员对本身通过校验");
        assert_eq!(
            find_pair_base(&group, "m-a", "m-b").map(|pair| pair.baseline_ref.as_str()),
            Some("base-ab"),
            "正向查询也必须找到已存储的无序成员对基线"
        );

        set_pair_base(
            &mut group,
            "m-a",
            "m-b",
            "base-ab-next",
            NORMALIZATION_VERSION,
        );
        assert_eq!(group.pair_bases.len(), 1, "更新同一对不得追加第二条记录");
        assert_eq!(
            find_pair_base(&group, "m-b", "m-a").map(|pair| pair.baseline_ref.as_str()),
            Some("base-ab-next")
        );
    }

    #[test]
    fn unsorted_stored_pair_loads_baseline_and_survives_store_write() {
        let (root, paths) = temp_paths("io");
        let group = unsorted_group();
        let body = concat!(
            r#"{"type":"user","sessionId":"sess-a","text":"hi"}"#,
            "\n",
            r#"{"type":"assistant","sessionId":"sess-a","text":"ok"}"#,
            "\n"
        );
        let normalized = normalize_jsonl(body, "sess-a").expect("normalize");
        save_baseline(&paths, "base-ab", &normalized).expect("save baseline");

        std::fs::create_dir_all(&paths.store_root).expect("create store root");
        let store = LinkStore {
            version: LINK_STORE_VERSION,
            revision: 1,
            groups: vec![group],
        };
        std::fs::write(
            paths.session_links_file(),
            serde_json::to_string_pretty(&store).expect("serialize"),
        )
        .expect("write links file");

        let loaded = load_store(&paths);
        let StoreState::Ready(store) = &loaded else {
            panic!("store should load: {loaded:?}");
        };
        assert!(
            matches!(
                load_pair_baseline(&paths, &store.groups[0], "m-a", "m-b"),
                BaselineState::Ready(_)
            ),
            "已加载的配对基线对无序存储成员对应可读取"
        );

        with_link_store_write(&paths, |store| {
            set_pair_base(
                &mut store.groups[0],
                "m-a",
                "m-b",
                "base-ab2",
                NORMALIZATION_VERSION,
            );
            Ok(())
        })
        .expect("set_pair_base on unsorted pair must not duplicate pair_key");

        let _ = std::fs::remove_dir_all(root);
    }
}
