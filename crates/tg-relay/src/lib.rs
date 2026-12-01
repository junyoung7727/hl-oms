//! A loopback relay from Alertmanager to the Telegram Bot API (ADR-042).
//!
//! Alertmanager sends only to the address it is given, and Telegram routes by
//! Host and TLS server name, so a bare-IP `api_url` fails. Alertmanager's
//! `api_url` is this relay; the relay sends over `alert-direct`'s routes
//! ([`alert_direct::Route::telegram`]: the usual DNS path, then the pinned
//! fallback address), always with TLS to `api.telegram.org` and the
//! certificate checked.
//!
//! It forwards one request shape, the only one Alertmanager's Telegram
//! notifier makes (A-25): `POST /bot<token>/sendMessage`, no query. Anything
//! else is refused before any route is tried. Telegram's status and body go
//! back unchanged; when no route answers the relay answers 502. Every answer
//! of the relay's own is JSON with `"ok": false`: Alertmanager's client reads
//! only that field, and takes a body it cannot read as delivered.
//!
//! The request path holds the bot token and the body the chat ID and the
//! text: neither is written to a log line or an answer of the relay's own.
//! A log line names the route index, its address, the status or the error
//! kind only.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use alert_direct::Route;
use axum::body::{Body, Bytes};
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use reqwest::Url;

/// Connect timeout of one route, the TLS handshake included (판단(모델 아님),
/// alert-direct's value).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Whole request on one route, answer included (판단(모델 아님),
/// alert-direct's value). Both routes together take at most 20 s, inside
/// Alertmanager's time for one flush, max(group_interval, 10 s): 1 min on
/// the P1 route (ADR-042).
pub const ROUTE_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest request body taken. Alertmanager cuts a Telegram message to 4,096
/// characters, at most 16 KiB of UTF-8 plus the JSON around it (판단(모델
/// 아님)).
pub const BODY_LIMIT: usize = 64 * 1024;
/// Largest answer read from Telegram (판단(모델 아님); a `sendMessage`
/// answer is the message back, a few KiB).
pub const ANSWER_LIMIT: usize = 1024 * 1024;

/// Where a log line goes: one JSON object per call.
pub type Log = Arc<dyn Fn(String) + Send + Sync>;

pub struct RelayConfig {
    /// Tried in this order for every request.
    pub routes: Vec<Route>,
    pub connect_timeout: Duration,
    pub timeout: Duration,
    /// DER certificates trusted instead of the system's roots (tests);
    /// `None` is the system's roots. Verification is never turned off.
    pub roots: Option<Vec<Vec<u8>>>,
    pub log: Log,
}

impl RelayConfig {
    /// alert-direct's two routes, the system's roots, log lines to stderr.
    pub fn telegram() -> RelayConfig {
        RelayConfig {
            routes: Route::telegram(),
            connect_timeout: CONNECT_TIMEOUT,
            timeout: ROUTE_TIMEOUT,
            roots: None,
            log: Arc::new(|line| eprintln!("{line}")),
        }
    }
}

/// A running relay. Dropping it stops the server.
pub struct Relay {
    addr: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
}

struct Upstream {
    client: reqwest::Client,
    base: Url,
    /// The route's address for log lines: the pinned address or `dns`.
    via: String,
}

struct Shared {
    routes: Vec<Upstream>,
    log: Log,
}

