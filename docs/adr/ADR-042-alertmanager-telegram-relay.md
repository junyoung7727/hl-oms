# ADR-042 Alertmanager의 Telegram 전송: 로컬 중계 `tg-relay`

상태: 채택 (2026-12-02).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §8, §10. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사, 비밀은 파일 경로로만, R11), [ADR-029](ADR-029-oms-direct-alerts.md)(직접 알림과 `alert-direct`). 소유자 결정: 운영 항목 X4를 "로컬 중계"(가)로 정함(2026-12-01, DM).

## 1. 문제와 발생 가능한 실패

- 이 PC에서 `api.telegram.org`는 `149.154.166.110`으로 풀리고, 그 주소로는 연결이 시간 초과된다. `149.154.167.220`은 된다(2026-12-01 파일럿, 저장소 밖; 스펙 `.scratch/obs-tg-relay/spec.md`).
- 직접 알림(`alert-direct`, `[MD P1]`·`[OMS P1]`)은 둘째 경로로 고정 주소 `149.154.167.220`에 바로 간다(PR #3). Alertmanager는 설정한 이름으로만 보낸다. Telegram은 Host와 TLS 서버 이름으로 요청을 나누므로 주소만 쓴 `api_url`은 실패한다.
- 그래서 `[MON …]` 문자가 오지 않는다. 그때 울리는 `AlertmanagerTelegramFailing`(P2)도 Telegram으로는 오지 않아 대시보드에서만 보인다(이 결정 전의 §10 X4).

## 2. 일반적으로 만족해야 하는 성질

- `[MON …]` 문자는 DNS 경로가 막혀도 도착한다.
- 봇 토큰(요청 경로에 있음), 채팅 ID와 문자(본문에 있음)는 로그, 지표, 오류 문장 어디에도 나가지 않는다.
- TLS 인증서 검증은 끄지 않는다.
- Alertmanager의 재시도와 실패 계수(`alertmanager_notifications_failed_total`)가 그대로 동작한다.
- 루프백에서만 듣고, 일반 프록시가 아니다.
- Telegram의 경로 주소는 한 곳에만 있다(직접 알림과 따로 고쳐져 어긋나지 않는다).

## 3. 제약

| 사실 | 출처 |
|---|---|
| Alertmanager의 Telegram 알림기는 `telebot` v3.3.8을 `Offline: true`로 만들어 `getMe`를 부르지 않고, 알림마다 `Send` → `sendText` → `Raw("sendMessage", …)` 하나만 부른다. `Raw`는 `b.URL + "/bot" + b.Token + "/" + method`에 `POST`, `Content-Type: application/json`으로 보내고 질의 문자열은 없다 | alertmanager v0.28.1 `notify/telegram/telegram.go`, `go.mod`; telebot v3.3.8 `api.go`, `bot.go` (가정 A-25) |
| telebot은 HTTP 상태를 보지 않고 본문의 JSON `ok`만 본다. 읽지 못하는 본문은 오류가 아니다(성공으로 셈) | telebot v3.3.8 `api.go` `extractOk` |
| 알림기의 오류는 다시 시도할 수 있는 오류다(`return true, err`). 한 번의 전송(재시도 포함)은 `max(group_interval, 10초)` 안에 끝나야 한다(클러스터 없음). 이 설정에서는 P1 1분, P2 5분 | alertmanager v0.28.1 `telegram.go`, `dispatch/dispatch.go`, `cmd/alertmanager/main.go`, `notify/notify.go`(`MinTimeout`) |
| `alert-direct`의 경로는 `Route::telegram()`: DNS, 그다음 `TELEGRAM_FALLBACK_IP` `149.154.167.220:443`에 고정(인증서는 `api.telegram.org`로 확인). 연결 3초, 요청 10초가 기본값 | `crates/alert-direct/src/lib.rs` |
| 작업 공간에 이미 `axum` 0.8.9(oms-node), `reqwest` 0.13.5(rustls, 시스템 루트), `tokio-rustls`가 있다 | `Cargo.lock` |
| 개인 키는 저장소에 커밋할 수 없다(PEM 검사) | `tools/ci/secret_scan.sh` |
| 새 시험 묶음(`xtask verify`의 suite)을 더하는 것은 소유자 확인 경로다 | `tools/ci/owner_review_paths.txt`(`crates/xtask/src/registry.rs`) |

## 4. 필수 조건과 선택 조건

필수: 루프백 리스너, TLS 검증, `sendMessage`만 전달, 로그에 비밀 없음, Telegram의 상태와 본문을 그대로, 모든 경로 실패면 502, `alert-direct`의 경로를 그대로 씀, 다른 스택 단위와 같은 systemd 단위, 배치 검사 R11·U8, 설치하지 않음. 선택: 중계 자신의 지표와 알림.

## 5. 대안

- 가. 로컬 중계: Alertmanager의 `api_url`이 `http://127.0.0.1:18081`, 중계가 `alert-direct`의 두 경로로 HTTPS 전송.
- 나. 네트워크를 고침: 나-1 `149.154.166.110`이 시간 초과되는 원인(공유기, 방화벽, 회선)을 없앤다. 나-2 `/etc/hosts`에 `api.telegram.org`를 `149.154.167.220`으로 고정한다.
- 다. Alertmanager의 `http_config.proxy_url`로 일반 HTTP CONNECT 프록시를 거친다.
- 라. 중계의 형태: 파일럿의 파이썬 표준 라이브러리 스크립트를 그대로 배치 파일로.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | Alertmanager는 그대로; 직접 알림과 같은 경로 코드; loopback 가짜로 시험 가능; 한 요청 모양만 지나감 | 중계가 죽으면 `[MON …]` 모두 실패(Alertmanager의 실패 계수로 보임, systemd가 다시 띄움); 부품 하나 늘어남 | crate 하나, 단위 하나, 검사 셋 |
| 나-1 | 부품 없음 | 원인이 이 PC 밖이면 고칠 수 없고, 고쳐도 언제 다시 막힐지 모른다 | 소유자의 조사 시간 |
| 나-2 | 한 줄 | Telegram이 주소를 바꾸면 `[MON …]`과 직접 알림의 DNS 경로가 함께 조용히 실패(두 경로가 한 주소로 모임); 배치 파일 밖이라 검사하지 못함 | 한 줄 |
| 다 | 표준 기능 | 토큰이 든 요청이 아무 곳에나 연결하는 프록시를 지남; R11의 `http_config` 금지를 풀어야 함; 프록시도 여전히 막힌 주소로 감(그 자체로 해결이 아님) | 프록시 하나 |
| 라 | 이미 돈다(파일럿) | 시험 없음; 고정 주소의 사본이 둘(`alert-direct`와 어긋날 수 있음); 모든 방법·경로를 통과시킴 | 없음 |

## 7. 선택과 이유

가, Rust crate `tg-relay`. 네트워크를 고치는 길(나)은 원인이 이 PC 밖에 있을 수 있어 언제 끝날지 모르고, `/etc/hosts`는 직접 알림의 둘째 경로가 막아 주던 실패를 다시 하나로 모은다. 중계는 이미 시험된 `alert-direct`의 경로를 그대로 쓴다.

- 구현 위치: `crates/tg-relay`(`src/lib.rs`의 `Relay`, `src/main.rs`의 `tg-relay --listen 127.0.0.1:<port>`), `deploy/observability/systemd/tg-relay.service`, `install.toml`의 `[[binary]]`와 단위, `alertmanager/alertmanager.json`의 Telegram 설정 셋의 `api_url`, 배치 검사(`crates/xtask/tests/deploy/`).
- 동작: `POST /bot<토큰>/sendMessage`(토큰은 숫자·글자·`:`·`_`·`-`만, 질의 없음)만 받는다. 다른 경로는 404, 같은 경로의 다른 방법은 405(`Allow: POST`), 본문 64 KiB 초과는 413. 거절은 어느 경로에도 보내기 전이다. 경로는 `RelayConfig::telegram()` = `Route::telegram()`의 순서로 시도한다. 경로마다 연결 3초(TLS 포함), 요청 10초(판단(모델 아님), `alert-direct`의 값): 두 경로 합 20초로 P1의 1분 안이다. `https`만, 시스템 루트로 인증서 확인, 리다이렉트를 따르지 않음, 환경 변수의 프록시를 쓰지 않음. 연결·TLS·시간 초과 오류는 다음 경로로 간다. Telegram이 상태 줄로 답하면 그 경로가 정한다: 상태, `Content-Type`, 본문을 그대로 돌려준다(답 1 MiB까지, 판단(모델 아님)). 답을 끝까지 읽지 못하거나 1 MiB를 넘으면 다음 경로로 가지 않고 502다(같은 문자가 두 번 갈 수 있으므로). 모든 경로가 실패하면 502. 중계 자신의 답(404, 405, 413, 502)은 모두 `{"ok": false, "error_code": …, "description": "tg-relay: …"}`다: telebot은 읽지 못하는 본문을 성공으로 세므로 JSON이 아니면 Alertmanager가 실패를 모른다.
- 로그: 표준 오류에 JSON 한 줄씩. 시작 때 주소와 경로 수, 요청마다 경로 번호·경로 주소(`dns` 또는 고정 주소)·상태 또는 오류 종류(`timeout`, `connect`, `body`, `request`, `too_large`)만. 경로, 토큰, 채팅 ID, 본문은 쓰지 않는다.
- 중계 자신의 `/metrics`와 알림(스펙 10): 두지 않는다. 중계가 죽었거나 모든 경로가 실패하면 Alertmanager의 Telegram 전송이 실패하고 `AlertmanagerTelegramFailing`(P2)이 이미 울린다. 중계의 지표나 알림은 원인을 더 나눠 줄 뿐이고, 그 알림도 같은 중계로 가야 하므로 새 전달 길이 아니다. systemd가 실패한 중계를 5초 뒤 다시 띄운다. 어느 경로가 실패하는지는 journald의 로그 줄에 있다.
- 단위: `User=hlobs`, `127.0.0.1:18081`, `MemoryMax=50M`(판단(모델 아님): 디버그 빌드의 시작 직후 RSS 8.6 MB를 이 PC에서 잼, 요청 중의 값은 재지 않음), U18의 재시작·격리 설정, 쓰는 디렉터리 없음. 설치 순서는 Alertmanager보다 먼저(§8).
- 새 외부 crate: `rcgen`(dev 전용). 시험 CA와 `api.telegram.org` 인증서를 시험 때 만든다. 개인 키는 커밋할 수 없고(`secret_scan.sh`), `openssl` 명령에 기대면 CI 호스트의 도구에 기댄다. 정상 의존성(`axum`, `reqwest`, `tokio`, `serde_json`, `alert-direct`)은 모두 작업 공간에 이미 있다.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: 중계 자신의 지표. 어느 경로가 실패하는지는 대시보드에 없고 로그에만 있다.
- 위험: 중계가 죽으면 `[MON …]` 문자가 모두 실패한다. 보이는 것: Alertmanager의 전송 실패 → `AlertmanagerTelegramFailing`(P2), 대시보드에서만. 직접 알림(`[MD P1]`, `[OMS P1]`, `[WATCH P1]`)은 중계를 거치지 않으므로 그대로 온다.
- 위험: 첫 경로가 Telegram이 문자를 받은 뒤 시간 초과되면 다음 경로가 같은 문자를 다시 보낸다(`alert-direct`와 같다: 잃는 것보다 두 번이 낫다).
- 위험: 이 PC의 다른 사용자도 `127.0.0.1:18081`에 보낼 수 있다. 토큰을 알아야 Telegram이 받으므로 새 권한은 아니다. 동시 연결 수의 한도는 없고 `MemoryMax`가 묶는다.
- 위험: Alertmanager가 판 올림 뒤 `sendMessage` 말고 다른 방법(예: `getMe`)을 부르면 404로 거절되고 전송이 실패한다(A-25). 그때도 `AlertmanagerTelegramFailing`이 울린다.
- 소유자가 정할 것: 없음(X4는 정해졌다). 설치는 X1이다.

## 9. 근거

- 시험(`crates/tg-relay`): `forwards_send_message_and_returns_telegram_answer_unchanged`, `a_route_that_times_out_or_refuses_falls_through_to_the_next`, `every_route_down_answers_502_with_ok_false`, `only_post_send_message_is_forwarded`, `no_log_line_or_relay_answer_holds_the_path_token_chat_or_body`, `only_tls_with_a_verified_certificate_for_api_telegram_org_is_used`, `a_redirect_goes_back_unfollowed_and_a_broken_or_oversized_answer_is_502`, `the_listener_takes_loopback_addresses_only`, `the_default_routes_are_alert_directs`, `the_binary_refuses_a_listen_address_that_is_not_loopback`, `tests::the_path_is_send_message_with_a_token`. Telegram은 loopback `http-fake` 앞의 TLS 종단(시험 때 만든 CA의 `api.telegram.org` 인증서)이다.
- 배치 검사: `alertmanager::api_url_is_the_relay_inside_each_telegram_config_only`, `units::the_relay_listens_on_its_one_loopback_address`, `units::the_relay_is_a_stack_unit_with_its_design_cap`, `units::the_relay_binary_is_in_the_install_map`.
- 손으로 한 변이: 중계의 가드(`https_only`, 리다이렉트, 답 한도, 질의, 방법, 본문 한도, 답 오류 뒤 다음 경로, `ok: false`, 로그의 경로, 루프백, 오류 종류, 토큰 글자, 바이너리의 루프백)와 검사의 가드(R11 셋, U8 둘, U14 여섯, U6, 스택 목록)를 하나씩 없애면 위 시험 중 하나가 실패한다. 잡지 못한 것: 시험 루트를 시스템 루트에 더하는 것(`tls_certs_only` → `tls_certs_merge`, 시험의 CA는 어느 시스템 저장소에도 없으므로 같음)과 `no_proxy`(시험 프로세스의 환경을 바꿔야 함).
- 파일럿: 2026-12-01 12:0x UTC부터 사용자 단위의 파이썬 중계가 `[MON P2] MdobsDeliveryTest`를 Telegram에 전달했다(저장소 밖).

## 10. 재검토 조건

- Alertmanager의 판을 올릴 때(알림기가 부르는 방법이나 URL 모양이 바뀌는지, A-25).
- Telegram의 고정 주소가 바뀔 때(`alert-direct`의 `TELEGRAM_FALLBACK_IP`).
- 네트워크 원인이 풀려 DNS 경로가 될 때(중계는 남겨도 첫 경로가 그것이다).
- 바깥 dead-man(Q1)이나 둘째 채널(D3)이 정해질 때.
