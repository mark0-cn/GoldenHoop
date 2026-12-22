//! Restore the original account session without persisting a bearer. One
//! random share is tab-scoped, the other HTTP-only and scoped to this route.
//! Neither can authenticate alone. Keep the original expiry and revocation.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    id: Uuid,
    tab: String,
}

fn name(id: Uuid) -> String {
    format!("__Secure-gh-tab-{}", id.simple())
}

fn cookie(id: Uuid, value: &str, seconds: i64) -> Result<HeaderValue> {
    let mut v=HeaderValue::from_str(&format!("{}={value}; Path=/console/auth/restore; Max-Age={seconds}; Secure; HttpOnly; SameSite=Strict",name(id))).map_err(|_|unavailable())?;
    v.set_sensitive(true);
    Ok(v)
}

pub(super) fn clear(headers: &HeaderMap) -> Result<Option<HeaderValue>> {
    let id = keys::bearer(headers)
        .and_then(|s| s.strip_prefix("ghs_"))
        .and_then(|s| s.split_once('.'))
        .and_then(|v| Uuid::parse_str(v.0).ok());
    id.map(|id| cookie(id, "", 0)).transpose()
}

fn secret(installation: Uuid, id: Uuid, tab: &str, device: &str) -> String {
    fingerprint(&format!(
        "goldenhoop-browser-v1:{installation}:{id}:{tab}:{device}"
    ))
}

fn valid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Accounts {
    pub(super) async fn login_for_tab(
        &self,
        input: Login,
        set: &mut Option<HeaderValue>,
    ) -> Result<Value> {
        let id = Uuid::new_v4();
        let tab = nonce();
        let device = nonce();
        let mut reply = self
            .issue_session(input, id, secret(self.installation, id, &tab, &device))
            .await?;
        if reply.get("session").is_some() {
            let until: DateTime<Utc> =
                serde_json::from_value(reply["expires_at"].clone()).map_err(|_| unavailable())?;
            *set = Some(cookie(
                id,
                &device,
                (until - Utc::now()).num_seconds().max(1),
            )?);
            reply["resume"] = json!({"id":id,"tab":tab});
        }
        Ok(reply)
    }

    pub(super) async fn restore(&self, headers: &HeaderMap, proof: Proof) -> Result<Value> {
        if headers.contains_key(header::AUTHORIZATION)
            || headers
                .get_all("sec-fetch-site")
                .iter()
                .any(|v| v != "same-origin")
            || !valid(&proof.tab)
        {
            return Err(denied());
        }
        let expected = name(proof.id);
        let mut device = None;
        for field in headers.get_all(header::COOKIE) {
            for pair in field.to_str().map_err(|_| denied())?.split(';') {
                if let Some((key, v)) = pair.trim().split_once('=')
                    && key == expected
                    && (!valid(v) || device.replace(v).is_some())
                {
                    return Err(denied());
                }
            }
        }
        let hash = secret(
            self.installation,
            proof.id,
            &proof.tab,
            device.ok_or_else(unauthenticated)?,
        );
        let raw = Zeroizing::new(format!("ghs_{}.{hash}", proof.id.simple()));
        let key = self
            .store
            .authenticate_api_key(&raw)
            .await
            .map_err(|_| unauthenticated())?;
        if key.id != proof.id || key.expires_at <= Utc::now() || key.revoked_at.is_some() {
            return Err(unauthenticated());
        }
        let user = self.session_owner(&key).await?;
        Ok(json!({"session":raw.as_str(),"expires_at":key.expires_at,"user":user.view()}))
    }
}
