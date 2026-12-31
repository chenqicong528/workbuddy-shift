import { beforeEach, describe, expect, it, vi } from "vitest";

const getCreditStatistics = vi.fn();
const refreshOfficialUsage = vi.fn();

vi.mock("@/lib/api", () => ({
  getCreditStatistics: (...args: unknown[]) => getCreditStatistics(...args),
  refreshOfficialUsage: (...args: unknown[]) => refreshOfficialUsage(...args),
  asError: (cause: unknown) => (cause instanceof Error ? cause.message : String(cause)),
  logError: async () => undefined,
}));

import type { CreditOfficialUsage, CreditStatistics } from "@/lib/types";
import { runProgressiveRefresh } from "./progressive-refresh";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function statsWithOfficial(
  marker: string,
  officialUsage: CreditStatistics["officialUsage"],
): CreditStatistics {
  return { generatedAt: 1, marker, officialUsage } as unknown as CreditStatistics;
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
}

describe("runProgressiveRefresh：并行提交竞态", () => {
  beforeEach(() => {
    getCreditStatistics.mockReset();
    refreshOfficialUsage.mockReset();
  });

  it("官方结果先提交时，晚到的积分回读不能用过期 officialUsage 覆盖页面", async () => {
    const staleOfficial = { status: "partial", collectedAt: 100 } as CreditOfficialUsage;
    const freshOfficial = { status: "complete", collectedAt: 200 } as CreditOfficialUsage;
    const localStats = statsWithOfficial("local", staleOfficial);

    // 第二次 getCreditStatistics（积分回读）故意晚于第三次（官方 base 回读）返回，
    // 模拟积分快照在官方采集完成前已生成、但 IPC/网络晚到。
    const creditsRead = deferred<CreditStatistics>();
    const officialBaseRead = deferred<CreditStatistics>();
    let callCount = 0;
    getCreditStatistics.mockImplementation(() => {
      callCount += 1;
      if (callCount === 1) return Promise.resolve(localStats);
      if (callCount === 2) return creditsRead.promise;
      if (callCount === 3) return officialBaseRead.promise;
      return Promise.resolve(localStats);
    });

    const officialFetch = deferred<{
      officialUsage: CreditOfficialUsage;
      elapsedMs: number;
      reused: boolean;
    }>();
    refreshOfficialUsage.mockImplementation(() => officialFetch.promise);

    const state: { current: CreditStatistics | null } = { current: null };
    const committed: CreditStatistics[] = [];
    const phases: string[] = [];
    const runPromise = runProgressiveRefresh(
      {
        commit: (next) => {
          committed.push(next);
          state.current = next;
        },
        refreshCredits: async () => undefined,
        loadAccountIds: async () => ["a1"],
      },
      {
        onLocal: () => undefined,
        onCredits: () => phases.push("credits"),
        onOfficial: () => phases.push("official"),
        onPhase: (patch) => {
          if (patch.credits) phases.push("phase-credits");
          if (patch.official) phases.push("phase-official");
        },
      },
    );

    await flushMicrotasks();
    expect(callCount).toBe(2);

    // 官方采集完成并先落屏。
    officialFetch.resolve({ officialUsage: freshOfficial, elapsedMs: 50, reused: false });
    await flushMicrotasks();
    expect(callCount).toBe(3);
    officialBaseRead.resolve(statsWithOfficial("official-base", staleOfficial));
    await flushMicrotasks();
    expect(state.current?.officialUsage).toBe(freshOfficial);

    // 积分回读晚到，其快照里的 officialUsage 仍是采集前的旧值。
    creditsRead.resolve(statsWithOfficial("credits-next", staleOfficial));
    await runPromise;

    expect(committed.length).toBeGreaterThanOrEqual(3);
    expect(phases).toContain("phase-credits");
    expect(phases).toContain("phase-official");
    expect(state.current?.officialUsage).toBe(freshOfficial);
    expect((state.current as unknown as { marker?: string } | null)?.marker).toBe("credits-next");
  });

  it("官方失败横幅先落屏时，晚到的积分回读不能把它盖回旧状态", async () => {
    const staleOfficial = { status: "partial", collectedAt: 100 } as CreditOfficialUsage;
    const localStats = statsWithOfficial("local", staleOfficial);
    const creditsRead = deferred<CreditStatistics>();
    let callCount = 0;
    getCreditStatistics.mockImplementation(() => {
      callCount += 1;
      if (callCount === 1) return Promise.resolve(localStats);
      if (callCount === 2) return creditsRead.promise;
      return Promise.resolve(statsWithOfficial("base", staleOfficial));
    });
    refreshOfficialUsage.mockRejectedValue(new Error("network down"));

    const state: { current: CreditStatistics | null } = { current: null };
    const runPromise = runProgressiveRefresh(
      {
        commit: (next) => {
          state.current = next;
        },
        refreshCredits: async () => undefined,
        loadAccountIds: async () => ["a1"],
      },
      {
        onLocal: () => undefined,
        onCredits: () => undefined,
        onOfficial: () => undefined,
        onPhase: () => undefined,
      },
    );

    // 等官方失败分支完成提交（失败分支不依赖积分回读，可自行走完）。
    for (let i = 0; i < 20 && state.current?.officialUsage?.status !== "unavailable"; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    expect(state.current?.officialUsage?.status).toBe("unavailable");

    creditsRead.resolve(statsWithOfficial("credits-next", staleOfficial));
    await runPromise;

    // 若官方失败提交被后续积分提交覆盖，最后一次 shown 的 status 会变回 partial。
    expect(state.current?.officialUsage?.status).toBe("unavailable");
  });
});
