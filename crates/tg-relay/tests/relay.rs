//! tg-relay (ADR-042). Telegram is a loopback `http-fake` behind a TLS front
//! whose certificate for `api.telegram.org` comes from a CA made in the test;
//! the relay trusts that CA only. No test opens a non-loopback socket.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alert_direct::{Route, TELEGRAM_HOST};
use http_fake::{Answer, FakeHttp, dead_addr};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use tg_relay::{Relay, RelayConfig};
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

const TOKEN: &str = "123456:ABCdef_ghi-JKL";
const CHAT: &str = "-100987654321";
const TEXT: &str = "[MON P2] MdobsDeliveryTest body-text-417";
const OK: &str = r#"{"ok":true,"result":{"message_id":7}}"#;

fn send_path() -> String {
    format!("/bot{TOKEN}/sendMessage")
}

fn send_body() -> String {
    serde_json::json!({"chat_id": CHAT, "text": TEXT}).to_string()
}

// ---------------------------------------------------------------- TLS fake

struct Ca {
    der: CertificateDer<'static>,
    issuer: Issuer<'static, KeyPair>,
}

fn ca() -> Ca {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let cert = params.self_signed(&key).unwrap();
    Ca {
        der: cert.der().clone(),
        issuer: Issuer::new(params, key),
    }
}

/// A server certificate for `name` signed by `ca`, and its key.
fn leaf(ca: &Ca, name: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec![name.to_string()])
        .unwrap()
        .signed_by(&key, &ca.issuer)
        .unwrap();
    let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    (cert.der().clone(), der)
}

/// Terminates TLS with a certificate for `name` and copies the bytes to the
/// plain fake at `backend`. Records the server name of every handshake.
struct TlsFront {
    addr: SocketAddr,
    sni: Arc<Mutex<Vec<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for TlsFront {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

fn tls_front(ca: &Ca, name: &str, backend: SocketAddr) -> TlsFront {
    let (cert, key) = leaf(ca, name);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let sni = Arc::new(Mutex::new(Vec::new()));
    let seen = sni.clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let l = tokio::net::TcpListener::from_std(listener).unwrap();
            let accept = async {
                loop {
                    let Ok((tcp, _)) = l.accept().await else {
                        continue;
                    };
                    let (acceptor, seen) = (acceptor.clone(), seen.clone());
                    tokio::spawn(async move {
                        let Ok(mut tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        let name = tls.get_ref().1.server_name().map(str::to_string);
                        seen.lock().unwrap().push(name.unwrap_or_default());
                        let Ok(mut plain) = tokio::net::TcpStream::connect(backend).await else {
                            return;
                        };
                        let _ = tokio::io::copy_bidirectional(&mut tls, &mut plain).await;
                    });
                }
            };
            tokio::select! {
                _ = accept => {}
                _ = stop_rx => {}
            }
        });
    });
    TlsFront {
        addr,
        sni,
        stop: Some(stop_tx),
    }
}

/// A route that never answers: the kernel takes the connection into the
/// backlog, nobody accepts it, so the TLS handshake waits until the timeout.
fn silent() -> (TcpListener, Route) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let r = route_to(l.local_addr().unwrap());
    (l, r)
}

/// `https://api.telegram.org/` pinned to a loopback address.
fn route_to(addr: SocketAddr) -> Route {
    Route::pinned("https://api.telegram.org", TELEGRAM_HOST, addr).unwrap()
}

type Logs = Arc<Mutex<Vec<String>>>;

fn config(routes: Vec<Route>, ca: &Ca) -> (RelayConfig, Logs) {
    let logs: Logs = Arc::new(Mutex::new(Vec::new()));
    let sink = logs.clone();
    let mut c = RelayConfig::telegram();
    c.routes = routes;
    c.connect_timeout = Duration::from_millis(500);
    c.timeout = Duration::from_millis(800);
    c.roots = Some(vec![ca.der.to_vec()]);
    c.log = Arc::new(move |line: String| sink.lock().unwrap().push(line));
    (c, logs)
}

fn start(c: RelayConfig) -> Relay {
    Relay::start("127.0.0.1:0".parse().unwrap(), c).unwrap()
}

// ---------------------------------------------------------------- client

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

