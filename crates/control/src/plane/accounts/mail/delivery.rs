//! Shared text templates and administrator-only delivery diagnostics.
//! Only the account flow supplies a real, single-use link.
use super::*;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Template {
    Test,
    Activate,
    Reset,
}

#[derive(Serialize)]
pub(super) struct Rendered {
    template: Template,
    subject: String,
    body: String,
}

impl Template {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Activate => "activate",
            Self::Reset => "reset",
        }
    }

    pub(super) fn render(self, base: &str, minutes: u16, code: Option<&str>) -> Rendered {
        let intent = match self {
            Self::Test => "发信测试",
            Self::Activate => "激活账号",
            Self::Reset => "重置密码",
        };
        let subject = format!("GoldenHoop | {intent}");
        let body = if matches!(self, Self::Test) {
            format!(
                "这是一封 GoldenHoop 测试邮件。\n\n如果你能看到这封邮件，说明此邮箱可以接收来自 GoldenHoop 的邮件。\n\n工作台地址：{base}\n\n本次测试不会创建账号或修改密码，无需回复。"
            )
        } else {
            let link = match code {
                Some(value) => format!("{base}#{}={value}", self.key()),
                None => "【一次性链接将在正式邮件中生成】".to_owned(),
            };
            format!(
                "请在 {minutes} 分钟内打开以下链接，按页面提示{intent}。\n\n{link}\n\n如果你没有发起这次请求，请忽略这封邮件。不要转发此链接。"
            )
        };
        Rendered {
            template: self,
            subject,
            body,
        }
    }

    fn sample(self, base: &str, minutes: u16) -> Rendered {
        let mut sample = self.render(base, minutes, None);
        if !matches!(self, Self::Test) {
            sample.subject.insert_str(0, "【测试】");
            sample
                .body
                .insert_str(0, "这是模板预览，不含有效链接，无需操作。\n\n");
        }
        sample
    }
}

pub(super) fn letter(cfg: &Settings, address: &str, rendered: Rendered) -> Result<Message> {
    Message::builder()
        .from(cfg.sender.parse().map_err(|_| invalid())?)
        .to(address.parse().map_err(|_| invalid())?)
        .subject(rendered.subject)
        .body(rendered.body)
        .map_err(|_| invalid())
}

// Never store the SMTP response: servers may echo credentials and addresses.
pub(super) fn smtp_error(err: lettre::transport::smtp::Error) -> Failure {
    let code = err.status().map(|status| status.to_string());
    let reason = if err.is_timeout() {
        "mail_timeout"
    } else if err.is_tls() {
        "mail_tls"
    } else if matches!(code.as_deref(), Some("530" | "534" | "535" | "538")) {
        "mail_auth"
    } else if err.is_transient() {
        "mail_temporary"
    } else if err.is_permanent() {
        "mail_rejected"
    } else {
        "mail_failed"
    };
    Failure(StatusCode::BAD_GATEWAY, reason)
}

pub(super) async fn record_mail(
    tx: &mut Tx<'_>,
    action: &str,
    address: &str,
    template: Option<Template>,
    reason: Option<&'static str>,
) -> Result<()> {
    records::record(tx,json!({"at":Utc::now(),"action":action,"email":address,"template":template,"reason":reason})).await
}

pub(super) async fn skipped(
    mut tx: Tx<'_>,
    template: Template,
    address: &str,
    reason: &'static str,
) -> Result<Value> {
    record_mail(
        &mut tx,
        "mail_skipped",
        address,
        Some(template),
        Some(reason),
    )
    .await?;
    tx.commit().await?;
    // Keep public responses indistinguishable for unknown and disabled users.
    Ok(json!({"accepted":true}))
}

impl Accounts {
    pub(in super::super) fn mail_previews(&self, cfg: &Settings) -> Value {
        json!([Template::Test, Template::Activate, Template::Reset].map(|kind| {
            json!({"preview":kind.render(&self.base,cfg.minutes,None),"sample":kind.sample(&self.base,cfg.minutes)})
        }))
    }

    pub(in super::super) async fn send_test_mail(&self, request: Sample) -> Result<Value> {
        let address = email(&request.email)?;
        let cfg = self.settings().await?;
        if cfg.revision != request.revision {
            return Err(Failure(StatusCode::CONFLICT, "settings_changed"));
        }
        cfg.permit(&address)?;
        if cfg.domain.is_empty() && address != cfg.sender {
            return Err(Failure(
                StatusCode::BAD_REQUEST,
                "test_recipient_restricted",
            ));
        }
        self.throttle("mail-test", "admin", 4).await?;
        let _slot = self
            .deliveries
            .clone()
            .try_acquire_owned()
            .map_err(|_| limited())?;
        let message = letter(
            &cfg,
            &address,
            request.template.sample(&self.base, cfg.minutes),
        )?;
        let result = self
            .mailer
            .deliver(&cfg, cfg.open(self)?, Some(message))
            .await;
        let action = if result.is_ok() {
            "test_sent"
        } else {
            "test_failed"
        };
        // Never imply that retrying is safe if the relay accepted the letter
        // but the subsequent audit write failed.
        let logged = async {
            let mut tx = self.write().await?;
            record_mail(
                &mut tx,
                action,
                &address,
                Some(request.template),
                result.as_ref().err().map(|e| e.1),
            )
            .await?;
            tx.commit().await?;
            Ok::<(), Failure>(())
        }
        .await
        .is_ok();
        result?;
        Ok(json!({"submitted":true,"logged":logged}))
    }
}
