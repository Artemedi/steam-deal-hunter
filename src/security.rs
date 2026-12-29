//! Localhost anti-CSRF / DNS-rebinding middleware and SSRF-guarded HTTP fetcher.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use reqwest::redirect::Policy;
use serde_json::json;
use url::Url;

use crate::logging::{log_msg, LogLevel};

/// Maximum response body size accepted by [`safe_fetch_url`] (2.5 MB).
pub const MAX_FETCH_BYTES: usize = 2_500_000;
/// Maximum HTTP redirect hops followed manually with per-hop SSRF checks.
pub const MAX_REDIRECTS: usize = 5;

/// Default browser-like headers used for polite public storefront requests.
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Error raised when a URL violates SSRF safety policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafeStoreUrlError(pub String);

impl std::fmt::Display for UnsafeStoreUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UnsafeStoreUrlError {}

fn is_vpn_fake_ip_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    // RFC 2544 198.18.0.0/15 used by local TUN/VPN Fake-IP resolvers.
    o[0] == 198 && (o[1] == 18 || o[1] == 19)
}

fn is_global_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0xC0) == 64;
    let is_ietf_proto = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_benchmark = is_vpn_fake_ip_v4(ip);
    let is_doc = (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113);
    let is_reserved = o[0] >= 240;

    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || o[0] == 0
        || is_cgnat
        || is_ietf_proto
        || is_benchmark
        || is_doc
        || is_reserved)
}

fn is_global_v6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    let is_ula = (segs[0] & 0xfe00) == 0xfc00;
    let is_ll = (segs[0] & 0xffc0) == 0xfe80;
    let is_site_local = (segs[0] & 0xffc0) == 0xfec0;
    let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
    let is_discard = segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0;
    let is_benchmark = segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0;
    let is_nat64_local = segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001;
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_ula
        || is_ll
        || is_site_local
        || is_doc
        || is_discard
        || is_benchmark
        || is_nat64_local)
}

/// Validate that an IP address is publicly routable.
///
/// `allow_vpn_fake_ip` permits RFC 2544 `198.18.0.0/15` **only** when returned by
/// DNS resolution of a real domain name (never for literal IP URLs).
///
/// ```
/// use std::net::{IpAddr, Ipv4Addr};
/// use steam_deal_hunter::security::check_ip_public;
/// assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), false).is_ok());
/// assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(198, 19, 1, 67)), false).is_err());
/// assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(198, 19, 1, 67)), true).is_ok());
/// assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), true).is_err());
/// ```
pub fn check_ip_public(ip: IpAddr, allow_vpn_fake_ip: bool) -> Result<(), UnsafeStoreUrlError> {
    match ip {
        IpAddr::V4(v4) => {
            if allow_vpn_fake_ip && is_vpn_fake_ip_v4(v4) {
                return Ok(());
            }
            if !is_global_v4(v4) {
                return Err(UnsafeStoreUrlError(format!(
                    "Доступ к непубличному IP ({v4}) запрещён."
                )));
            }
            Ok(())
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return check_ip_public(IpAddr::V4(mapped), allow_vpn_fake_ip);
            }
            let octets = v6.octets();
            let segs = v6.segments();
            // NAT64 well-known prefix 64:ff9b::/96 embeds IPv4 in last 4 bytes (never allow Fake-IP)
            if segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0
            {
                let inner = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
                check_ip_public(IpAddr::V4(inner), false)?;
            }
            // Deprecated IPv4-compatible ::/96 embeds IPv4 in last 4 bytes
            if segs[0..6] == [0, 0, 0, 0, 0, 0] && !v6.is_loopback() && !v6.is_unspecified() {
                let inner = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
                check_ip_public(IpAddr::V4(inner), false)?;
            }
            // 6to4: 2002::/16 embeds IPv4 in bytes 2..6 (never allow Fake-IP)
            if octets[0] == 0x20 && octets[1] == 0x02 {
                let inner = Ipv4Addr::new(octets[2], octets[3], octets[4], octets[5]);
                check_ip_public(IpAddr::V4(inner), false)?;
            }
            // Teredo: 2001:0000::/32 embeds server (4..8) and inverted client (!12..16)
            if octets[0] == 0x20 && octets[1] == 0x01 && octets[2] == 0x00 && octets[3] == 0x00 {
                let server = Ipv4Addr::new(octets[4], octets[5], octets[6], octets[7]);
                let client = Ipv4Addr::new(!octets[12], !octets[13], !octets[14], !octets[15]);
                check_ip_public(IpAddr::V4(server), false)?;
                check_ip_public(IpAddr::V4(client), false)?;
            }
            if !is_global_v6(v6) {
                return Err(UnsafeStoreUrlError(format!(
                    "Доступ к непубличному IP ({v6}) запрещён."
                )));
            }
            Ok(())
        }
    }
}

