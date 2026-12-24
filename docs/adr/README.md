# 설계 결정 기록

정합성, 데이터 유실, 외부 효과, 동시성, 보안, 가용성, 성능, 큰 변경 비용에 영향을 주는 결정이다.
각 기록은 같은 열 개 절로 구성된다: 문제와 실패, 일반적으로 만족해야 하는 성질, 이번 프로젝트의 제약, 필수·선택 조건,
대안(가장 단순한 것 포함), 비교, 선택과 이유, 포기한 것과 남은 위험, 근거, 재검토 조건.

비교표의 값은 측정값, 예상값, 정성 판단을 구분해 적었다. 점수는 쓰지 않는다. 필수 조건을 만족하지 않는 대안은 비교에서 제외하고 그 이유를 적었다.

| 기록 | 결정 | 영향 범위 |
|---|---|---|
| [ADR-001](ADR-001-lmax-scope.md) | LMAX에서 따르는 것과 단순화한 것 | 전체 구조 |
| [ADR-002](ADR-002-deterministic-core.md) | 코어는 I/O·시계 없이, 시간과 설정은 입력으로 | 코어, 시험 가능성 |
| [ADR-003](ADR-003-journal-record.md) | 저널 기록 = 입력 + 결정된 이벤트 | 복구, 버전 호환 |
| [ADR-004](ADR-004-commit-gate.md) | 내구화 뒤에만 응답·전송·공개 | 정합성, 지연 |
| [ADR-005](ADR-005-unknown-outcome.md) | 결과 불명 전송은 재전송하지 않고 증거로 해소 | 외부 효과 |
| [ADR-006](ADR-006-idempotency.md) | 멱등성 키 = (전략, 키) + 절대 만료 시각 | 중복 방지 |
| [ADR-007](ADR-007-order-state.md) | 주문 단계는 증거 수준, 포지션은 체결 키로만 | 주문 상태 |
| [ADR-008](ADR-008-risk-reservation.md) | 잠재 체결을 포함한 수량 구간 예약 | 리스크 |
| [ADR-009](ADR-009-numeric.md) | 1e-8 고정소수점, 십진 문자열 | 수치 |
| [ADR-010](ADR-010-overload-storage.md) | 큐 셋과 종류별 과부하 동작, 저장 실패는 정지 | 과부하 |
| [ADR-011](ADR-011-file-format.md) | 파일 형식, 꼬리와 중간 손상의 구분, 버전 | 영속화 |
| [ADR-012](ADR-012-threads-crates.md) | 커밋 스레드 분리(측정), 채택하지 않은 최적화 | 성능 |
| [ADR-013](ADR-013-availability.md) | 단일 인스턴스, 수동 복구 | 가용성 |
| [ADR-014](ADR-014-reconciliation.md) | 무상태 대조기, 구간 포지션 검사 | 복구 |
| [ADR-015](ADR-015-api-trust.md) | Unix 소켓 둘, 읽기 전용 대시보드 | 보안 |
| [ADR-016](ADR-016-observability.md) | 읽기 모델 기반 관측, 판정 종류 표시 | 운영 |
| [ADR-017](ADR-017-hyperliquid-gateway.md) | Hyperliquid 게이트웨이를 직접 구현, 공백은 보수적으로 | 거래소 |
| [ADR-018](ADR-018-margin-rules.md) | 증거금 규칙: 계좌 레버리지 검사, 감소 전용 상태, 거래소 설정 확인(구현됨. 실제 거래소 미확인) | 리스크 |
| [ADR-019](ADR-019-market-conn-slots.md) | 시세 레코드의 시장은 conn_id 구간으로 정한다(Bybit 프레임에 시장이 없음) | 시세 |
| [ADR-020](ADR-020-md-archiver-input-rules.md) | 아카이버가 계약에 없는 다섯 곳(종목정보 응답, 전날 상태, 완료 표시, 보존, update_id 메타데이터)을 정하는 방법 | 시세 |
| [ADR-021](ADR-021-venue-gateway-trait.md) | 게이트웨이 trait 하나와 구동기 하나, 지금 쓰는 네 가지만(동작 변화 없음) | 거래소 |
| [ADR-022](ADR-022-wire-id-form.md) | 거래소마다 고객 주문번호 형식(16진수 32자리, base32 27자)을 따로 두고 상태 API도 그 형식으로 | 거래소 |
| [ADR-023](ADR-023-venue-made-executions.md) | 펀딩·거래소가 만든 포지션 변경·분류 못 한 실행을 저널에 따로 기록하고 불일치로 막음, 기록 스키마 2 | 거래소 |
| [ADR-024](ADR-024-absence-count-and-market-ref.md) | 부재 판정의 "없음" 횟수(Bybit 2), Bybit 만료는 게이트웨이가 recv window로 강제, 새 주문의 market_ref | 거래소 |
| [ADR-025](ADR-025-journal-tail.md) | OMS 밖에서 저널을 읽는 법: 잠금 없이 내구화 번호까지, 이벤트 필드 표를 시험으로 인코더와 맞춤 | 운영 |
| [ADR-026](ADR-026-observability-projector.md) | 저널을 따라 읽어 VictoriaMetrics·VictoriaLogs로 내보내는 별도 프로젝터, 저장소가 받은 줄까지만 커서, 죽은 OMS의 미확정 줄(ADR-016 §8을 대신함) | 운영 |
| [ADR-027](ADR-027-trading-export.md) | 저널에서 레이크 거래 테이블(orders·fills·events)을 내구화된 기록, 완결된 날짜만, 바뀐 파일만 쓰기 | 운영 |
| [ADR-028](ADR-028-bybit-gateway.md) | Bybit 게이트웨이: 0600 자격 파일, 서명, 키 거부 비재시도, 읽기만 하는 시작 확인과 IP 확인(만드는 중) | 거래소 |
| [ADR-029](ADR-029-oms-direct-alerts.md) | OMS 직접 알림: 공개된(내구화된) 상태만 읽는 노드 안의 평가 스레드, 지나가는 상태의 유예 30초, 치명 알림과 종료 전 전송(ADR-016 §8의 "알림이 없다"를 대신함) | 운영 |
| [ADR-030](ADR-030-kill-switch-holds.md) | 킬 스위치와 운영자가 푸는 보류: 저널에 남는 래치와 `clear_hold`, 내구화된 명령이 시작하는 확인 루프, 킬 마커, 전략 연결 감시, 모니터링 게이트(U18b1·U18b2 구현, U18b3~4 남음) | 리스크 |
| [ADR-031](ADR-031-watcher.md) | 독립 워처: 문서(ADR-011, C-TAIL)만으로 쓴 저널 읽기, 의존성·소스를 보는 CI 스크립트로 OMS와 코드를 나누지 않음을 매번 확인, 커서 없이 시작마다 재생(U19a1 구현, 검사는 U19a2~9) | 운영 |
| [ADR-032](ADR-032-watcher-kill-and-alerts.md) | 워처의 직접 알림 `[WATCH P1]`(자기 송신기, PR #3 규칙)과 자기 킬: OMS가 10초 조용하면 킬 마커, `watcher_kill`(안 되면 그 단위 하나만 `systemctl stop`), 그 뒤 자기 키로 일괄 취소 루프(ADR-031의 "파일을 쓰지 않는다"를 고침; U19b1a~U19b3d 구현) | 운영 |
| [ADR-033](ADR-033-repository-standards.md) | 저장소 표준: main 잠금(ruleset), 검사를 바꾸는 변경은 소유자 확인(`tools/ci/owner_review.sh`, 1부 구현), 구조 규칙·lint·리뷰 규칙 문서(2~4부) | 개발 과정 |
| [ADR-034](ADR-034-bybit-rsa-keys.md) | Bybit RSA 서명 키: 자격 파일의 `rsa_private_key`(PKCS#8 PEM 글, `api_secret`과 정확히 하나), crate마다 서명기 하나(HMAC은 hex, RSA는 base64), PKCS#1·암호화된 PEM은 변환 명령을 적어 거부, 서명 실패는 보내지 않음(워처와 OMS, 2026-11-25 구현) | 거래소 |
| [ADR-035](ADR-035-observability-deployment-files.md) | 관측 스택과 시세 단위의 배치 파일: `deploy/observability/`의 파일만(설치 없음), 수집기의 재시작·보호 설정과 `trading.slice`, 거래소마다 템플릿과 일일 작업 잠금, 매시 5분 봉인·4G 아카이버, xtask 통합 시험 `tests/deploy`의 배치 검사 | 운영 |
| [ADR-036](ADR-036-oms-deployment-files.md) | OMS·워처·프로젝터·내보내기의 배치 파일: OMS는 `Restart=no`에 `[Install]` 없음(모든 시작은 사람), 워처는 부팅 때 활성화하고 OMS와 같은 사용자, polkit 규칙으로 `oms-node.service`의 `stop`만, 저널 마운트 확인, `/var/lib/hl-oms`의 킬 마커, 배치 검사 U20~U24 | 운영 |
| [ADR-037](ADR-037-oms-alert-rules.md) | OMS·프로젝터·저널 알림 규칙: 저널 남은 일수 7·2일과 5분 부재, 거래 거래소마다 `OmsDown`·`ProjectorDown`, 보류 알림 등급 넷(래치 곧바로, `unmonitored` 2분, 지나감 5분, 운영자 P3; 둘째와 셋째는 OMS가 살아 있을 때만), `ProjectorDown` 억제 규칙, OMS 장애 동안 시세 알림은 막지 않음, 배치 검사 R12·R13 | 운영 |
| [ADR-038](ADR-038-watcher-alerts-trading-dashboards.md) | 워처 알림 규칙과 대시보드: 거래 거래소마다 `WatcherDown`, 킬·빚진 정지·불일치·거절된 키는 곧바로 P1, 키 남은 날 14일 P2, `OmsDown`이 따라 나빠지는 워처 P2 셋을 억제, D1 거래(한도와 거리, 열린 알림은 `ALERTS`)와 D4 사건 타임라인, 매일 확인에 `oms-export*`, 배치 검사 G10 | 운영 |
| [ADR-039](ADR-039-oms-watcher-joint-tests.md) | OMS·워처 합동 프로세스 시험: `oms-node`의 통합 시험 `tests/joint.rs`(기능 `joint` = `failpoints`, `required-features`), 두 실제 바이너리를 상태가 있는 가짜 Bybit 하나와 가짜 Telegram·VictoriaMetrics·`systemctl`에 loopback으로, `xtask joint`가 워처 시험 빌드와 `omsctl`을 빌드·복사하고 N번 돌리며 고아 프로세스를 검사, `verify`의 기본 묶음 `joint` | 개발 과정 |
| [ADR-040](ADR-040-w1-during-a-kill.md) | 킬 동안의 W1: 저널에 킬 래치가 있는 동안 워처의 W1은 거래소에 없는 주문(`missing_at_venue`)을 차이로 보지 않는다(OMS의 킬이 모든 주문을 취소하고 링크가 끊긴 동안 저널은 닫힘을 모름; 합동 시험의 발견). 다른 W1 종류와 W2~W4는 그대로 | 운영 |
| [ADR-041](ADR-041-readers-learn-the-first-hour-from-seal-logs.md) | 읽는 쪽은 봉인의 첫 시간(F7)을 가장 이른 봉인 기록에서 안다: 그 앞 시간의 열린 파일은 아카이버의 날짜를 막지 않고 `lake_seal_lag_hours`로 세지 않는다. 봉인 기록이 없으면 모두 센다. 저장 형식과 레이크 계약은 그대로 | 시세 |
| [ADR-042](ADR-042-alertmanager-telegram-relay.md) | Alertmanager의 Telegram 전송: Alertmanager의 `api_url`은 `127.0.0.1:18081`의 중계 `tg-relay`이고, 중계는 `POST /bot<token>/sendMessage`만 `alert-direct`의 두 경로(DNS, 고정 주소)로 TLS 검증과 함께 보내며 Telegram의 답을 그대로, 경로가 모두 실패하면 502(`ok: false`)를 돌려준다. 로그에 경로·토큰·본문 없음, 중계 자신의 지표 없음, 배치 검사 R11·U8·U14 | 운영 |
| [ADR-043](ADR-043-daily-job-failed-alert.md) | 실패한 일일 작업의 알림: 봉인·아카이버·감사·내보내기 단위의 `OnFailure=`/`OnSuccess=`가 `daily-job-alert@%n`/`daily-job-resolve@%n`을 시작하고, 처리기(crate `daily-job-alert`)가 루프백 Alertmanager에 `DailyJobFailed`(P2, 26시간)를 올리거나 해소한다. 네 작업 이름만 받음, 재시도 30초 안, 처리기에는 연결 없음(고리 없음), 배치 검사 U25·G6 | 운영 |
| [ADR-044](ADR-044-market-data-dashboards-health-and-data.md) | 시세 대시보드 둘: D2는 수집 감시만(거래소·시장·채널·연결별, 종목은 가장 나쁜 20개 표), 새 D5는 시세 데이터(모든 종목의 `topk`·`bottomk` 표, 종목 변수에 All 없이 고른 종목의 선, 깊이는 `orderbook.50` 한 책의 상위 10·50단 합). 배치 검사 G8(D1~D5)과 G11(규모 규칙) | 운영 |
| [ADR-045](ADR-045-daily-job-metrics-and-pipeline-dashboard.md) | 일일 작업 처리기(`daily-job-alert`, 필수 `--vm 127.0.0.1:8428`)가 알림 뒤 `systemctl show`의 결과·걸린 시간·메모리 최대치와 상한·CPU를 `daily_job_*` 게이지로 VictoriaMetrics에 올리고(못 올리면 종료 코드 1), vlogs 기록 규칙이 수집기 오류 줄을 `md_collector_error_lines_5m`으로 남긴다. 새 D6(하루 데이터 파이프라인: 계보, 작업 표, 하루치 양, 감사), D3에 오류 줄. 배치 검사 U25·G8(D1~D6)과 로그 기록 규칙의 목록 | 운영 |
| [ADR-046](ADR-046-archiver-content-metrics-and-daily-goal-alert.md) | 아카이버(`--vm 127.0.0.1:8428`, 단위는 루프백만)가 날짜를 확정할 때마다 그 날짜의 내용 지표(표별 행 수, gap 종류별 행 수, 중복으로 뺀 행, 짝 없는 버림, 채널별 L0 크기, 시장·종목별 체결 수와 가격 폭, 뒤집힌 호가)를 날짜 끝 시각으로, 실행 끝에 어디까지 만들었나와 기다리는 날짜 수를 VictoriaMetrics에 올린다(못 올리면 확정은 그대로, 종료 코드 1). 하루 목표 알림 `LakeDailyIncomplete`(P2, 어제가 12:00 KST까지 L1에 없음), 기준선 기록 규칙(메시지 크기 7일, 스프레드 하루 중앙값), D6의 단계별 신선도와 날짜별 내용, D2·D5의 기준선 패널. 배치 검사 U26·R6·G8·G11 | 운영 |
| [ADR-047](ADR-047-collector-host-memory-and-cpu.md) | 시세 수집기가 `slow_ms`마다 자기 cgroup의 메모리(지금, 상한, 최대치)와 CPU 시간, 이 PC의 메모리·스왑·1분 부하·모드별 CPU 시간을 `/proc`에서 읽어 올린다(읽지 못한 값은 뺌, node_exporter 없음). `ObsMemoryNearCap`에 수집기, `HostMemoryLow`(P2)·`HostSwapHigh`(P3), D3의 수집기 메모리·CPU·이 PC 패널. Grafana의 `/metrics`는 끄고 긁지 않는다. 배치 검사 R9·G2·G8 | 운영 |
| [ADR-048](ADR-048-archiver-writes-each-hour-when-complete.md) | 아카이버가 토픽의 행을 시간마다, 남은 레코드(1차 읽기가 파일마다 남은 레코드의 가장 이른 시간을 적음)와 아직 적용하지 않은 시간 시작이 그 시간에 행을 더할 수 없게 되는 즉시 정렬해 쓰고 버린다. 호가·체결·시세, 작은 채널의 날짜 파일도 시간 순서로. 체결 ID는 끝까지 둠. `--threads` > 1이면 같은 파일의 앞 토픽이 그 시간을 넘긴 뒤에만 씀. 바이트·확정·지표는 그대로(골든 해시), 실패 의미도 그대로 | 시세 |
| [ADR-049](ADR-049-stall-cause-in-the-alert.md) | `VmalertIterationMissed`는 규칙 그룹이 몇 개 놓쳤든 알림 하나이고, 문구의 `query`가 이 PC가 멈춘 원인(메모리·디스크·CPU·이 PC가 아님·모름)과 남은 메모리 최저, 강제 종료 수를 적는다. 수집기가 커널의 PSI와 OOM 강제 종료 수를 `host_pressure_stall_seconds_total`·`host_oom_kills_total`로 올린다. D3 패널. 배치 검사 R1·R3·R4·R9가 문구 속 질의도 보고 R7이 알림을 고정한다 | 운영 |
| [ADR-050](ADR-050-account-event-subscription.md) | 전략의 계좌 사건 구독: 거래 소켓의 `subscribe_account`가 그 전략에 관련된 펀딩, 거래소 포지션 변경(ADL·인수·인도·정산), 외부 체결, 포지션 조정을 주문 이벤트와 같은 채널에서 저널 순서로 보낸다. 재전송 없음, 구독하지 않은 클라이언트와 저널은 그대로 | 로컬 API |
| [ADR-051](ADR-051-lake-dag-from-code.md) | 레이크 DAG를 코드에서 만든다: 작업 표 하나(`crates/lake-dag`)로 봉인·아카이버·감사가 작업별 결과를 올리고, `xtask docs`가 상태 규칙(OK·SKIPPED·WARN·FAIL)과 화면 D7과 문서를 만들며, CI가 다르면 실패하고 규칙 시험을 돌린다. 수집기는 그대로 | 운영 |
| [ADR-052](ADR-052-lake-versions-account-and-empty-days.md) | 레이크의 버전은 모두 숫자로 쓴다(`parser_ver` int32, 프로그램은 커밋 수). 수집기·봉인·아카이버·감사는 `hllake` 계정으로 돈다. 하루 종일 수집이 없던 날은 `gap`에 `collector_down`, 감사에 `no_data`로 남는다 | 운영 |
| [ADR-053](ADR-053-archiver-typed-frames-and-recent-ids.md) | 아카이버는 호가와 체결의 정해진 칸만 읽고 최근 1시간의 체결 ID만 든다. 30분 넘게 늦은 체결이 있으면 모든 ID로 그 날짜를 다시 만든다 | 시장 데이터 |
| [ADR-054](ADR-054-lake-values-against-the-venue-file.md) | 매일 감사 뒤에 `lake_house`의 체결을 Bybit의 공개 체결 파일과, 호가를 `ticker`의 최우선 호가와 비교한다. `gap`에 없는 누락이나 다른 값이 있으면 감사 단위가 종료 코드 6으로 실패한다 | 운영 |
