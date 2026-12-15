//! Per-grant cookie jar for application sessions. Browser cookies belong to a
//! hostname, not a port. No guest cookie may be set on the console hostname.
use super::*;
use axum::http::{HeaderMap, HeaderValue};
struct Item {
    name: String,
    path: String,
    pair: Zeroizing<String>,
    end: DateTime<Utc>,
}
#[derive(Default)]
pub(super) struct Cookies(Mutex<Vec<Item>>);
impl Cookies {
    pub(super) fn receive(&self, path: &str, headers: &HeaderMap, limit: DateTime<Utc>) {
        let Ok(mut all) = self.0.lock() else { return };
        let now = Utc::now();
        all.retain(|v| v.end > now);
        for h in headers.get_all(header::SET_COOKIE).iter().take(32) {
            if h.as_bytes().len() > 4096 {
                continue;
            }
            let Ok(raw) = h.to_str() else { continue };
            let mut parts = raw.split(';').map(str::trim);
            let Some(pair) = parts.next() else { continue };
            let Some((name, _)) = pair.split_once('=') else {
                continue;
            };
            if name.is_empty() || name.bytes().any(|v| v.is_ascii_whitespace()) {
                continue;
            }
            let mut scope = path
                .rsplit_once('/')
                .map(|v| v.0)
                .filter(|v| !v.is_empty())
                .unwrap_or("/");
            let mut end = limit;
            let mut age = None;
            let mut valid = true;
            for part in parts {
                let Some((key, value)) = part.split_once('=') else {
                    continue;
                };
                match key.trim().to_ascii_lowercase().as_str() {
                    "path" if value.starts_with('/') => scope = value,
                    "domain"
                        if !value
                            .trim_start_matches('.')
                            .eq_ignore_ascii_case("localhost") =>
                    {
                        valid = false
                    }
                    "max-age" => age = value.parse::<i64>().ok(),
                    "expires" => {
                        if let Ok(date) = DateTime::parse_from_rfc2822(value) {
                            end = date.to_utc().min(limit)
                        }
                    }
                    _ => {}
                }
            }
            if !valid {
                continue;
            }
            if let Some(age) = age {
                end = limit.min(now + chrono::Duration::seconds(age.clamp(0, 600)))
            }
            all.retain(|v| v.name != name || v.path != scope);
            if end > now
                && all.len() < 32
                && all.iter().map(|v| v.pair.len() + 2).sum::<usize>() + pair.len() <= 8192
            {
                all.push(Item {
                    name: name.into(),
                    path: scope.into(),
                    pair: Zeroizing::new(pair.into()),
                    end,
                })
            }
        }
        all.sort_by_key(|v| std::cmp::Reverse(v.path.len()));
    }
    pub(super) fn send(&self, path: &str, headers: &mut HeaderMap) {
        headers.remove(header::COOKIE);
        let Ok(all) = self.0.lock() else { return };
        let now = Utc::now();
        let value = Zeroizing::new(
            all.iter()
                .filter(|v| {
                    v.end > now
                        && path.strip_prefix(&v.path).is_some_and(|rest| {
                            rest.is_empty() || rest.starts_with('/') || v.path.ends_with('/')
                        })
                })
                .map(|v| v.pair.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        );
        if !value.is_empty()
            && let Ok(mut h) = HeaderValue::from_str(&value)
        {
            h.set_sensitive(true);
            headers.insert(header::COOKIE, h);
        }
    }
}
#[test]
fn sessions_never_cross_grants_or_paths() {
    let a = Cookies::default();
    let b = Cookies::default();
    let limit = Utc::now() + chrono::Duration::seconds(300);
    let mut h = HeaderMap::new();
    h.insert(
        header::SET_COOKIE,
        "user=alice; Path=/private; HttpOnly".parse().unwrap(),
    );
    a.receive("/login", &h, limit);
    h.insert(header::COOKIE, "console=admin".parse().unwrap());
    a.send("/private/login", &mut h);
    assert_eq!(h[header::COOKIE], "user=alice");
    b.send("/private/login", &mut h);
    assert!(!h.contains_key(header::COOKIE));
    a.send("/private2", &mut h);
    assert!(!h.contains_key(header::COOKIE));
    h.insert(
        header::SET_COOKIE,
        "user=; Path=/private; Max-Age=0".parse().unwrap(),
    );
    a.receive("/logout", &h, limit);
    a.send("/private", &mut h);
    assert!(!h.contains_key(header::COOKIE));
}