fn is_127_dotted(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() >= 2
        && parts.len() <= 4
        && parts[0] == "127"
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Validate URL syntax and reject literal private/loopback/local hosts.
/// Returns `(raw, optional_domain_to_resolve, port)`.
pub fn validate_url_syntax_and_literal_ip(
    raw_url: &str,
) -> Result<(String, Option<String>, u16), UnsafeStoreUrlError> {
    let raw = raw_url.trim();
    let parsed = Url::parse(raw).map_err(|_| {
        UnsafeStoreUrlError("Разрешены только URL со схемой http:// или https://.".to_string())
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(UnsafeStoreUrlError(
            "Разрешены только URL со схемой http:// или https://.".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UnsafeStoreUrlError(
            "Авторизационные данные (user:pass@) в URL площадки запрещены.".to_string(),
        ));
    }
    let orig_host = parsed.host_str().unwrap_or("").trim();
    let has_trailing_dot = orig_host.ends_with('.');
    let host_raw = orig_host.trim_end_matches('.').to_ascii_lowercase();
    if host_raw.is_empty() {
        return Err(UnsafeStoreUrlError(
            "В URL отсутствует имя хоста.".to_string(),
        ));
    }
    let mut normalized_url = parsed;
    if has_trailing_dot {
        normalized_url.set_host(Some(&host_raw)).map_err(|_| {
            UnsafeStoreUrlError("Некорректное имя хоста в URL площадки.".to_string())
        })?;
    }
    let clean_raw = normalized_url.to_string();
    let unbracketed = host_raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host_raw);

    if unbracketed.bytes().all(|b| b.is_ascii_digit())
        || (unbracketed.starts_with("0x")
            && unbracketed.len() > 2
            && unbracketed[2..].bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(UnsafeStoreUrlError(
            "Числовая запись IP-хоста запрещена.".to_string(),
        ));
    }
    if unbracketed == "localhost"
        || unbracketed == "localhost.localdomain"
        || unbracketed.ends_with(".local")
        || unbracketed.ends_with(".internal")
        || unbracketed.ends_with(".localhost")
        || unbracketed.ends_with(".home.arpa")
        || is_127_dotted(unbracketed)
    {
        return Err(UnsafeStoreUrlError(format!(
            "Доступ к локальному хосту '{unbracketed}' запрещён."
        )));
    }
    let port =
        normalized_url
            .port_or_known_default()
            .unwrap_or(if normalized_url.scheme() == "https" {
                443
            } else {
                80
            });

    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        check_ip_public(ip, false)?;
        return Ok((clean_raw, None, port));
    }
    Ok((clean_raw, Some(unbracketed.to_string()), port))
}

/// Synchronously validate URL syntax and literal IP (no DNS resolution).
pub fn validate_public_http_url_syntax(raw_url: &str) -> Result<String, UnsafeStoreUrlError> {
    validate_url_syntax_and_literal_ip(raw_url).map(|(raw, _, _)| raw)
}

/// Resolve and validate a public HTTP(S) URL, returning validated `SocketAddr`s for DNS pinning.
async fn resolve_and_validate_public_http_url(
    raw_url: &str,
) -> Result<(String, Option<(String, Vec<std::net::SocketAddr>)>), String> {
    let (raw, host_opt, port) =
        validate_url_syntax_and_literal_ip(raw_url).map_err(|e| e.to_string())?;
    if let Some(host) = host_opt {
        let allow_fake = host.contains('.');
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| format!("Не удалось разрешить домен '{host}': {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("Домен '{host}' не вернул ни одного IP-адреса."));
        }
        for addr in &addrs {
            check_ip_public(addr.ip(), allow_fake).map_err(|e| e.to_string())?;
        }
        return Ok((raw, Some((host, addrs))));
    }
    Ok((raw, None))
}

/// Asynchronously validate a public HTTP(S) URL, optionally resolving DNS records.
pub async fn async_validate_public_http_url(
    raw_url: &str,
    resolve_dns: bool,
) -> Result<String, String> {
    if resolve_dns {
        let (raw, _) = resolve_and_validate_public_http_url(raw_url).await?;
        Ok(raw)
    } else {
        validate_url_syntax_and_literal_ip(raw_url)
            .map(|(raw, _, _)| raw)
            .map_err(|e| e.to_string())
    }
}

/// Build a reusable reqwest client without automatic redirect following.
pub fn build_no_redirect_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(Policy::none())
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .map_err(|e| format!("HTTP client build error: {e}"))
}

