import { describe, expect, it } from "vitest";

import { classifyCreditFailure } from "./credit-failure";

/** 端口 / 超时毫秒数里碰巧含 401、429、50x 子串时，不能被误判成 HTTP 状态码。 */
describe("classifyCreditFailure：文本状态码误判防护", () => {
  it("URL 端口含 401（14013）的 reqwest 连接失败仍归 network 且可自动重试", () => {
    const info = classifyCreditFailure(
      "error sending request for url (http://127.0.0.1:14013/v1/user/usage)",
    );
    expect(info.kind).toBe("network");
    expect(info.retryable).toBe(true);
    expect(info.message).toBe("网络连接失败，正在自动重试");
  });

  it("URL 端口含 403（14030）的 reqwest 连接失败不误报需重新登录", () => {
    const info = classifyCreditFailure(
      "error sending request for url (http://127.0.0.1:14030/v1/user/usage)",
    );
    expect(info.kind).toBe("network");
    expect(info.retryable).toBe(true);
  });

  it("connect error 端口含 503（5030）时归 network 而非 server", () => {
    expect(classifyCreditFailure("connect error 127.0.0.1:5030: Connection refused").kind).toBe(
      "network",
    );
  });

  it("超时毫秒数含 500（1500ms）时归 network 而非 server", () => {
    expect(classifyCreditFailure("request timed out after 1500ms").kind).toBe("network");
  });

  it("真实状态码文本（前缀锚定 / 括号 / 裸码 / 英文词）仍按原档位识别", () => {
    expect(classifyCreditFailure("HTTP 401").kind).toBe("unauthorized");
    expect(classifyCreditFailure("请求失败 (403)").kind).toBe("unauthorized");
    expect(classifyCreditFailure("401 Unauthorized").kind).toBe("unauthorized");
    expect(classifyCreditFailure("status: 429").kind).toBe("rate_limited");
    expect(classifyCreditFailure("请求失败 (503)").kind).toBe("server");
    expect(classifyCreditFailure("502 Bad Gateway").kind).toBe("server");
    expect(classifyCreditFailure("401").kind).toBe("unauthorized");
    expect(classifyCreditFailure("Error 503").kind).toBe("server");
  });
});
