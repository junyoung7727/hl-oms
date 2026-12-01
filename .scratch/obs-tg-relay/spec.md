# Alertmanager reaches Telegram through a loopback relay

Status: ready-for-agent

Owner decision (junyoung, 2026-12-01, DM): operations item X4 is settled as "local relay" (option 가). This spec makes the relay part of `deploy/observability`, so the X1 install sends `[MON …]` messages from this PC.

## Why

- On the Linux PC, `api.telegram.org` resolves to `149.154.166.110`, which times out. `149.154.167.220` works. `alert-direct` already has this fallback route (`crates/alert-direct/src/lib.rs`, "The fallback route when DNS or the usual path to Telegram is blocked", PR #3).
- Alertmanager has no fallback: it sends only to the name it is given. Telegram routes by Host/SNI, so a bare-IP `api_url` fails.
- Today `docs/operations/observability.md` §10 (X4) says: if Telegram is blocked, `[MON …]` messages do not arrive, and `AlertmanagerTelegramFailing` (P2) is visible only on the dashboard.
- Pilot evidence (user-level, not in this repo): since 2026-12-01 12:0x UTC a loopback relay `127.0.0.1:18081` (Python stdlib, pinned addresses, real TLS name and Host, never logs paths) carried the `[MON P2] MdobsDeliveryTest` message to Telegram, with Alertmanager `api_url: http://127.0.0.1:18081`.

## Required behaviour

1. A relay program listens on `127.0.0.1` only (one fixed port; pilot used 18081) and forwards Alertmanager's Telegram Bot API requests to `api.telegram.org` over HTTPS. TLS: server name `api.telegram.org`, certificate verified against the normal roots. Never disable verification.
2. Address order: the same routes as `alert-direct` (the usual DNS path, then the fixed fallback address). Reuse `alert-direct`'s route code or constants; do not keep a second copy of the address that can drift. Bounded connect and request timeouts so one dead route does not use up Alertmanager's notify timeout (judgment, state the values as 판단(모델 아님)).
3. Forward only what Alertmanager's Telegram notifier sends (POST to `/bot<token>/sendMessage`; check Alertmanager's notifier for any other method it calls). Refuse anything else with an error status. It is not a general proxy.
4. Never write the request path, the token, the chat ID or the body to any log, metric or error message. Log only the route tried, the status and the error kind.
5. Return Telegram's status and body to Alertmanager unchanged, so Alertmanager's own retry and `alertmanager_notifications_failed_total` still work. If every route fails, return 502.
6. A systemd unit for the relay under `deploy/observability/systemd/`, matching the other stack units: `User=hlobs`, `127.0.0.1` listener, `MemoryMax` (with a U6 design cap), the U18 restart and isolation settings, no writable directories it does not need. Add it to `install.toml` (binary path, unit) and to the install order in §8 (start it before Alertmanager).
7. `alertmanager/alertmanager.json`: each of the three Telegram configs gets `api_url: "http://127.0.0.1:<port>"`.
8. Deploy check R11 changes: `api_url` is allowed only inside `telegram_configs`, and only with exactly that loopback value. Any other `api_url` value, and every other key R11 forbids today, still fails. U8 covers the relay's listener. Keep "never print the value".
9. Docs: `docs/operations/observability.md` §8 (install lines, start order), §10 (X4 now: Alertmanager → relay → Telegram; what is seen when the relay is down: Alertmanager's notify failures → `AlertmanagerTelegramFailing` P2, visible on the dashboard, and the direct `[MD P1]` alerts still use `alert-direct`), §1 file table, §7 R11 text. An ADR (next free number; ADR-041 is taken by the open PR on branch `md-first-hour`, so use ADR-042 unless main already has it) recording option 가 versus fixing the network (option 나) and why.
10. Does the relay need its own alert? A dead relay makes every `[MON …]` message fail, which `AlertmanagerTelegramFailing` already catches (dashboard only). Decide whether the relay should expose `/metrics` for the VictoriaMetrics scrape and an alert; default: keep it minimal and rely on `AlertmanagerTelegramFailing` + systemd restart, and say so in the ADR.

## Tests (CI, loopback only)

- No call to the real Telegram. Use a loopback fake HTTPS server (test CA / injectable route and root store) to prove: forwarding a `sendMessage` POST returns the fake's status and body; the first route timing out falls through to the second; wrong method or path is refused; all routes down → 502; nothing from the path or body appears in captured logs.
- The deploy check tests: R11 accepts the exact loopback `api_url` and rejects any other value, a second `api_url` outside `telegram_configs`, and the old forbidden keys; U8 sees the relay listener.

## Out of scope

- Installing anything (X1 is the owner's, with a script prepared separately).
- Changing `alert-direct`'s behaviour.

## Tickets

- `issues/01-telegram-relay.md`