fn build_pinned_no_redirect_client(
    timeout: Duration,
    pinned: Option<(&str, &[std::net::SocketAddr])>,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .redirect(Policy::none())
        .user_agent(DEFAULT_USER_AGENT);
    if let Some((host, addrs)) = pinned {
        builder = builder.resolve_to_addrs(host, addrs);
    }
    builder
        .build()
        .map_err(|e| format!("HTTP pinned client build error: {e}"))
}

/// Fetch a public HTTP(S) URL with per-hop SSRF validation, DNS pinning, and bounded body size.
/// Returns `(status_code, final_url, content_type, body_text)`.
pub async fn safe_fetch_url(
    url: &str,
    extra_headers: &[(&str, &str)],
    timeout: Duration,
    max_bytes: usize,
) -> Result<(u16, String, String, String), String> {
    let (mut cur_url, mut pinned) = resolve_and_validate_public_http_url(url).await?;

    for _ in 0..=MAX_REDIRECTS {
        let client = build_pinned_no_redirect_client(
            timeout,
            pinned.as_ref().map(|(h, a)| (h.as_str(), a.as_slice())),
        )?;
        let mut req = client
            .get(&cur_url)
            .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7");
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let mut resp = req.send().await.map_err(|e| format!("HTTP error: {e}"))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let Some(location) = loc else {
                let ctype = resp
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                return Ok((status, resp.url().to_string(), ctype, String::new()));
            };
            let next = Url::parse(&cur_url)
                .and_then(|base| base.join(&location))
                .map(|u| u.to_string())
                .map_err(|e| format!("Некорректный redirect URL: {e}"))?;
            let (validated_next, next_pinned) = resolve_and_validate_public_http_url(&next).await?;
            cur_url = validated_next;
            pinned = next_pinned;
            continue;
        }
        let final_url = resp.url().to_string();
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let cap = max_bytes.min(MAX_FETCH_BYTES);
        let mut buf: Vec<u8> = Vec::with_capacity(cap.min(64 * 1024));
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Stream error: {e}"))?
        {
            let rem = cap.saturating_sub(buf.len());
            if rem == 0 {
                break;
            }
            let take = chunk.len().min(rem);
            buf.extend_from_slice(&chunk[..take]);
            if buf.len() >= cap {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        return Ok((status, final_url, ctype, text));
    }
    Err("Превышен лимит HTTP-редиректов.".to_string())
}

/// Shared config for [`localhost_security_guard`].
#[derive(Clone)]
pub struct SecurityConfig {
    pub trusted_hosts: Arc<HashSet<String>>,
}

impl SecurityConfig {
    /// Build a trusted host set pre-populated with loopback names plus `extra`.
    pub fn new(extra: impl IntoIterator<Item = String>) -> Self {
        let mut set: HashSet<String> = ["127.0.0.1", "localhost", "::1", "[::1]"]
            .into_iter()
            .map(str::to_string)
            .collect();
        #[cfg(test)]
        {
            set.insert("test".to_string());
            set.insert("testserver".to_string());
        }
        for h in extra {
            let clean = h.trim().to_ascii_lowercase();
            if !clean.is_empty() {
                set.insert(clean);
            }
        }
        Self {
            trusted_hosts: Arc::new(set),
        }
    }
}

fn json_error(status: StatusCode, detail: impl Into<String>) -> Response {
    (status, Json(json!({ "detail": detail.into() }))).into_response()
}

fn parse_host_header(raw: &str) -> Option<(String, Option<u16>)> {
    let url = Url::parse(&format!("http://{raw}")).ok()?;
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host)
        .to_string();
    Some((unbracketed, url.port()))
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
}

