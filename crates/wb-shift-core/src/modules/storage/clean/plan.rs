//! 计划的数据结构与执行阶段：进回收站、整库备份、删行、失败收集。
//!
//! 单独成文件有两个原因：`mod.rs` 只保留「目标 → 计划」的分发，越过 500 行会被
//! `scripts/check-structure.mjs` 拦下；执行口径（**失败继续**、备份去重、先落盘清单再删行）
//! 集中在这里，改执行行为时不必在分发逻辑里翻找。

use super::super::sessions::Bundle;
use super::super::trash::{self, RowSnapshot, TrashEntry};
use super::super::{invalidate_scan_cache, roots::Usage};
use super::{backup_db, delete_rows, remove_group_members, CleanContext};
use crate::modules::variant::WbVariant;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 计划里的一项（文件或目录）。
#[derive(Clone, Debug)]
pub(super) struct Work {
    pub(super) root_id: &'static str,
    pub(super) root: PathBuf,
    pub(super) path: PathBuf,
    pub(super) usage: Usage,
    pub(super) category: String,
    pub(super) session_id: Option<String>,
}

/// 要删的 DB 行：旧扫描包，或新「按路径指纹」目标。
#[derive(Clone, Debug)]
enum RowSource {
    Bundle(Bundle),
    Paths {
        id: String,
        variant: String,
        data_root: PathBuf,
        row: Option<Map<String, Value>>,
        deletable: bool,
    },
}

/// 要删的 DB 行。
#[derive(Clone, Debug)]
pub(super) struct RowWork {
    source: RowSource,
}

impl RowWork {
    pub(super) fn bundle(bundle: Bundle) -> Self {
        Self {
            source: RowSource::Bundle(bundle),
        }
    }

    pub(super) fn paths(
        id: &str,
        variant: &str,
        data_root: PathBuf,
        row: Option<Map<String, Value>>,
        deletable: bool,
    ) -> Self {
        Self {
            source: RowSource::Paths {
                id: id.to_string(),
                variant: variant.to_string(),
                data_root,
                row,
                deletable,
            },
        }
    }

    fn data_root<'a>(&'a self, ctx: &'a CleanContext) -> &'a Path {
        match &self.source {
            RowSource::Paths { data_root, .. } => data_root,
            RowSource::Bundle(_) => &ctx.data_root,
        }
    }

    pub(super) fn id(&self) -> &str {
        match &self.source {
            RowSource::Bundle(bundle) => &bundle.id,
            RowSource::Paths { id, .. } => id,
        }
    }

    pub(super) fn variant(&self) -> &str {
        match &self.source {
            RowSource::Bundle(bundle) => &bundle.variant,
            RowSource::Paths { variant, .. } => variant,
        }
    }

    pub(super) fn snapshot(&self) -> Option<&Map<String, Value>> {
        match &self.source {
            RowSource::Bundle(bundle) => bundle.row.as_ref(),
            RowSource::Paths { row, .. } => row.as_ref(),
        }
    }

    /// 行是否允许删除（guard 一致 / 无 guard 且行存在）。
    fn deletable(&self) -> bool {
        match &self.source {
            RowSource::Bundle(_) => true,
            RowSource::Paths { deletable, .. } => *deletable,
        }
    }
}

#[derive(Default)]
pub(super) struct Plan {
    pub(super) works: Vec<Work>,
    pub(super) rows: Vec<RowWork>,
    /// 校验未过、未进入删除流程的项（路径指纹 / 行指纹不一致等）。
    pub(super) skipped: Vec<Value>,
    pub(super) warnings: Vec<String>,
    pub(super) labels: Vec<String>,
    /// 计划阶段的说明（「将删除 N 条…」）：一键清理冗余副本用它讲清保留规则。
    pub(super) note: Option<String>,
    /// 执行阶段的同一条说明（「已删除 N 条…」）：只改时态，数字与计划一致。
    pub(super) note_done: Option<String>,
}

impl Plan {
    pub(super) fn totals(&self) -> Usage {
        self.works.iter().fold(Usage::default(), |mut acc, work| {
            acc.add(work.usage);
            acc
        })
    }
}

