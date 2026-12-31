//! WorkBuddy 模型字段的未知哨兵值（`auto` / `undefined` / `null`）不得入账或覆盖已知模型。

use super::{scan_text, AuthMarker, LogFormat};

const SESSION: &str = "b3df1149-8a3f-4d73-b7a4-c71c46e15762";
const REQ_ONE: &str = "34fccb8a1ed74da39dea5481eba85b46";
const REQ_TWO: &str = "4d83788eb9de41d08424eb2b64c08bd3";

fn quota_with_pair(request: &str) -> String {
    format!(
        "[9/17/2026, 10:00:10 AM.000] [Error] 429 您的使用量已超出频率限制，将在 2026-09-17 17:59:27 UTC+8 重置 ({request}/{SESSION})"
    )
}

#[test]
fn workbuddy_unknown_model_sentinels_are_not_recorded_from_request_lines() {
    for sentinel in ["auto", "undefined", "null"] {
        let text = format!(
            "[9/17/2026, 10:00:00 AM.000] [ModelProvider] Sending request: agent=cli, model={sentinel}, requestId={REQ_ONE}, stream=true\n{}",
            quota_with_pair(REQ_ONE)
        );
        let events = scan_text(&text, LogFormat::WorkBuddy, AuthMarker::None);
        assert_eq!(events.len(), 1, "sentinel={sentinel}");
        assert_eq!(
            events[0].model, None,
            "request 行 model={sentinel} 是未知哨兵，不得显示成模型名"
        );
    }
}

#[test]
fn workbuddy_unknown_resolved_model_does_not_overwrite_known_session_model() {
    for sentinel in ["auto", "undefined", "null"] {
        let text = [
            format!(
                "[9/17/2026, 10:00:00 AM.000] [ModelConfig] sessionId={SESSION}, resolved model=hy4-preview-f"
            ),
            format!(
                "[9/17/2026, 10:00:05 AM.000] [ModelConfig] sessionId={SESSION}, resolved model={sentinel}"
            ),
            quota_with_pair(REQ_TWO),
        ]
        .join("\n");
        let events = scan_text(&text, LogFormat::WorkBuddy, AuthMarker::None);
        assert_eq!(events.len(), 1, "sentinel={sentinel}");
        assert_eq!(
            events[0].model.as_deref(),
            Some("hy4-preview-f"),
            "resolved model={sentinel} 不得覆盖会话此前已知的模型"
        );
    }
}