/// Constant-time byte-slice equality check for bearer token comparison.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Return `true` only for valid browser extension origins (`chrome-extension://` or `moz-extension://`).
pub fn is_extension_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    matches!(parsed.scheme(), "chrome-extension" | "moz-extension")
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && matches!(parsed.path(), "" | "/")
}

/// Axum middleware enforcing Host validation, Origin/Sec-Fetch-Site checks, and `X-SDH-Client: 1`.
pub async fn localhost_security_guard(
    State(cfg): State<SecurityConfig>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let t0 = Instant::now();
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let headers = req.headers();
    let is_api = path.starts_with("/api/");
    let is_ext_api = path.starts_with("/api/ext/");
    let allow_any = cfg.trusted_hosts.contains("*");

    let raw_host = header_str(headers, "host").to_ascii_lowercase();
    if raw_host.is_empty() && is_api {
        log_msg(
            LogLevel::Warning,
            "deal_hunter.app",
            &format!("Blocked {method} {path}: missing Host"),
        );
        return json_error(
            StatusCode::MISDIRECTED_REQUEST,
            "Отсутствует заголовок Host.",
        );
    }
    let (req_host, req_port) = if !raw_host.is_empty() {
        match parse_host_header(&raw_host) {
            Some(pair) => pair,
            None => {
                log_msg(
                    LogLevel::Warning,
                    "deal_hunter.app",
                    &format!("Blocked {method} {path}: malformed Host"),
                );
                return json_error(
                    StatusCode::MISDIRECTED_REQUEST,
                    "Некорректный заголовок Host.",
                );
            }
        }
    } else {
        (String::new(), None)
    };
    if !raw_host.is_empty() && !allow_any && !cfg.trusted_hosts.contains(&req_host) {
        log_msg(
            LogLevel::Warning,
            "deal_hunter.app",
            &format!("Blocked {method} {path}: untrusted Host '{req_host}'"),
        );
        return json_error(
            StatusCode::MISDIRECTED_REQUEST,
            format!("Недоверенный заголовок Host ('{req_host}'). Доступ отклонён (защита от DNS Rebinding)."),
        );
    }

    let mut ext_cors_origin: Option<String> = None;

    if is_api {
        let origin = header_str(headers, "origin");
        let is_ext_origin = !origin.is_empty() && is_extension_origin(origin);

        if is_ext_api {
            if !origin.is_empty() {
                if !is_ext_origin {
                    return json_error(
                        StatusCode::FORBIDDEN,
                        format!("Доступ к /api/ext/ разрешён только браузерному расширению (получен Origin '{origin}')."),
                    );
                }
                ext_cors_origin = Some(origin.to_string());
            } else {
                let sec_site = header_str(headers, "sec-fetch-site").to_ascii_lowercase();
                if sec_site == "cross-site" {
                    return json_error(
                        StatusCode::FORBIDDEN,
                        "Межсайтовый запрос к /api/ext/ заблокирован (Sec-Fetch-Site).",
                    );
                }
            }
            if method == Method::OPTIONS {
                let mut preflight = StatusCode::NO_CONTENT.into_response();
                if let Some(ref ext_orig) = ext_cors_origin {
                    if let Ok(val) = header::HeaderValue::from_str(ext_orig) {
                        preflight
                            .headers_mut()
                            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
                        preflight.headers_mut().insert(
                            header::ACCESS_CONTROL_ALLOW_METHODS,
                            header::HeaderValue::from_static("GET, POST, OPTIONS"),
                        );
                        preflight.headers_mut().insert(
                            header::ACCESS_CONTROL_ALLOW_HEADERS,
                            header::HeaderValue::from_static(
                                "Authorization, Content-Type, X-SDH-Client",
                            ),
                        );
                        preflight
                            .headers_mut()
                            .insert(header::VARY, header::HeaderValue::from_static("Origin"));
                    }
                }
                return preflight;
            }
        } else {
            let sec_site = header_str(headers, "sec-fetch-site").to_ascii_lowercase();
            if sec_site == "cross-site" {
                return json_error(
                    StatusCode::FORBIDDEN,
                    "Межсайтовый запрос к локальному API заблокирован (Sec-Fetch-Site).",
                );
            }
            if !origin.is_empty() {
                if origin.eq_ignore_ascii_case("null") {
                    return json_error(
                        StatusCode::FORBIDDEN,
                        "Запрос с Origin: null заблокирован.",
                    );
                }
                let Ok(po) = Url::parse(origin) else {
                    return json_error(StatusCode::FORBIDDEN, "Некорректный заголовок Origin.");
                };
                let o_host = po
                    .host_str()
                    .unwrap_or("")
                    .trim_end_matches('.')
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_ascii_lowercase();
                let o_port = po.port();
                let o_scheme = po.scheme();
                let untrusted_origin_host = !allow_any && !cfg.trusted_hosts.contains(&o_host);
                let mismatched_host_or_port =
                    !raw_host.is_empty() && (o_host != req_host || o_port != req_port);
                if untrusted_origin_host
                    || mismatched_host_or_port
                    || !matches!(o_scheme, "http" | "https")
                {
                    return json_error(
                        StatusCode::FORBIDDEN,
                        format!("Запрос с внешнего Origin ('{origin}') заблокирован."),
                    );
                }
            }
        }

        let is_mutating = matches!(
            method,
            Method::POST | Method::PUT | Method::DELETE | Method::PATCH
        );
        let is_export = path == "/api/settings/export";
        if (is_mutating || is_export) && header_str(headers, "x-sdh-client") != "1" {
            return json_error(
                StatusCode::FORBIDDEN,
                "Отсутствует обязательный защитный заголовок X-SDH-Client.",
            );
        }
    }

    let mut resp = next.run(req).await;
    if let Some(ext_orig) = ext_cors_origin {
        if let Ok(val) = header::HeaderValue::from_str(&ext_orig) {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
            resp.headers_mut()
                .insert(header::VARY, header::HeaderValue::from_static("Origin"));
        }
    }
    if is_api {
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let status = resp.status().as_u16();
        let lvl = if status >= 500 {
            LogLevel::Error
        } else if status >= 400 {
            LogLevel::Warning
        } else {
            LogLevel::Debug
        };
        log_msg(
            lvl,
            "deal_hunter.app",
            &format!("API {method} {path} -> {status} ({ms:.1} ms)"),
        );
    }
    resp
}