/// One HTTP/1.1 request on its own connection, as Alertmanager would send
/// it (any method and target).
fn http(addr: SocketAddr, method: &str, target: &str, body: &str) -> Reply {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let req = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

fn send(relay: &Relay) -> Reply {
    http(relay.addr(), "POST", &send_path(), &send_body())
}

fn log_text(logs: &Logs) -> String {
    logs.lock().unwrap().join("\n")
}

// ---------------------------------------------------------------- tests

#[test]
fn forwards_send_message_and_returns_telegram_answer_unchanged() {
    let ca = ca();
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    let bad = r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#;
    let flood = r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 3","parameters":{"retry_after":3}}"#;
    tg.script([
        Answer::Reply(200, OK.into()),
        Answer::Reply(400, bad.into()),
        Answer::Reply(429, flood.into()),
        Answer::Reply(500, "not json".into()),
    ]);
    let front = tls_front(&ca, TELEGRAM_HOST, tg.addr());
    // A second route that must stay unused: an answer decides.
    let other = FakeHttp::start(Answer::Reply(200, OK.into()));
    let other_front = tls_front(&ca, TELEGRAM_HOST, other.addr());
    let (c, _) = config(vec![route_to(front.addr), route_to(other_front.addr)], &ca);
    let relay = start(c);
    for (status, body) in [(200, OK), (400, bad), (429, flood), (500, "not json")] {
        let r = send(&relay);
        assert_eq!((r.status, r.body.as_str()), (status, body));
        assert_eq!(r.header("content-type"), Some("application/json"));
    }
    let got = tg.requests();
    assert_eq!(got.len(), 4);
    for q in &got {
        assert_eq!(q.method, "POST");
        assert_eq!(q.target, send_path());
        assert_eq!(q.body_str(), send_body());
        assert_eq!(q.header("host"), Some(TELEGRAM_HOST));
        assert_eq!(q.header("content-type"), Some("application/json"));
    }
    assert!(
        front.sni.lock().unwrap().iter().all(|n| n == TELEGRAM_HOST),
        "{:?}",
        front.sni
    );
    assert!(other.requests().is_empty(), "the answer of route 0 decided");
}

#[test]
fn a_route_that_times_out_or_refuses_falls_through_to_the_next() {
    let ca = ca();
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    let front = tls_front(&ca, TELEGRAM_HOST, tg.addr());
    let (_hold, dead_slow) = silent();
    let refused = route_to(dead_addr());
    for first in [dead_slow, refused] {
        let (c, logs) = config(vec![first, route_to(front.addr)], &ca);
        let (timeout, connect) = (c.timeout, c.connect_timeout);
        let relay = start(c);
        let t0 = Instant::now();
        let r = send(&relay);
        let took = t0.elapsed();
        assert_eq!((r.status, r.body.as_str()), (200, OK));
        // The first route costs at most its own bound.
        assert!(
            took < timeout.max(connect) + Duration::from_secs(2),
            "{took:?}"
        );
        let text = log_text(&logs);
        assert!(text.contains(r#""route":0"#), "{text}");
        assert!(
            text.contains(r#""error":"timeout""#) || text.contains(r#""error":"connect""#),
            "{text}"
        );
    }
    assert_eq!(tg.requests().len(), 2);
}

#[test]
fn every_route_down_answers_502_with_ok_false() {
    let ca = ca();
    let (_hold, dead_slow) = silent();
    let (c, logs) = config(vec![dead_slow, route_to(dead_addr())], &ca);
    let timeout = c.timeout;
    let relay = start(c);
    let t0 = Instant::now();
    let r = send(&relay);
    assert!(t0.elapsed() < timeout * 2 + Duration::from_secs(2));
    assert_eq!(r.status, 502);
    assert_eq!(r.header("content-type"), Some("application/json"));
    // Alertmanager's client (telebot) reads only the JSON `ok` field: a
    // body it cannot read counts as delivered.
    let v = r.json();
    assert_eq!(v["ok"], false);
    assert_eq!(v["error_code"], 502);
    let text = log_text(&logs);
    assert!(
        text.contains(r#""route":0"#) && text.contains(r#""route":1"#),
        "{text}"
    );
    assert!(text.contains(r#""status":502"#), "{text}");
}

#[test]
fn only_post_send_message_is_forwarded() {
    let ca = ca();
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    let front = tls_front(&ca, TELEGRAM_HOST, tg.addr());
    let (c, _) = config(vec![route_to(front.addr)], &ca);
    let relay = start(c);
    let sp = send_path();
    let cases: Vec<(&str, String, u16)> = vec![
        ("GET", sp.clone(), 405),
        ("PUT", sp.clone(), 405),
        ("DELETE", sp.clone(), 405),
        ("POST", format!("/bot{TOKEN}/getMe"), 404),
        ("POST", format!("/bot{TOKEN}/sendDocument"), 404),
        ("POST", format!("/bot{TOKEN}/setWebhook"), 404),
        ("POST", format!("{sp}?chat_id=1"), 404),
        ("POST", format!("{sp}/"), 404),
        ("POST", "/bot/sendMessage".to_string(), 404),
        ("POST", "/bot123:ab%2F/sendMessage".to_string(), 404),
        ("POST", format!("/bot{TOKEN}/../getMe/sendMessage"), 404),
        ("POST", format!("/x/bot{TOKEN}/sendMessage"), 404),
        ("POST", "/".to_string(), 404),
        ("POST", "/metrics".to_string(), 404),
    ];
    for (method, target, want) in &cases {
        let r = http(relay.addr(), method, target, &send_body());
        assert_eq!(r.status, *want, "{method} {target}: {}", r.body);
        assert_eq!(r.json()["ok"], false, "{method} {target}");
        if *want == 405 {
            assert_eq!(r.header("allow"), Some("POST"));
        }
    }
    // A body larger than any message Alertmanager makes.
    let big = format!(r#"{{"chat_id":"1","text":"{}"}}"#, "x".repeat(70 * 1024));
    let r = http(relay.addr(), "POST", &sp, &big);
    assert_eq!(r.status, 413);
    assert!(tg.requests().is_empty(), "nothing refused reached Telegram");
    // The relay still forwards the one allowed request.
    assert_eq!(send(&relay).status, 200);
    assert_eq!(tg.requests().len(), 1);
}

#[test]
fn no_log_line_or_relay_answer_holds_the_path_token_chat_or_body() {
    let ca = ca();
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    tg.script([Answer::Hang]);
    let front = tls_front(&ca, TELEGRAM_HOST, tg.addr());
    let (_hold, dead_slow) = silent();
    let (c, logs) = config(
        vec![dead_slow, route_to(dead_addr()), route_to(front.addr)],
        &ca,
    );
    let relay = start(c);
    let mut answers = Vec::new();
    // A hang on the last route (502), then a delivery, then refusals.
    answers.push(send(&relay).body);
    answers.push(send(&relay).body);
    answers.push(http(relay.addr(), "GET", &send_path(), &send_body()).body);
    answers.push(http(relay.addr(), "POST", &format!("/bot{TOKEN}/getMe"), "").body);
    let text = log_text(&logs);
    assert!(text.contains(r#""status":502"#), "{text}");
    assert!(text.contains(r#""status":200"#), "{text}");
    assert!(text.contains(r#""status":405"#), "{text}");
    for secret in [
        TOKEN,
        "123456",
        CHAT,
        "987654321",
        TEXT,
        "body-text-417",
        "/bot",
        "sendMessage",
        "getMe",
    ] {
        assert!(!text.contains(secret), "log holds {secret:?}:\n{text}");
    }
    // The relay's own answers (not Telegram's) hold none of it either.
    for a in &answers[..1].iter().chain(&answers[2..]).collect::<Vec<_>>() {
        for secret in [TOKEN, CHAT, TEXT] {
            assert!(!a.contains(secret), "{a}");
        }
    }
}

#[test]
fn only_tls_with_a_verified_certificate_for_api_telegram_org_is_used() {
    let ca = ca();
    let stranger = self::ca();
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    let wrong_ca = tls_front(&stranger, TELEGRAM_HOST, tg.addr());
    let wrong_name = tls_front(&ca, "telegram.example.test", tg.addr());
    for route in [route_to(wrong_ca.addr), route_to(wrong_name.addr)] {
        let (c, logs) = config(vec![route], &ca);
        let relay = start(c);
        let r = send(&relay);
        assert_eq!(r.status, 502, "{}", r.body);
        assert!(log_text(&logs).contains(r#""error":"connect""#));
    }
    // A plain http route is never used.
    let (c, _) = config(vec![Route::direct(&tg.url()).unwrap()], &ca);
    let relay = start(c);
    assert_eq!(send(&relay).status, 502);
    assert!(tg.requests().is_empty());
}

/// Reads one request: the head, then its `Content-Length` body.
fn read_request(s: &mut TcpStream) {
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&buf).to_ascii_lowercase();
        if let Some(end) = text.find("\r\n\r\n") {
            let len = text
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                return;
            }
        }
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

/// A plain backend that answers every request with the raw bytes `answer`
/// and closes; counts the requests.
fn raw_backend(answer: &'static str) -> (SocketAddr, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let n = Arc::new(AtomicUsize::new(0));
    let count = n.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else {
                return;
            };
            count.fetch_add(1, Ordering::SeqCst);
            read_request(&mut s);
            let _ = s.write_all(answer.as_bytes());
        }
    });
    (addr, n)
}

#[test]
fn a_redirect_goes_back_unfollowed_and_a_broken_or_oversized_answer_is_502() {
    let ca = ca();
    // The second route must stay unused: Telegram's first answer decides.
    let other = FakeHttp::start(Answer::Reply(200, OK.into()));
    let other_front = tls_front(&ca, TELEGRAM_HOST, other.addr());
    let redirect = "HTTP/1.1 302 Found\r\nLocation: https://api.telegram.org/elsewhere\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
    let (to, seen) = raw_backend(redirect);
    let front = tls_front(&ca, TELEGRAM_HOST, to);
    let (c, _) = config(vec![route_to(front.addr), route_to(other_front.addr)], &ca);
    let relay = start(c);
    let r = send(&relay);
    assert_eq!((r.status, r.body.as_str()), (302, r#"{"ok":true}"#));
    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "the redirect was not followed"
    );
    // An answer cut short.
    let cut = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"ok\":true";
    let (to, _) = raw_backend(cut);
    let front = tls_front(&ca, TELEGRAM_HOST, to);
    let (c, logs) = config(vec![route_to(front.addr), route_to(other_front.addr)], &ca);
    let relay = start(c);
    let r = send(&relay);
    assert_eq!(r.status, 502, "{}", r.body);
    assert_eq!(r.json()["ok"], false);
    assert!(
        log_text(&logs).contains(r#""error":"body""#),
        "{}",
        log_text(&logs)
    );
    // An answer over the limit; one at the limit passes.
    let tg = FakeHttp::start(Answer::Reply(200, OK.into()));
    tg.script([
        Answer::Reply(200, "x".repeat(tg_relay::ANSWER_LIMIT + 1)),
        Answer::Reply(200, "x".repeat(tg_relay::ANSWER_LIMIT)),
    ]);
    let front = tls_front(&ca, TELEGRAM_HOST, tg.addr());
    let (c, logs) = config(vec![route_to(front.addr), route_to(other_front.addr)], &ca);
    let relay = start(c);
    let r = send(&relay);
    assert_eq!(r.status, 502);
    assert_eq!(r.json()["ok"], false);
    assert!(log_text(&logs).contains(r#""error":"too_large""#));
    let r = send(&relay);
    assert_eq!((r.status, r.body.len()), (200, tg_relay::ANSWER_LIMIT));
    assert!(other.requests().is_empty());
}

#[test]
fn the_listener_takes_loopback_addresses_only() {
    for addr in ["0.0.0.0:0", "[::]:0", "192.0.2.1:18081"] {
        let r = Relay::start(addr.parse().unwrap(), RelayConfig::telegram());
        assert!(r.is_err(), "{addr}");
    }
    let r = Relay::start("[::1]:0".parse().unwrap(), RelayConfig::telegram());
    // An IPv6 loopback address is loopback (it may be missing on the host).
    if let Err(e) = r {
        assert!(!e.contains("loopback"), "{e}");
    }
}

#[test]
fn the_default_routes_are_alert_directs() {
    let c = RelayConfig::telegram();
    let mine: Vec<String> = c.routes.iter().map(|r| format!("{r:?}")).collect();
    let theirs: Vec<String> = Route::telegram().iter().map(|r| format!("{r:?}")).collect();
    assert_eq!(mine, theirs);
    assert_eq!(mine.len(), 2);
    assert!(c.roots.is_none(), "the system's roots");
    assert_eq!(c.connect_timeout, tg_relay::CONNECT_TIMEOUT);
    assert_eq!(c.timeout, tg_relay::ROUTE_TIMEOUT);
    // Both routes together stay inside Alertmanager's time for one flush:
    // max(group_interval, 10 s), 1 min on the P1 route (ADR-042).
    assert!(tg_relay::ROUTE_TIMEOUT * 2 <= Duration::from_secs(60));
}

#[test]
fn the_binary_refuses_a_listen_address_that_is_not_loopback() {
    let bin = env!("CARGO_BIN_EXE_tg-relay");
    for args in [
        vec!["--listen", "0.0.0.0:18081"],
        vec!["--listen", "not-an-address"],
        vec!["--listen"],
        vec![],
        vec!["--listen", "127.0.0.1:18081", "--other"],
    ] {
        let out = std::process::Command::new(bin)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).is_empty(), "{args:?}");
    }
}
