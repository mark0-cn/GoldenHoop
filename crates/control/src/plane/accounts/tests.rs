use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::atomic::{AtomicBool, Ordering};

const EMAIL: &str = "reader@example.org";
const PASS: &str = "unique test passphrase 243";
const NEXT: &str = "a different test passphrase";
#[derive(Default)]
struct Mailbox {
    latest: Mutex<Option<String>>,
    offline: AtomicBool,
}
#[async_trait::async_trait]
impl mail::Mailer for Mailbox {
    async fn deliver(
        &self,
        _: &mail::Settings,
        secret: Zeroizing<String>,
        letter: Option<lettre::Message>,
    ) -> Result<()> {
        assert!(secret.as_str() == "test mail credential");
        if self.offline.load(Ordering::Relaxed) {
            return Err(unavailable());
        }
        if let Some(m) = letter {
            let raw = String::from_utf8(m.formatted()).unwrap();
            let (head, text) = raw.split_once("\r\n\r\n").unwrap();
            let text = if head.to_ascii_lowercase().contains("encoding: base64") {
                String::from_utf8(
                    STANDARD
                        .decode(text.split_whitespace().collect::<String>())
                        .unwrap(),
                )
                .unwrap()
            } else {
                text.replace("=\r\n", "").replace("=3D", "=")
            };
            assert!(!text.contains(PASS));
            let link = text
                .split_whitespace()
                .find(|v| v.starts_with("https://192.168.88.2/console/#"))
                .unwrap_or(&text)
                .to_string();
            *self.latest.lock().await = Some(link);
        }
        Ok(())
    }
}
impl Mailbox {
    async fn code(&self, purpose: &str) -> String {
        for _ in 0..100 {
            if let Some(msg) = self.latest.lock().await.take() {
                return msg
                    .split_once(&format!("#{purpose}="))
                    .unwrap()
                    .1
                    .to_owned();
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("mail delivery did not finish")
    }
}

async fn service() -> (tempfile::TempDir, Arc<Accounts>, Arc<Mailbox>) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("metadata.db");
    let store = Store::open(&file).await.unwrap();
    let path = reqwest::Url::from_file_path(file).unwrap();
    let db = sqlx::any::AnyPoolOptions::new()
        .max_connections(1)
        .connect(&path.as_str().replacen("file:", "sqlite:", 1))
        .await
        .unwrap();
    sqlx::query("CREATE TABLE workspaces(id TEXT,owner TEXT,sandbox TEXT)")
        .execute(&db)
        .await
        .unwrap();
    let mailer = Arc::new(Mailbox::default());
    let service = Arc::new(Accounts {
        installation: store.installation_id(),
        db,
        store,
        vault: Some(VaultKey::from_bytes([42; 32])),
        admin: BearerAuth::new(&nonce()).unwrap(),
        base: "https://192.168.88.2/console/".into(),
        hashes: Arc::new(Semaphore::new(2)),
        deliveries: Arc::new(Semaphore::new(4)),
        attempts: Default::default(),
        mailer: mailer.clone(),
    });
    (tmp, service, mailer)
}

fn policy() -> Value {
    json!({"domain":"example.org","host":"smtp.example.org","sender":"service@example.org",
        "port":465,"username":"","password":"test mail credential","registration":true,"revision":0,"minutes":15})
}
fn credentials(password: &str, change: Option<&str>) -> Login {
    Login {
        email: EMAIL.into(),
        password: password.into(),
        new_password: change.map(String::from),
    }
}

#[tokio::test]
async fn disabled_registration_and_scoped_browser_sessions() {
    let (_dir, a, _) = service().await;
    assert_eq!(a.settings().await.unwrap().public()["registration"], false);
    assert!(
        a.clone()
            .send_link(
                "forgot",
                &serde_json::to_vec(&json!({"email":EMAIL})).unwrap()
            )
            .await
            .is_err()
    );
    let settings = json!({"registration":false,"domain":"example.org","host":"smtp.example.org",
        "username":"","port":465,"sender":"","revision":0,"minutes":15});
    a.save_settings(serde_json::from_value(settings).unwrap())
        .await
        .unwrap();
    for bad in [
        "reader@sub.example.org",
        "other@example.org.evil",
        "x@example.org\r\nBcc: bad@host.org",
    ] {
        assert!(
            a.create(Address {
                email: bad.to_owned()
            })
            .await
            .is_err()
        );
    }
    let r = a
        .create(Address {
            email: EMAIL.to_ascii_uppercase(),
        })
        .await
        .unwrap();
    let id: Uuid = serde_json::from_value(r["user"]["id"].clone()).unwrap();
    let temp = r["temporary_password"].as_str().unwrap();
    assert_eq!(r["user"]["role"], "viewer");
    let first = a.login(credentials(temp, None)).await.unwrap();
    assert_eq!(first, json!({"requires_password_change":true}));
    let session = a.login(credentials(temp, Some(PASS))).await.unwrap();
    let raw = session["session"].as_str().unwrap();
    assert!(a.login(credentials(temp, None)).await.is_err());
    let key = a.store.authenticate_api_key(raw).await.unwrap();
    assert_eq!(key.permissions, [KeyPermission::Read].into());
    assert_eq!(key.resources, KeyResources::Sandboxes(Default::default()));
    assert_eq!(records::owner(&a.db, key.id).await.unwrap(), id);
    assert!(a.store.access_keys().await.unwrap().is_empty());
    let mine = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (actor, box_id) in [(id, mine), (Uuid::new_v4(), other)] {
        sqlx::query("INSERT INTO workspaces VALUES($1,$2,$3)")
            .bind(Uuid::new_v4().to_string())
            .bind(actor.to_string())
            .bind(box_id.to_string())
            .execute(&a.db)
            .await
            .unwrap();
    }
    let scope = a.store.authenticate_api_key(raw).await.unwrap().resources;
    assert!(scope.permits(mine));
    assert!(!scope.permits(other));
    a.update(Update {
        id,
        role: Role::Developer,
        enabled: true,
        network_limit: None,
    })
    .await
    .unwrap();
    assert!(a.store.authenticate_api_key(raw).await.is_err());
    let again = a.login(credentials(PASS, None)).await.unwrap();
    let fresh = again["session"].as_str().unwrap();
    let key = a.store.authenticate_api_key(fresh).await.unwrap();
    assert!(key.permissions.contains(&KeyPermission::Execute));
    assert!(key.resources.permits(mine));
    assert!(!key.resources.permits(other));
    a.update(Update {
        id,
        role: Role::Developer,
        enabled: false,
        network_limit: None,
    })
    .await
    .unwrap();
    assert!(a.store.authenticate_api_key(fresh).await.is_err());
    assert!(a.login(credentials(PASS, None)).await.is_err());
    assert!(!a.dashboard().await.unwrap().to_string().contains(temp));
}

#[tokio::test]
async fn activation_and_password_recovery_are_purpose_bound_and_single_use() {
    let (_dir, a, mail) = service().await;
    let data = serde_json::to_vec(&json!({"email":EMAIL,"password":PASS})).unwrap();
    let view = a
        .save_settings(serde_json::from_value(policy()).unwrap())
        .await
        .unwrap();
    assert!(!view.to_string().contains("test mail credential"));
    let raw: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='browser-settings-v1'")
        .fetch_one(&a.db)
        .await
        .unwrap();
    assert!(!raw.contains("test mail credential"));
    let mut changed = policy();
    changed["revision"] = json!(1);
    changed["password"] = json!("");
    changed["host"] = json!("new.example.org");
    assert!(
        a.save_settings(serde_json::from_value(changed).unwrap())
            .await
            .is_err()
    );
    a.clone().send_link("register", &data).await.unwrap();
    let code = mail.code("activate").await;
    assert!(a.login(credentials(PASS, None)).await.is_err());
    assert!(
        a.consume(
            "reset",
            Proof {
                code: code.clone(),
                password: Some(NEXT.into())
            }
        )
        .await
        .is_err()
    );
    let address = serde_json::to_vec(&json!({"email":EMAIL})).unwrap();
    a.clone().send_link("resend", &address).await.unwrap();
    let new = mail.code("activate").await;
    assert!(
        a.consume(
            "activate",
            Proof {
                code,
                password: None
            }
        )
        .await
        .is_err()
    );
    a.consume(
        "activate",
        Proof {
            code: new.clone(),
            password: None,
        },
    )
    .await
    .unwrap();
    assert!(
        a.consume(
            "activate",
            Proof {
                code: new,
                password: None
            }
        )
        .await
        .is_err()
    );
    mail.offline.store(true, Ordering::Relaxed);
    assert!(a.test_relay().await.is_err());
    let first = a.login(credentials(PASS, None)).await.unwrap();
    let raw = first["session"].as_str().unwrap();
    mail.offline.store(false, Ordering::Relaxed);
    a.clone().send_link("forgot", &address).await.unwrap();
    let code = mail.code("reset").await;
    assert!(a.store.authenticate_api_key(raw).await.is_ok());
    a.consume(
        "reset",
        Proof {
            code: code.clone(),
            password: Some(NEXT.into()),
        },
    )
    .await
    .unwrap();
    assert!(
        a.consume(
            "reset",
            Proof {
                code,
                password: Some(PASS.into())
            }
        )
        .await
        .is_err()
    );
    assert!(a.store.authenticate_api_key(raw).await.is_err());
    assert!(a.login(credentials(PASS, None)).await.is_err());
    let next = a.login(credentials(NEXT, None)).await.unwrap();
    let mut h = HeaderMap::new();
    let bearer = next["session"].as_str().unwrap();
    h.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {bearer}")).unwrap(),
    );
    assert!(a.current(&h).await.is_ok());
    a.logout(&h).await.unwrap();
    assert!(a.store.authenticate_api_key(bearer).await.is_err());
    let view = a.dashboard().await.unwrap().to_string();
    for v in [
        PASS,
        NEXT,
        bearer,
        "test mail credential",
        "$argon2id",
        "temporary_password",
    ] {
        assert!(!view.contains(v))
    }
}

