    // 国际版签到：含「已过期」文案的 401/403 是令牌失效（鉴权失败），不是「活动已过期」业务码，
    // 不能跳过刷新重试，也不能归类为 `inactive`（未开启签到活动）。

    #[test]
    fn ai_auth_expired_wording_does_not_skip_refresh_retry() {
        for resp in [
            json!({"code": 401, "msg": "token 已过期"}),
            json!({"code": 401, "message": "登录已过期，请重新登录"}),
            json!({"code": 403, "msg": "访问令牌已过期"}),
            json!({"code": 10002, "msg": "登录已过期", "httpStatus": 401}),
            json!({"code": 10002, "msg": "登录已过期", "failureKind": "login_expired"}),
        ] {
            assert!(
                !skips_refresh_before_retry(WbVariant::Ai, &resp),
                "鉴权失败必须继续走刷新/重读重试，不得按活动未开启短路: {resp}"
            );
        }

        // 业务「活动未开启 / 已过期」码仍然短路，不白刷 token（既有 P1-1 契约不变）。
        for resp in [
            json!({"code": 10011, "msg": "签到活动已过期"}),
            json!({"code": 1, "msg": "签到未开放"}),
        ] {
            assert!(
                skips_refresh_before_retry(WbVariant::Ai, &resp),
                "活动未开启业务码仍应短路: {resp}"
            );
        }
        assert!(!skips_refresh_before_retry(
            WbVariant::Cn,
            &json!({"code": 10011, "msg": "签到活动已过期"})
        ));
    }

    /// 领取接口返回 401「登录已过期」时归为可重试/报错（`error`），而不是「活动未开启」`inactive`。
    /// 账号不带 refresh_token，确保测试只打本地 stub，绝不触发任何外部刷新请求。
    #[tokio::test]
    async fn ai_perform_checkin_401_expired_message_is_error_not_inactive() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sb = SandboxHome::new();
        let account = json!({
            "id": "acc-ai-401-exp", "uid": "uid-ai-401-exp", "variant": "ai",
            "access_token": "AT-AI-OLD",
        });
        let (ep, log, srv) = spawn_checkin_stub(|_, _, _| {
            (401, json!({"code": 401, "msg": "登录已过期，请重新登录"}))
        })
        .await;
        *crate::modules::locks::recover(&CHECKIN_ENDPOINT_OVERRIDE) =
            Some(("acc-ai-401-exp".into(), ep));

        let result = perform_checkin(&account).await;
        srv.abort();

        assert_eq!(result["ok"], false, "{result}");
        assert!(
            result.get("inactive").is_none(),
            "401 登录已过期不是活动未开启，不能归类 inactive: {result}"
        );
        assert!(
            result["error"]
                .as_str()
                .is_some_and(|text| text.contains("登录已过期")),
            "鉴权失败应保留 error 文案: {result}"
        );
        let calls = crate::modules::locks::recover(&log).clone();
        assert_eq!(calls.len(), 1, "无 refresh_token 时不应额外重试请求: {calls:?}");
    }