/// 执行计划：逐项进回收站，再删行。
///
/// `break` 已彻底移除：单项失败只进 `failures`，其余项照做；`failures` 非空时**仍然删行**
/// （行有自己的 `deletable` 判定，与文件成败无关），最后一次性汇总。
pub(super) fn execute(ctx: &CleanContext, mut plan: Plan) -> Result<Value, String> {
    let stamp = trash::new_entry_id(&ctx.roots);
    // 按目标档位 + 数据根分组：跨档目标必须删各自的库、备份各自的库，同库同 id 只删一次。
    let mut groups: Vec<(WbVariant, PathBuf, Vec<String>)> = Vec::new();
    for row in plan.rows.iter().filter(|row| row.deletable()) {
        let variant = WbVariant::parse(Some(row.variant()));
        let data_root = row.data_root(ctx).to_path_buf();
        if let Some((_, _, ids)) = groups.iter_mut().find(|(item_variant, item_root, _)| {
            *item_variant == variant && item_root == &data_root
        }) {
            if !ids.iter().any(|id| id == row.id()) {
                ids.push(row.id().to_string());
            }
        } else {
            groups.push((variant, data_root, vec![row.id().to_string()]));
        }
    }

    // 只有确实要删的行才需要整库备份；全部被 guard 跳过时不产生备份。
    let mut db_backups = Vec::new();
    let mut reused_backup = None;
    for (variant, data_root, _) in &groups {
        let outcome = backup_db(ctx, *variant, data_root, &stamp)?;
        if reused_backup.is_none() {
            reused_backup = outcome.reused_from.clone();
        }
        db_backups.push(outcome.path);
    }

    let mut entry = TrashEntry {
        id: stamp.clone(),
        created_at: trash::now_ms(),
        items: Vec::new(),
        // 只记录实际可删（将被删）的行：被 guard 跳过的行仍在库里，写进清单会让恢复永远报「行已存在」。
        rows: plan
            .rows
            .iter()
            .filter(|row| row.deletable())
            .filter_map(|row| {
                row.snapshot().map(|snapshot| RowSnapshot {
                    variant: row.variant().to_string(),
                    table: "sessions".to_string(),
                    db_path: row
                        .data_root(ctx)
                        .join("workbuddy.db")
                        .to_string_lossy()
                        .to_string(),
                    row: snapshot.clone(),
                })
            })
            .collect(),
        db_backups,
    };

    let mut failures: Vec<Value> = Vec::new();
    let mut moved_session_ids: Vec<String> = Vec::new();
    let mut moved_set: HashSet<String> = HashSet::new();
    // 计划阶段被判 skipped 的项，加上「计划后、执行前被外部删掉」的项：后者既没移动也
    // 没失败，如果静默丢掉，调用方会看到「dry-run 说有 5 项 / 实际只动了 4 项」却查不到
    // 原因（客户端在跑时日志轮转就会这样）。
    let mut skipped = plan.skipped;
    for work in &plan.works {
        if !work.path.exists() {
            skipped.push(json!({
                "path": work.path.to_string_lossy(),
                "reason": "missing",
            }));
            continue;
        }
        let outcome = trash::move_unit(
            &ctx.roots,
            &stamp,
            work.root_id,
            &work.root,
            &work.path,
            &work.category,
            work.session_id.as_deref(),
        );
        match outcome {
            Ok(item) => {
                if let Some(session_id) = &work.session_id {
                    if moved_set.insert(session_id.clone()) {
                        moved_session_ids.push(session_id.clone());
                    }
                }
                entry.items.push(item);
            }
            Err(error) => {
                // 收集失败继续：单项失败不挡其它项，行删除也在后面对照处理。
                failures.push(json!({
                    "path": work.path.to_string_lossy(),
                    "error": error,
                }));
            }
        }
    }

    // 文件已移动的项先落盘清单，保证中断也能恢复。
    trash::write_manifest(&ctx.roots, &entry)?;

    let mut deleted_rows = 0_usize;
    let mut deleted_ids: Vec<String> = Vec::new();
    let mut deleted_by_variant: Vec<(WbVariant, Vec<String>)> = Vec::new();
    // 每个库各用一个事务删完该库行（逐行自动提交会变成 N 次 fsync）；结果仍按行对账。
    for (variant, data_root, ids) in &groups {
        if ids.is_empty() {
            continue;
        }
        let outcomes = delete_rows(data_root, ids);
        for (id, outcome) in ids.iter().zip(outcomes) {
            match outcome {
                Ok(()) => {
                    deleted_rows += 1;
                    deleted_ids.push(id.clone());
                    if let Some((_, variant_ids)) = deleted_by_variant
                        .iter_mut()
                        .find(|(item_variant, _)| item_variant == variant)
                    {
                        variant_ids.push(id.clone());
                    } else {
                        deleted_by_variant.push((*variant, vec![id.clone()]));
                    }
                }
                Err(error) => failures.push(json!({ "sessionId": id, "error": error })),
            }
        }
    }
    for (variant, ids) in &deleted_by_variant {
        // 会话行已删、不可回滚：同步失败只能告警 + 记日志，不得让整次清理返回失败。
        if let Err(error) = remove_group_members(ctx.store(), *variant, ids) {
            plan.warnings.push(format!("会话关联记录同步失败：{error}"));
            crate::modules::error_log::record_in(
                ctx.store(),
                "session_links",
                "清理后同步关联记录失败",
                &error,
            );
        }
    }
    if !plan.rows.is_empty() {
        trash::write_manifest(&ctx.roots, &entry)?;
    }

    let moved = entry.items.iter().fold(Usage::default(), |mut acc, item| {
        acc.add(item.usage);
        acc
    });
    invalidate_scan_cache();

    Ok(json!({
        "dryRun": false,
        "trashId": stamp,
        "sessionIds": deleted_ids,
        "movedSessionIds": moved_session_ids,
        "skipped": skipped,
        "reusedBackup": reused_backup.map(Value::String).unwrap_or(Value::Null),
        "moved": entry.items.len(),
        "deletedRows": deleted_rows,
        "bytes": moved.bytes,
        "files": moved.files,
        "failures": failures,
        "warnings": plan.warnings,
        "labels": plan.labels,
        "note": plan.note_done.or(plan.note),
        "manifest": trash::entry_dir(&ctx.roots, &stamp)?.join(trash::MANIFEST_NAME).to_string_lossy(),
    }))
}

