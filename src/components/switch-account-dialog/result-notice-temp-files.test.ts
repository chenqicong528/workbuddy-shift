import { beforeEach, describe, expect, it, vi } from "vitest";

import type { AccountMeta, SwitchResult, TemporaryFileInfo } from "@/lib/types";

import { notifySwitchResult } from "./result-notice";

/** 临时残留去重口径：同一份残留跨报告只报一次，但不同文件/不同扫描问题绝不能被合并。 */
const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  warning: vi.fn(),
  error: vi.fn(),
  info: vi.fn(),
}));

vi.mock("sonner", () => ({ toast: toastMock }));

const account = { id: "acc-target", uid: "uid-target", nickname: "目标账号" } as AccountMeta;

const PENDING_TITLE = "会话已完成，部分临时文件待清理";
const RECOVERY_TITLE = "有临时备份需要确认";

function fileInfo(overrides: Partial<TemporaryFileInfo>): TemporaryFileInfo {
  return {
    operationId: "op-1",
    sessionId: "sess-1",
    title: "会话一",
    state: "cleanupPending",
    reason: "临时目录删除失败",
    ...overrides,
  };
}

function notifyWith(partial: Partial<SwitchResult>): void {
  notifySwitchResult({
    result: { ok: true, account: "acc-target", backup: null, ...partial },
    account,
    sessions: [],
    syncGroups: [],
    requestedCopy: false,
    requestedSync: false,
  });
}

function descriptionsOf(mock: ReturnType<typeof vi.fn>, title: string): string[] {
  return mock.mock.calls
    .filter(([calledTitle]) => calledTitle === title)
    .map(([, options]) => String((options as { description?: string }).description ?? ""));
}

describe("notifySwitchResult：临时文件残留去重", () => {
  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  it("同一操作下不同会话的残留各自保留，不丢第二条", () => {
    notifyWith({
      sessionCopy: {
        temporaryFiles: [
          fileInfo({ sessionId: "sess-a", title: "会话甲", reason: "甲目录占用" }),
          fileInfo({ sessionId: "sess-b", title: "会话乙", reason: "乙目录占用" }),
        ],
      } as SwitchResult["sessionCopy"],
    });

    const details = descriptionsOf(toastMock.warning, PENDING_TITLE);
    expect(details).toHaveLength(1);
    expect(details[0]).toContain("会话甲");
    expect(details[0]).toContain("会话乙");
  });

  it("多条无 operationId 的扫描损坏问题按各自原因分别展示", () => {
    notifyWith({
      sessionRecovery: {
        temporaryFiles: [
          fileInfo({
            operationId: "",
            sessionId: undefined,
            title: undefined,
            state: "needsRecovery",
            reason: "操作日志损坏：op-a.json",
          }),
          fileInfo({
            operationId: "",
            sessionId: undefined,
            title: undefined,
            state: "needsRecovery",
            reason: "维护记录读取失败：life-b.json",
          }),
        ],
      } as SwitchResult["sessionRecovery"],
    });

    const details = descriptionsOf(toastMock.error, RECOVERY_TITLE);
    expect(details).toHaveLength(1);
    expect(details[0]).toContain("操作日志损坏：op-a.json");
    expect(details[0]).toContain("维护记录读取失败：life-b.json");
  });

  it("同一份残留在不同报告里状态升级时只按 needsRecovery 报一次，不重复弹待清理", () => {
    const base = { operationId: "op-shared", sessionId: "sess-x", title: "共享残留" };
    notifyWith({
      sessionCopy: {
        temporaryFiles: [fileInfo({ ...base, state: "cleanupPending" })],
      } as SwitchResult["sessionCopy"],
      sessionRecovery: {
        temporaryFiles: [fileInfo({ ...base, state: "needsRecovery", reason: "需人工确认恢复" })],
      } as SwitchResult["sessionRecovery"],
    });

    expect(descriptionsOf(toastMock.warning, PENDING_TITLE)).toHaveLength(0);
    const recoveryDetails = descriptionsOf(toastMock.error, RECOVERY_TITLE);
    expect(recoveryDetails).toHaveLength(1);
    expect(recoveryDetails[0]).toContain("共享残留");
  });

  it("同一份残留在复制/同步报告里重复上报时仍只提示一次", () => {
    const item = fileInfo({ operationId: "op-dup", sessionId: "sess-dup", title: "重复残留" });
    notifyWith({
      sessionCopy: { temporaryFiles: [item] } as SwitchResult["sessionCopy"],
      sessionSync: {
        synced: [],
        skipped: [],
        errors: [],
        temporaryFiles: [item],
      } as SwitchResult["sessionSync"],
    });

    const details = descriptionsOf(toastMock.warning, PENDING_TITLE);
    expect(details).toHaveLength(1);
    expect(details[0]?.split("重复残留")).toHaveLength(2);
  });
});
