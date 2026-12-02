# ADR-043 실패한 일일 작업의 알림: `OnFailure=` 처리기가 Alertmanager에 `DailyJobFailed`(P2)

상태: 채택 (2026-12-03).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §3, §4, §4.1, §8, §9, §12.5, §13.7. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사, 일일 작업 잠금, "단위 상태를 내보내는 것이 없다"), [ADR-042](ADR-042-alertmanager-telegram-relay.md)(Alertmanager → `tg-relay` → Telegram). 소유자 결정: "명령 고치는 PR 하나 텔레그램 알리는 PR 1개"(2026-12-03, DM; 스펙 `.scratch/obs-job-failed-alert/spec.md`). 앞의 PR(#78)이 매일 확인 명령을 `systemctl list-units --failed …`로 고쳤고, 이 결정이 둘째다.

## 1. 문제와 발생 가능한 실패

- 일일 작업 넷(봉인 `md-lake-seal@`, 아카이버 `md-archiver@`, 감사 `crypto-lake-audit@`, 내보내기 `oms-export`)의 실패 가운데 어떤 지표도 알림도 내지 않는 것이 있다: 감사의 날짜 하나 쓰기 오류(종료 코드 3), verify 실패(5), 아카이버의 실패나 강제 종료(예: 4 GB 상한. 가장 오래된 날짜부터 만들므로 뒤 날짜가 모두 밀린다), 내보내기의 레이크 쓰기·스키마 오류(1)(운영 문서 §4, §4.1, §13.7).
- 지금 그것들을 보여 주는 것은 D3의 글 패널과 사람이 매일 돌리는 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'`뿐이다. 사람이 돌리지 않은 날의 실패는 다음에 돌릴 때까지 아무도 모른다. ADR-035가 이것을 위험으로 적었다("우리 서비스의 메모리와 단위 상태를 내보내는 것이 없다").

## 2. 일반적으로 만족해야 하는 성질

- 일일 작업이 실패하면 사람이 아무것도 돌리지 않아도 Telegram에 문자가 온다. 문자에 어느 작업인지, 어떻게 끝났는지, 다음에 할 일이 있다.
- 같은 작업이 다음에 성공하면 알림이 풀린다. 실패한 적 없는 작업의 성공(매시 봉인, 하루 24번)은 문자를 만들지 않는다.
- 봉인의 종료 코드 3(자기 잠금을 다른 봉인이 쥠, `SuccessExitStatus=3`)은 성공이다: 알리지 않는다.
- 알림을 보내는 쪽이 실패해도 다른 것을 시작하지 않는다(고리 없음). 그때도 작업 단위는 실패로 남아 매일 확인 명령이 보여 준다.
- 루프백에서만 보낸다. 받아들이는 단위 이름은 네 작업뿐이고, 단위 이름의 글자가 요청 본문을 깨지 못한다.
- 배치 검사가 연결(작업 → 처리기)과 처리기 단위를 고정한다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| `OnFailure=`는 단위가 `failed` 상태에 들어갈 때, `OnSuccess=`는 성공으로 `inactive`에 들어갈 때 나열한 단위를 시작한다. 실패 알림의 흔한 꼴은 `%n`(단위의 전체 이름)을 인스턴스로 받는 템플릿 처리기다 | systemd.unit(5) `OnFailure=`, `OnSuccess=`, 지정자 `%n`; Arch Wiki "systemd", "Notifying about failed services" |
| 인스턴스 이름에 `@`가 들어가도 된다: `daily-job-alert@md-archiver@bybit.service.service`를 `systemd-analyze verify`가 받는다. 같은 줄의 `bogus/x.service`는 `Failed to add dependency …: Invalid argument`로 거부한다. `%I`(이스케이프를 푼 인스턴스)는 `-`를 `/`로 바꾸므로(`systemd-escape --unescape 'md-archiver@bybit.service'` → `md/archiver@bybit.service`) 처리기는 `%i`를 쓴다 | 이 PC의 systemd 259, 임시 사본(운영 문서 §7의 방법), 2026-12-03 |
| Alertmanager의 API v2는 `POST /api/v2/alerts`로 어느 클라이언트의 알림이든 받는다. `endsAt`이 비면 지금 + `resolve_timeout`으로, `startsAt`이 비면 지금(또는 `endsAt`)으로 채운다. 유효하지 않은 알림만 빼고 400을 돌려준다 | alertmanager v0.35.1 `api/v2/api.go` `postAlertsHandler` |
| 한 묶음에 대해 한 번도 알리지 않았고 지금 울리는 알림이 없으면(해소된 알림만) 알리지 않는다(`ReasonDoNotNotify`). 마지막 알림에 울리던 알림이 없었고 지금도 없으면 마찬가지다 | alertmanager v0.35.1 `notify/dedup_stage.go` `needsUpdate`(52~95행) (가정 A-26) |
| 그러나 한 번 알린 묶음에 울리는 알림이 있으면, 해소 문자를 보내는 수신자(`send_resolved: true`)는 묶음의 해소된 알림 집합이 마지막 알림의 것에 들지 않을 때마다 다시 알린다(`IsResolvedSubset`). 해소된 알림도 묶음에 들어가고(`insert`) `flush`가 울리는 알림과 함께 보낸다. 그래서 같은 묶음의 다른 단위의 해소가 문자를 만든다 | alertmanager v0.35.1 `notify/dedup_stage.go` `needsUpdate`, `dispatch/dispatch.go` `insert`·`flush`(리뷰 1, 2026-12-03, 소스 읽음) (A-26) |
| 같은 라벨의 알림이 오면, 새 알림의 `endsAt`이나 `startsAt`이 옛 알림의 구간 안이면 합친다. 합친 결과는 `UpdatedAt`이 늦은 쪽(새 알림)의 사본이고(주석도 그쪽), `startsAt`은 이른 쪽, 새 알림이 해소면 그 `endsAt`(옛 알림도 해소였고 더 늦게 끝났을 때만 옛 값). 구간 밖이면 새 알림이 그대로 들어간다 | alertmanager v0.35.1 `provider/mem/mem.go` `Put`(314~320행 무렵), `alert/alert.go` `Merge`(72~98행 무렵) (A-26) |
| P2 경로(4번 `telegram-p2`)는 해소 문자를 보낸다. 묶음은 최상위 `group_by`(이 결정 전에는 `alertname`과 `venue`). vmalert 규칙의 알림에는 `unit` 라벨이 없다(`deploy/observability/vmalert/`와 `metrics.toml`에서 `unit`을 찾음: 없음, R3이 라벨을 목록의 것으로 묶음) | `deploy/observability/alertmanager/alertmanager.json`, 운영 문서 §10 |
| 스택 단위는 `hlobs`로 돈다. 일일 작업은 root다(잠금, ADR-035) | 운영 문서 §3 |
| 작업 공간에 이미 `serde_json`과 loopback 가짜 HTTP 서버 `http-fake`가 있다 | `Cargo.lock`, `crates/http-fake` |

## 4. 필수 조건과 선택 조건

필수: 네 작업의 실패마다 알림 하나, 다음 성공에 해소, 봉인 종료 코드 3은 알리지 않음, 처리기의 실패가 다른 단위를 시작하지 않음, 루프백만, 단위 이름 검사, JSON은 값으로 만듦, 재시도의 총 시간 한도, `hlobs`·작은 `MemoryMax`·시간 제한·루프백만의 네트워크·격리, 설치 지도, 배치 검사, CI의 처리기 시험. 선택: 일일 작업의 역사를 보여 주는 화면이나 지표.

## 5. 대안

- 가. `OnFailure=`/`OnSuccess=` 처리기(템플릿, 인스턴스 = `%n`)가 Alertmanager의 API에 알림을 직접 올린다.
- 나. 단위 상태를 지표로 내보낸다(node_exporter의 systemd 수집기나 텍스트 파일)와 vmalert 규칙.
- 다. 처리기가 Telegram에 직접 보낸다(`alert-direct`).
- 처리기의 꼴: 가-1 `curl`을 부르는 셸 스크립트(`/usr/local/lib/hl-oms-obs/`, `crypto-lake-audit.sh`처럼), 가-2 이 작업 공간의 작은 Rust 실행 파일.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 부품이 늘지 않음(Alertmanager와 P2 경로가 이미 있음); 묶음·반복·침묵·해소를 Alertmanager가 그대로; 실패한 그 순간에 알림 | Alertmanager가 죽으면 문자가 없고 `tg-relay`가 죽으면 늦음(둘 다 매일 확인 명령으로 남음); Alertmanager가 다시 시작되면 울리던 알림을 잃음; 처리기 자신의 실패는 알리지 못함 | 단위 둘, 작은 프로그램 하나, 검사 하나 |
| 나 | 실패 역사가 지표로 남음; 화면에 그릴 수 있음 | 내보내는 것이 죽으면 조용함(그것의 생존 규칙이 또 필요); 긁는 간격만큼 늦음; 실패에서 성공까지가 긁기 사이면 놓침 | 설치·긁기·생존 관리할 구성 요소 하나, 단위마다 규칙 |
| 다 | Alertmanager가 죽어도 감 | 묶음·반복·침묵·해소를 따로 만들어야 함; 비밀 파일을 `hlobs`가 하나 더 읽어야 함; `[MON …]`과 다른 머리말 | 직접 알림 설정 하나 |
| 가-1 | 파일 하나 | CI에서 돌리려면 호스트의 `curl`·`date`·`sh` 판에 기댐(재시도 플래그 `--retry-all-errors`는 curl 7.71부터); JSON을 글자로 이어 붙임; 시험에서 시계를 줄 수 없음 | 시험 도구를 따로 |
| 가-2 | 시험이 시계와 `systemctl show`의 출력을 넣어 줌; JSON을 값으로 만듦; 루프백 확인이 코드에 | 설치 때 빌드 한 번 더(`tg-relay`와 같은 방법) | crate 하나(의존성은 `serde_json`뿐) |

## 7. 선택과 이유

가와 가-2. 나는 구성 요소와 규칙을 더하는데 얻는 것(역사)은 이 문제(실패를 사람이 바로 앎)에 필요하지 않다. 다는 Alertmanager가 이미 하는 묶음·침묵·해소를 다시 만든다. 셸 스크립트(가-1)는 파일이 가장 작지만 CI에서 시험하려면 호스트 도구의 판에 기대고 시계를 넣을 수 없다. Rust 실행 파일은 배치 검사가 명령 한 줄로 고정할 수 있고, 시험은 loopback `http-fake`와 주입한 시계로 돈다.

- 구현 위치: `crates/daily-job-alert`(`src/lib.rs`의 `run`, `src/main.rs`), `deploy/observability/systemd/daily-job-alert@.service`·`daily-job-resolve@.service`, 네 작업 단위의 `[Unit]`, `install.toml`의 `[[binary]]`와 단위 둘, D3의 글 패널, 배치 검사 U25(`crates/xtask/tests/deploy/units.rs`)와 G6.
- 연결: 네 작업 단위마다 `[Unit]`에 `OnFailure=daily-job-alert@%n.service`와 `OnSuccess=daily-job-resolve@%n.service`가 한 줄씩. 처리기 둘은 같은 프로그램을 방식만 바꿔 돌린다: `ExecStart=/usr/local/bin/daily-job-alert --alertmanager 127.0.0.1:9093 fire %i`(`resolve %i`). 처리기에는 `OnFailure=`·`OnSuccess=`가 없다.
- 동작: 명령 줄이 정확히 `--alertmanager <주소> fire|resolve <단위>`가 아니거나, 주소가 루프백이 아니거나, 단위가 `md-lake-seal@<v>.service`·`md-archiver@<v>.service`·`crypto-lake-audit@<v>.service`(`<v>`는 `[a-z0-9_-]+`)·`oms-export.service`가 아니면 종료 코드 2로 멈추고 아무것도 읽거나 보내지 않는다. `fire`는 `/usr/bin/systemctl show -p Result -p ExecMainStatus -- <단위>`를 읽는다(읽지 못하거나 값이 소문자 낱말·숫자가 아니면 "읽지 못함"이라 쓰고 그래도 보낸다). 알림 하나: 라벨 `alertname="DailyJobFailed"`, `severity="P2"`, `unit="<단위>"`, 거래소 템플릿이면 `venue="<v>"`(내보내기는 없음). `summary`는 무슨 작업이 실패했는지, `Result`와 종료 코드(`Result=exit-code`일 때만 "종료 코드". 다른 `Result`(`signal`, `oom-kill`, `timeout` …)면 `ExecMainStatus=<값>`: 신호 번호일 수 있다. `Result=success`면 실행 없이 의존 실패(마운트, `Requires=`)로 시작된 것이므로 "작업이 돌지 못함"과 `systemctl status <단위>`), `journalctl -u <단위>`, 아카이버는 §4의 더 높은 상한으로 한 번 돌리기, 감사·내보내기는 종료 코드 표(§4.1, §13.7). `startsAt` = 지금, `endsAt` = 지금 + 26시간(판단(모델 아님): 하루 주기보다 길어 매일 실패하는 작업은 계속 울리고, 아무도 고치지 않고 다시 돌지도 않으면 저절로 끝난다). `resolve`는 같은 라벨에 `startsAt` = `endsAt` = 지금, `summary`는 "다시 성공". 시각은 벽시계(Alertmanager가 자기 벽시계와 비교한다. 시계가 뒤로 가면 그만큼 앞선 시각이 된다), 밀리초까지의 RFC 3339 UTC.
- 보내기: `POST /api/v2/alerts`, HTTP/1.1, `Connection: close`, 상태 줄만 읽는다. 2xx만 성공. 그 밖의 상태, 연결 거부, 시간 초과는 2초 뒤 다시: 시도 넷, 시도마다 5초, 모두 30초 안(판단(모델 아님), `Retry::DEFAULT`). 그 안에 받지 않으면 종료 코드 1. 재시도의 한도는 단조 시계로 잰다.
- 처리기 단위: `Type=oneshot`, `User=hlobs`, `TimeoutStartSec=90`(D-Bus의 기본 25초 + 보내기 30초보다 길게, 판단(모델 아님)), `MemoryMax=32M`(판단(모델 아님): 이 PC에서 처리기 최대 RSS 2.3 MB, 그 `systemctl show` 7.9 MB를 잼), `IPAddressDeny=any`, `IPAddressAllow=localhost`, `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, 쓰는 곳 없음, `EnvironmentFile=` 없음. `Restart=`도 없다: 한 번의 실행 안에서 다시 시도한다.
- 해소: 알림을 `unit`으로도 묶는다(최상위 `group_by` = `alertname`, `venue`, `unit`). 그러면 작업마다 묶음이 따로다. Alertmanager는 해소된 알림만 있는 묶음, 그리고 한 번도 알리지 않은 묶음에 문자를 보내지 않는다(§3). 그래서 매시 봉인의 성공(하루 24번)과 실패한 적 없는 작업의 성공은 문자를 만들지 않고, 실패를 알린 작업의 다음 성공만 `[MON P2] DailyJobFailed … 해소`를 만든다. `alertname`과 `venue`로만 묶으면 이것이 깨진다(§3의 `IsResolvedSubset`): 아카이버의 알림이 울리는 동안 같은 거래소의 봉인 성공이 보낸 해소가 그 묶음에 들어가고, 해소 집합이 바뀔 때마다(봉인, 감사, 다음 봉인 …) 실패한 적 없는 봉인에 대해 `(해소) 레이크 봉인 다시 성공` 문자가 간다. vmalert 알림에는 `unit` 라벨이 없으므로 그 묶음과 문자는 그대로다. 이것이 틀리면(A-26) 성공마다 해소 문자가 온다: 설치(X1) 때 확인한다.
- 경로와 억제: `DailyJobFailed`는 P2이고 4번 경로(`telegram-p2`, 해소 문자 있음)로 간다. `alertmanager.json`에서 바뀐 것은 최상위 `group_by`에 더한 `unit` 하나이고(위 해소), R10의 `GROUP_BY`와 운영 문서 §10을 함께 고쳤다(스펙 9). 경로 표는 그대로다. 새 억제 규칙은 없다. 수집기 억제 규칙의 이름 패턴(`Md.*|LakeSealLag|LakeDiskDaysLeft.*`)에 걸리지 않는다. `OmsDown`이 울리는 동안 내보내기가 종료 코드 3(OMS가 답하지 않음)으로 실패하면 둘 다 온다: 받아들인다(원인은 하나지만 내보내기 쪽은 날짜가 밀렸다는 다른 사실이다).
- 배치 검사 U25: 네 작업마다 `[Unit]`의 `OnFailure=`·`OnSuccess=`가 정확히 위의 값으로 한 번씩, 처리기 이름(`daily-job-alert@`, `daily-job-resolve@`)은 그 두 줄과 처리기 자신의 `ExecStart=`에서만 나옴(다른 단위, 다른 키, `[Service]`의 같은 키는 실패), 처리기마다 명령 한 줄이 위의 값 그대로이고 다른 `Exec*` 줄이 없음, `Type=oneshot`·`TimeoutStartSec=90`·`TimeoutSec` 없음·`IPAddressDeny=any`·`IPAddressAllow=localhost` 한 번씩, `OnFailure=`·`OnSuccess=` 없음. 그리고 U2(처리기는 타이머 없는 oneshot이어도 됨), U6(32M), U14(`[[binary]]`와 단위 파일, 처리기의 프로그램은 `[[binary]]`의 `dst`), U15(`hlobs`), U17(명령 줄의 `%i`), U18(격리 넷, 쓰는 곳 없음, 다른 단위에 묶이지 않음), G6(D3 글 패널이 `[MON P2] DailyJobFailed`와 매일 확인 명령을 담음)이 처리기를 덮는다.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: 일일 작업의 실패 역사(지표). Telegram의 문자와 `journalctl`에만 남는다.
- 위험: Alertmanager가 죽어 있으면 문자가 오지 않는다. 처리기는 30초 안에 포기하고 실패로 끝나며(종료 코드 1) 아무것도 시작하지 않는다(실패한 처리기는 매일 확인 명령의 패턴 밖이다: `systemctl list-units --failed 'daily-job-*'`).
- 위험: Alertmanager는 살아 있고 `tg-relay`가 죽어 있으면 Alertmanager가 알림을 받으므로 처리기는 성공으로 끝난다(실패한 처리기 없음). Alertmanager는 전송이 성공해야 알림 기록을 남기므로 묶음 간격마다 다시 보내 보고, 문자는 중계가 돌아온 뒤 늦게 온다(알림이 아직 울리는 동안).
- 두 경우 모두 작업 단위는 실패로 남으므로 D3의 명령 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'`가 재부팅이나 그 작업의 다음 성공까지 그것을 보여 준다. Alertmanager가 죽은 것은 `ObsComponentDown`, `tg-relay`가 죽은 것은 `AlertmanagerTelegramFailing`으로 대시보드에만 보인다(둘 다 같은 길로 가야 하므로, 운영 문서 §4·§10·§12.5).
- 위험: Alertmanager가 다시 시작되면(재부팅 포함) 울리던 `DailyJobFailed`를 잃는다. Alertmanager는 침묵과 알림 기록만 디스크에 두고, 처리기는 vmalert와 달리 한 번만 올린다. 그 뒤 4시간마다의 되풀이는 없다. 재부팅은 작업 단위의 실패 상태도 지운다. 작업이 다음에 돌 때(정해진 시각, 또는 놓친 실행이면 부팅 때) 여전히 실패하면 다시 알린다.
- 위험: 해소 처리기가 실패하면 알림은 `endsAt`(26시간)까지 울린다. 그동안 4시간마다 같은 문자가 되풀이된다. 다음 성공이 다시 해소한다.
- 위험: 봉인이 종료 코드 3(사람이 돌린 봉인이 잠금을 쥠)으로 끝나도 성공이라 해소가 간다. 그 시간의 일은 다음 봉인이 한다.
- 위험: `systemctl show`가 `hlobs`에게 막히거나(D-Bus 정책) 늦으면 문자에 `Result`와 종료 코드가 없다(알림은 간다).
- 위험: 단언(`AssertPathIsMountPoint=`, 내보내기)이 실패하면 systemd는 `OnFailure=`를 시작하지 않는다(리뷰 1, systemd `job.c`, 돌려 보지 않음): 알림도 `list-units --failed`도 없다. 저널이 마운트되지 않은 날은 OMS·워처의 P1 알림이 보인다(운영 문서 §13.7).
- 위험: systemd가 처리기를 시작하지 못하면(예: 설치하지 않은 처리기) 알림이 없다. 설치 순서(§8)가 처리기를 작업의 타이머보다 먼저 넣는다.
- 소유자가 정할 것: 없음(스펙이 정했다). 설치는 X1이다. 설치 뒤 한 번 `systemctl start daily-job-alert@oms-export.service.service`로 `[MON P2] DailyJobFailed`가 오는지, `systemctl start daily-job-resolve@oms-export.service.service`로 해소가 오는지 본다.

## 9. 근거

- 시험(`crates/daily-job-alert/tests/alert.rs`, loopback `http-fake`가 Alertmanager): `a_failed_venue_job_posts_daily_job_failed_with_its_venue`, `each_venue_template_gets_its_venue_label`, `a_failed_export_posts_without_a_venue_label`, `a_kill_or_timeout_is_named_by_its_result`, `a_failure_whose_result_is_still_success_says_the_job_did_not_run`, `an_unreadable_unit_state_still_posts_the_alert`, `a_resolve_posts_the_same_labels_ending_now`, `a_bad_unit_name_posts_nothing_and_is_refused`, `only_a_loopback_alertmanager_and_known_modes_are_accepted`, `alertmanager_errors_are_retried_a_bounded_number_of_times_then_fail`, `a_down_or_hung_alertmanager_ends_within_the_total_bound`, `the_default_retry_fits_the_handler_units_start_timeout`, `the_binary_resolves_against_a_loopback_alertmanager`, `the_binary_refuses_a_bad_unit_or_address_with_exit_2_and_posts_nothing`, `the_binary_gives_up_on_a_dead_alertmanager_with_exit_1`.
- 배치 검사(`crates/xtask/tests/deploy/units.rs`, `grafana.rs`, `alertmanager.rs`): `alertmanager::the_routes_send_watchdog_p1_p2_where_they_belong`(`unit` 없는 `group_by`는 R10), `units::each_daily_job_names_the_two_handlers_once_with_its_full_name`, `units::no_other_unit_names_the_handlers`, `units::a_handler_starts_nothing_on_its_own_end`, `units::a_handler_posts_to_the_loopback_alertmanager_only`, `units::the_handlers_are_bounded_sandboxed_oneshots_of_hlobs`, `units::the_handler_binary_and_units_are_in_the_install_map`, `grafana::the_system_dashboard_has_the_failed_jobs_text_panel`.
- 손으로 한 변이: 처리기의 가드(루프백, 거래소 글자, 빈 거래소, 템플릿, `Result` 글자, 2xx, 시도 수, 시도마다의 시간, 26시간, 플래그 이름, 내보내기의 거래소 없음)와 검사의 가드(U25의 연결 값·처리기 이름 찾기·명령 한 줄·설정·처리기의 연결 없음, U2 예외, U14·U15·U18·U6의 처리기)를 하나씩 없애면 위 시험 중 하나가 실패한다. 없애도 시험이 통과한 가드 셋(숫자 글자 검사, 총 시간이 지난 뒤의 `break`, `[Unit]` 밖의 연결 검사)은 다른 코드가 같은 일을 해서 지웠다.
- `systemd-analyze verify`(이 PC, systemd 259, 임시 사본): 네 작업과 처리기의 인스턴스(`daily-job-alert@md-archiver@bybit.service.service` 등)에 아무 줄도 없음.

## 10. 재검토 조건

- Alertmanager의 판을 올릴 때(해소만 있는 묶음을 알리지 않는지, A-26).
- 일일 작업을 더하거나 이름을 바꿀 때(처리기의 단위 목록과 U25의 작업 목록).
- 바깥 dead-man(Q1)이나 둘째 채널(D3)이 정해질 때(Alertmanager가 죽은 동안의 실패를 알릴 길).
- 단위 상태를 지표로 내보내기로 할 때(그때 이 처리기는 남거나 규칙으로 바뀐다).