// ---------------------------------------------------------------------------
// 清理后的关联表同步：`db::remove_group_members` 的行为（用例体在 `tests/plan.rs`）
// ---------------------------------------------------------------------------
// 为什么这套断言不放在 `db.rs`，也不留在这个文件里：
//
// 1. 被测函数 `remove_group_members` 由 `db.rs` 提供，但断言要造一份合法的关联主表
//    （`session_links.json`）+ `sessions` 表夹具；`db.rs` 加上夹具就会越过 500 行门禁，
//    必须去 `docs/ARCHITECTURE.md` 的豁免表登记（能不加就不加）。
// 2. `plan.rs` 本体同样被这条门禁卡着：本文件只保留「目标 → 计划 → 执行」的生产逻辑，
//    再多放几条用例就会红——上一轮为了塞下新夹具把这段注释从 6 行压到 2 行，正是
//    这个阈值的症状。按仓库惯例（`session_groups/tests/`、`session_link/tests/` 同款
//    `include!` 装配）把用例体移到 `tests/plan.rs`，本文件只留装配与这段说明。
// 3. 用例名、断言与 `#[cfg(test)]` 语义一律不变，移动只为让文件规模回到阈值内。
// 4. 夹具必须与被测函数的**同一模块可见性**下运行：`include!` 装进本文件的 `mod tests`，
//    因此 `use super::*` 能拿到 `plan` 的私有导入（`Value` / `PathBuf` / `json!` /
//    `remove_group_members`）。放到 crate 级 `tests/` 目录就拿不到这些，只能把导入面
//    放宽成 `pub`，那是另一种债务。
#[cfg(test)]
mod tests {
    use super::*;

    include!("tests/plan.rs");
}