#[tokio::test]
async fn reload_needs_both_shares_and_never_extends_or_recreates_a_session() {
    let (_dir, a, _) = service().await;
    a.save_settings(serde_json::from_value(policy()).unwrap())
        .await
        .unwrap();
    let account = a
        .create(Address {
            email: EMAIL.into(),
        })
        .await
        .unwrap();
    let temp = account["temporary_password"].as_str().unwrap();
    let id: Uuid = serde_json::from_value(account["user"]["id"].clone()).unwrap();
    a.update(Update {
        id,
        role: Role::Developer,
        enabled: true,
        network_limit: None,
    })
    .await
    .unwrap();
    assert_eq!(
        browser_web(&mut a.db.acquire().await.unwrap(), id)
            .await
            .unwrap(),
        Network::Public
    );
    let api = a.clone().router();
    let submit = |op: &str, body: Value| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/console/auth/{op}"))
            .header("x-goldenhoop-console", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-goldenhoop-resume", "1")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let read = |res: Response| async move {
        serde_json::from_slice::<Value>(&axum::body::to_bytes(res.into_body(), 8192).await.unwrap())
            .unwrap()
    };
    let response = api
        .clone()
        .oneshot(submit(
            "login",
            json!({"email":EMAIL,"password":temp,"new_password":PASS}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        cookie.contains("Path=/console/auth/restore;")
            && cookie.ends_with("Secure; HttpOnly; SameSite=Strict")
    );
    let device = HeaderValue::from_str(cookie.split(';').next().unwrap()).unwrap();
    let login = read(response).await;
    let bearer = login["session"].as_str().unwrap();
    let proof = login["resume"].clone();
    assert!(!cookie.contains(bearer) && !proof.to_string().contains(bearer));
    let restore = || {
        let mut req = submit("restore", proof.clone());
        req.headers_mut().insert(header::COOKIE, device.clone());
        req
    };
    for _ in 0..2 {
        let r = api.clone().oneshot(restore()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert!(!r.headers().contains_key(header::SET_COOKIE));
        let reply = read(r).await;
        for k in ["session", "user", "expires_at"] {
            assert_eq!(reply[k], login[k])
        }
    }
    let mut wrong = proof.clone();
    wrong["tab"] = json!(nonce());
    let mut invalid = submit("restore", wrong);
    invalid.headers_mut().insert(header::COOKIE, device.clone());
    let mut dup = restore();
    dup.headers_mut().append(header::COOKIE, device.clone());
    let mut foreign = restore();
    foreign
        .headers_mut()
        .insert("sec-fetch-site", HeaderValue::from_static("same-site"));
    for req in [submit("restore", proof.clone()), invalid, dup, foreign] {
        assert!(matches!(
            api.clone().oneshot(req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED | FORBIDDEN
        ));
    }
    let mut logout = submit("logout", json!({}));
    logout.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {bearer}").parse().unwrap(),
    );
    let out = api.clone().oneshot(logout).await.unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    assert!(
        out.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0;")
    );
    assert_eq!(
        api.clone().oneshot(restore()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let old = a.login(credentials(PASS, None)).await.unwrap();
    a.update(Update {
        id,
        role: Role::Developer,
        enabled: true,
        network_limit: Some(Network::Allowlist),
    })
    .await
    .unwrap();
    assert!(
        a.store
            .authenticate_api_key(old["session"].as_str().unwrap())
            .await
            .is_err()
    );
    let limit = browser_web(&mut a.db.acquire().await.unwrap(), id)
        .await
        .unwrap();
    assert!(permits(limit, Network::Allowlist) && !permits(limit, Network::Public));
    assert!(!permits(Network::Offline, Network::Allowlist));
    assert!(permits(Network::Public, Network::Allowlist));
}

#[tokio::test]
async fn untrusted_requests_cannot_manage_accounts_or_consume_links_by_get() {
    let (_dir, a, _) = service().await;
    let api = a.router();
    for (method, op) in [
        (Method::GET, "admin"),
        (Method::GET, "activate"),
        (Method::POST, "settings"),
        (Method::GET, "send-test"),
        (Method::POST, "send-test"),
        (Method::POST, "create"),
        (Method::POST, "login"),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(format!("/console/auth/{op}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let res = api.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    }
}

fn sample_request(address: &str, template: &str, revision: u64) -> mail::Sample {
    serde_json::from_value(json!({"email":address,"template":template,"revision":revision}))
        .unwrap()
}

#[tokio::test]
async fn admin_test_mail_works_without_signup_or_any_account() {
    let (_dir, mut a, mail) = service().await;
    let token = nonce();
    Arc::get_mut(&mut a).unwrap().admin = BearerAuth::new(&token).unwrap();
    let mut cfg = policy();
    cfg["registration"] = json!(false);
    a.save_settings(serde_json::from_value(cfg).unwrap())
        .await
        .unwrap();
    let routes = a.clone().router();
    let send = |credential: &str, template: &str| {
        Request::builder()
            .method(Method::POST)
            .uri("/console/auth/send-test")
            .header(header::AUTHORIZATION, format!("Bearer {credential}"))
            .header("x-goldenhoop-console", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"email":EMAIL,"template":template,"revision":1}).to_string(),
            ))
            .unwrap()
    };
    assert_eq!(
        routes
            .clone()
            .oneshot(send(&nonce(), "test"))
            .await
            .unwrap()
            .status(),
        FORBIDDEN
    );
    assert_eq!(
        routes
            .clone()
            .oneshot(send(&token, "other"))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(
        a.send_test_mail(sample_request("test@sub.example.org", "test", 1))
            .await
            .is_err()
    );
    assert!(
        a.send_test_mail(sample_request(EMAIL, "test", 0))
            .await
            .is_err()
    );
    assert!(mail.latest.lock().await.is_none());
    assert!(
        !a.settings()
            .await
            .unwrap()
            .public()
            .to_string()
            .contains("templates")
    );
    let view = a.dashboard().await.unwrap();
    for (pos, kind) in ["test", "activate", "reset"].into_iter().enumerate() {
        let response = routes.clone().oneshot(send(&token, kind)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let sent = mail.latest.lock().await.take().unwrap();
        let sample = &view["templates"][pos]["sample"];
        assert_eq!(sample["template"], kind);
        assert!(!sent.contains("#activate=") && !sent.contains("#reset="));
        assert_eq!(
            sent.replace("\r\n", "\n").trim(),
            sample["body"].as_str().unwrap()
        );
        assert!(!sent.contains("test mail credential"));
        if kind != "test" {
            assert!(sample["subject"].as_str().unwrap().starts_with("【测试】"));
        }
    }
    assert!(a.account(EMAIL).await.unwrap().is_none());
    let link_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM meta WHERE key LIKE 'browser-link%'")
            .fetch_one(&a.db)
            .await
            .unwrap();
    assert_eq!(link_count, 0);
    assert_eq!(
        a.dashboard().await.unwrap()["events"][0]["action"],
        "test_sent"
    );
    mail.offline.store(true, Ordering::Relaxed);
    assert!(
        a.send_test_mail(sample_request(EMAIL, "test", 1))
            .await
            .is_err()
    );
    let log = a.dashboard().await.unwrap();
    assert_eq!(log["events"][0]["action"], "test_failed");
    assert_eq!(log["events"][0]["reason"], "login_unavailable");
    assert!(!log.to_string().contains("test mail credential"));
    assert_eq!(
        a.send_test_mail(sample_request(EMAIL, "test", 1))
            .await
            .unwrap_err()
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn skipped_delivery_reasons_are_visible_only_to_admins() {
    let (_dir, a, mail) = service().await;
    a.save_settings(serde_json::from_value(policy()).unwrap())
        .await
        .unwrap();
    let data = serde_json::to_vec(&json!({"email":EMAIL})).unwrap();
    let accepted = json!({"accepted":true});
    assert_eq!(
        a.clone().send_link("forgot", &data).await.unwrap(),
        accepted
    );
    assert_eq!(
        a.dashboard().await.unwrap()["events"][0]["reason"],
        "account_missing"
    );
    let mut account = Account::new(EMAIL.into(), nonce());
    let mut tx = a.write().await.unwrap();
    records::insert(&mut tx, &account).await.unwrap();
    tx.commit().await.unwrap();
    for (active, enabled, action, reason) in [
        (false, true, "forgot", "not_activated"),
        (true, true, "resend", "already_activated"),
        (true, false, "forgot", "account_disabled"),
    ] {
        a.attempts.lock().await.clear();
        account.activated = active;
        account.enabled = enabled;
        let mut tx = a.write().await.unwrap();
        records::put(&mut tx, &records::user(account.id), &account)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(a.clone().send_link(action, &data).await.unwrap(), accepted);
        let entry = &a.dashboard().await.unwrap()["events"][0];
        assert_eq!(entry["action"], "mail_skipped");
        assert_eq!(entry["reason"], reason);
        assert_eq!(entry["email"], EMAIL);
    }
    assert!(mail.latest.lock().await.is_none());
}