impl Relay {
    /// Builds one client per route, binds `addr` (a loopback address only)
    /// and serves on its own thread.
    pub fn start(addr: SocketAddr, cfg: RelayConfig) -> Result<Relay, String> {
        if !addr.ip().is_loopback() {
            return Err(format!("listen address {addr} is not a loopback address"));
        }
        if cfg.routes.is_empty() {
            return Err("no route to Telegram".into());
        }
        let mut roots = Vec::new();
        for der in cfg.roots.iter().flatten() {
            roots.push(
                reqwest::Certificate::from_der(der)
                    .map_err(|e| format!("bad root certificate: {e}"))?,
            );
        }
        let mut routes = Vec::new();
        for r in &cfg.routes {
            let mut b = reqwest::Client::builder()
                .timeout(cfg.timeout)
                .connect_timeout(cfg.connect_timeout.min(cfg.timeout))
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy();
            if cfg.roots.is_some() {
                b = b.tls_certs_only(roots.clone());
            }
            if let Some((host, addr)) = &r.resolve {
                b = b.resolve(host, *addr);
            }
            let client = b
                .build()
                .map_err(|e| format!("cannot build the Telegram client: {}", e.without_url()))?;
            routes.push(Upstream {
                client,
                base: r.base.clone(),
                via: r
                    .resolve
                    .as_ref()
                    .map_or_else(|| "dns".to_string(), |(_, a)| a.to_string()),
            });
        }
        let listener = std::net::TcpListener::bind(addr)
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("cannot start the relay runtime: {e}"))?;
        let log = cfg.log.clone();
        let shared = Arc::new(Shared {
            routes,
            log: cfg.log,
        });
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let join = std::thread::Builder::new()
            .name("tg-relay".into())
            .spawn(move || {
                rt.block_on(async move {
                    let l = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => {
                            (shared.log)(line(
                                "error",
                                "relay cannot listen",
                                serde_json::json!({"error": e.kind().to_string()}),
                            ));
                            return;
                        }
                    };
                    let app = axum::Router::new().fallback(
                        move |method: Method, uri: Uri, body: Body| {
                            let shared = shared.clone();
                            async move { handle(&shared, method, uri, body).await }
                        },
                    );
                    let _ = axum::serve(l, app)
                        .with_graceful_shutdown(async {
                            let _ = stop_rx.await;
                        })
                        .await;
                });
            })
            .map_err(|e| format!("cannot start the relay thread: {e}"))?;
        log(line(
            "info",
            "relay listening",
            serde_json::json!({"addr": addr.to_string(), "routes": cfg.routes.len()}),
        ));
        Ok(Relay {
            addr,
            stop: Some(stop_tx),
            join: Some(join),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Blocks until the server stops (it does not stop by itself).
    pub fn wait(mut self) {
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

fn line(level: &str, msg: &str, fields: serde_json::Value) -> String {
    serde_json::json!({"level": level, "msg": msg, "fields": fields}).to_string()
}

/// The relay's own answer: JSON with `ok: false`, in Telegram's shape.
fn refuse(status: StatusCode, description: &str) -> Response {
    let body = serde_json::json!({
        "ok": false,
        "error_code": status.as_u16(),
        "description": format!("tg-relay: {description}"),
    })
    .to_string();
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

/// Whether `path` is `/bot<token>/sendMessage` with a token in Telegram's
/// characters (digits, `:`, letters, `_`, `-`; nothing that a URL would
/// read as a separator or an escape).
fn send_message_path(path: &str) -> bool {
    path.strip_prefix("/bot")
        .and_then(|p| p.strip_suffix("/sendMessage"))
        .is_some_and(|token| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
        })
}

fn error_kind(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect"
    } else if e.is_body() || e.is_decode() {
        "body"
    } else {
        "request"
    }
}

async fn handle(shared: &Shared, method: Method, uri: Uri, body: Body) -> Response {
    let log = &shared.log;
    let refused = |status: StatusCode, description: &str| {
        log(line(
            "warn",
            "request refused",
            serde_json::json!({"status": status.as_u16()}),
        ));
        refuse(status, description)
    };
    if uri.query().is_some() || !send_message_path(uri.path()) {
        return refused(StatusCode::NOT_FOUND, "only POST /bot<token>/sendMessage");
    }
    if method != Method::POST {
        let mut r = refused(StatusCode::METHOD_NOT_ALLOWED, "only POST");
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return r;
    }
    let Ok(body) = axum::body::to_bytes(body, BODY_LIMIT).await else {
        return refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large or broken",
        );
    };
    // "./" keeps a token with ':' from reading as a URL scheme.
    let rel = format!(".{}", uri.path());
    for (i, up) in shared.routes.iter().enumerate() {
        let Ok(url) = up.base.join(&rel) else {
            return refused(StatusCode::NOT_FOUND, "only POST /bot<token>/sendMessage");
        };
        let sent = up
            .client
            .post(url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.clone())
            .send()
            .await;
        let resp = match sent {
            Ok(r) => r,
            Err(e) => {
                // Next route. A timeout after Telegram took the message can
                // deliver it twice: a duplicate is better than a lost alert
                // (alert-direct, PR #3).
                log(line(
                    "warn",
                    "telegram route failed",
                    serde_json::json!({"route": i, "via": up.via, "error": error_kind(&e)}),
                ));
                continue;
            }
        };
        // Telegram answered: this route decides. Another route could
        // deliver the message twice.
        let status = resp.status().as_u16();
        let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
        return match read_answer(resp).await {
            Ok(bytes) => {
                log(line(
                    "info",
                    "telegram answered",
                    serde_json::json!({"route": i, "via": up.via, "status": status}),
                ));
                let mut r = Response::new(Body::from(bytes));
                *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
                if let Some(ct) = content_type {
                    r.headers_mut().insert(header::CONTENT_TYPE, ct);
                }
                r
            }
            Err(kind) => {
                log(line(
                    "warn",
                    "telegram answer not read",
                    serde_json::json!({"route": i, "via": up.via, "status": 502, "error": kind}),
                ));
                refuse(
                    StatusCode::BAD_GATEWAY,
                    "the Telegram answer could not be read",
                )
            }
        };
    }
    log(line(
        "warn",
        "every telegram route failed",
        serde_json::json!({"status": 502}),
    ));
    refuse(StatusCode::BAD_GATEWAY, "no route to Telegram answered")
}

/// The answer's body, at most [`ANSWER_LIMIT`] bytes.
async fn read_answer(mut resp: reqwest::Response) -> Result<Bytes, &'static str> {
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if out.len() + c.len() > ANSWER_LIMIT {
                    return Err("too_large");
                }
                out.extend_from_slice(&c);
            }
            Ok(None) => return Ok(Bytes::from(out)),
            Err(e) => return Err(error_kind(&e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_send_message_with_a_token() {
        for ok in ["/bot123456:ABCdef_ghi-JKL/sendMessage", "/bot1/sendMessage"] {
            assert!(send_message_path(ok), "{ok}");
        }
        for bad in [
            "/bot/sendMessage",
            "/bot123/getMe",
            "/bot123/sendMessage/",
            "/bot12%3A3/sendMessage",
            "/bot1/../x/sendMessage",
            "/bot1 2/sendMessage",
            "/xbot1/sendMessage",
            "bot1/sendMessage",
            "",
        ] {
            assert!(!send_message_path(bad), "{bad}");
        }
    }
}
