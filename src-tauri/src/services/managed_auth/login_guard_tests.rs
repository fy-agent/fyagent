use super::*;

fn reauthentication() -> StartManagedAuthLoginRequest {
    StartManagedAuthLoginRequest {
        provider: ManagedAuthProvider::Openai,
        method: ManagedAuthLoginMethod::BrowserLoopback,
        purpose: ManagedAuthLoginPurpose::Reauthenticate,
        consumer: Some(ManagedAuthConsumer::FyagentProxy),
        account_id: Some(format!("ma1:{}", "a".repeat(32))),
    }
}

#[test]
fn failed_reauthentication_retains_original_account_in_all_terminal_replies() {
    for stage in [
        ManagedAuthLoginStage::Failed,
        ManagedAuthLoginStage::Expired,
        ManagedAuthLoginStage::Cancelled,
    ] {
        let (service, _dir) = service();
        let request = reauthentication();
        let (session, handle) = service
            .login_sessions
            .create(
                &request,
                request.method,
                ManagedAuthLoginStage::AwaitingUser,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let terminal = service
            .login_sessions
            .finish(
                &session.session_id,
                handle.generation,
                stage,
                Some(ManagedAuthReasonCode::LoginFailed),
                None,
                None,
            )
            .unwrap();
        assert_eq!(terminal.account_id, request.account_id);
        assert!(terminal.terminal);
        assert!(!terminal.can_cancel);
    }
}

#[test]
fn saving_grant_cannot_be_reported_cancelled_or_switched() {
    for stage in [
        ManagedAuthLoginStage::SavingAccount,
        ManagedAuthLoginStage::Verifying,
    ] {
        let (service, _dir) = service();
        let request = reauthentication();
        let (snapshot, _) = service
            .login_sessions
            .create(&request, request.method, stage, None, None, None, None)
            .unwrap();
        assert!(!snapshot.can_cancel);
        assert!(!snapshot.can_switch_to_device_code);
        let cancelled = service.cancel_login(&snapshot.session_id).unwrap();
        assert_eq!(cancelled.stage, stage);
        assert!(service
            .login_sessions
            .bump_generation(&snapshot.session_id)
            .is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reauthentication_of_another_identity_never_persists_the_returned_grant() {
    let (service, _dir) = service();
    let request = reauthentication();
    let (_, handle) = service
        .login_sessions
        .create(
            &request,
            request.method,
            ManagedAuthLoginStage::ExchangingCode,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let grant = serde_json::from_value(token_json()).unwrap();
    let worker=service.clone();
    let id=handle.session_id.clone();
    let task=tokio::spawn(async move {worker.save_grant(&request,&handle,grant).await});
    let review=loop {
        if let Some(review)=service.get_login_session(&id).unwrap().review {break review;}
        assert!(!task.is_finished());
        tokio::task::yield_now().await;
    };
    assert!(!review.matches_expected);
    assert!(service.confirm_login(&id,&review.confirmation_id).is_err());
    service.cancel_login(&id).unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
}

#[test]
fn issuing_a_grant_does_not_use_organization_order_to_identify_members() {
    let identity = |member: &str, workspace: &str, orgs: [&str; 2]| {
        let payload = serde_json::json!({"chatgpt_account_id": workspace,"sub": member,
            "email":"masked@example.com","organizations":[{"id":orgs[0]},{"id":orgs[1]}]});
        let token = jwt(&payload.to_string());
        let grant = serde_json::from_value(serde_json::json!({
            "access_token": token, "id_token":token, "refresh_token":"synthetic"
        }))
        .unwrap();
        let identity = extract_identity(&grant).unwrap();
        super::super::super::core::stable_identity_id(
            ManagedAuthProvider::Openai,
            &identity.subject,
            &identity.tenant,
        )
    };
    let one = identity("user-1", "team-a", ["org-a", "org-b"]);
    assert_eq!(one, identity("user-1", "team-a", ["org-b", "org-a"]));
    assert_ne!(one, identity("user-2", "team-a", ["org-a", "org-b"]));
    assert_ne!(one, identity("user-1", "team-b", ["org-a", "org-b"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_browser_grant_waits_for_explicit_confirmation_before_saving() {
    let (service, _dir) = service();
    let request = StartManagedAuthLoginRequest {
        purpose: ManagedAuthLoginPurpose::SaveOnly,
        consumer: None,
        account_id: None,
        ..reauthentication()
    };
    let (snapshot, handle) = service
        .login_sessions
        .create(
            &request,
            request.method,
            ManagedAuthLoginStage::ExchangingCode,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let worker = service.clone();
    let login = tokio::spawn(async move {
        let grant = serde_json::from_value(token_json()).unwrap();
        worker.save_grant(&request, &handle, grant).await
    });
    let current = loop {
        let current = service.get_login_session(&snapshot.session_id).unwrap();
        if current.stage != ManagedAuthLoginStage::ExchangingCode || login.is_finished() {
            break current;
        }
        tokio::task::yield_now().await;
    };
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
    assert_eq!(
        serde_json::to_value(&current).unwrap()["stage"],
        "awaiting_confirmation"
    );
    let cancelled = service.cancel_login(&snapshot.session_id).unwrap();
    assert_eq!(cancelled.stage, ManagedAuthLoginStage::Cancelled);
    let _ = tokio::time::timeout(Duration::from_secs(1), login)
        .await
        .unwrap()
        .unwrap();
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn confirmation_is_one_use_and_expiry_blocks_a_late_click() {
    for expired in [false,true] {
        let (service,_dir)=service();
        let request=StartManagedAuthLoginRequest{purpose:ManagedAuthLoginPurpose::SaveOnly,consumer:None,
            account_id:None,..reauthentication()};
        let (snapshot, handle)=service.login_sessions.create(&request,request.method,
            ManagedAuthLoginStage::ExchangingCode,None,None,None,None).unwrap();
        let id=snapshot.session_id;
        let worker=service.clone();
        let task=tokio::spawn(async move {
            worker.save_grant(&request,&handle,serde_json::from_value(token_json()).unwrap()).await
        });
        let review=loop {
            if let Some(r)=service.get_login_session(&id).unwrap().review {break r;}
            assert!(!task.is_finished());
            tokio::task::yield_now().await;
        };
        assert!(review.verified_member && review.matches_expected && !review.replaces_existing);
        assert_eq!(review.member_label,"p•••@example.com");
        assert!(service.confirm_login(&id,&uuid::Uuid::new_v4().to_string()).is_err());
        if expired {
            service.login_sessions.lock().get_mut(&id).unwrap().pending.as_mut().unwrap().deadline=std::time::Instant::now();
        }
        let result=service.confirm_login(&id,&review.confirmation_id);
        assert_eq!(result.is_ok(),!expired);
        assert!(service.confirm_login(&id,&review.confirmation_id).is_err());
        assert_eq!(task.await.unwrap().is_ok(),!expired);
        assert_eq!(service.repository.list_all_credentials().unwrap().len(),usize::from(!expired));
    }
}
