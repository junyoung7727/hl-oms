# ADR-045 일일 작업 처리기가 작업 지표도 올린다; D6 하루 데이터 파이프라인 대시보드

상태: 채택 (2026-12-05).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §1, §3, §4, §7, §9, §12.5, §12.11. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사, 지표 목록), [ADR-043](ADR-043-daily-job-failed-alert.md)(실패한 일일 작업의 `OnFailure=`·`OnSuccess=` 처리기), [ADR-044](ADR-044-market-data-dashboards-health-and-data.md)(D2·D5). 소유자 지시: "빈곳 다 채워주셈"(2026-12-05 00:24 KST, DM; 스펙 `.scratch/obs-daily-jobs/spec.md`).

## 1. 문제와 발생 가능한 실패

- 일일 작업 넷(봉인 `md-lake-seal@`, 아카이버 `md-archiver@`, 감사 `crypto-lake-audit@`, 내보내기 `oms-export`)은 `DailyJobFailed`(ADR-043)로만 알렸다: Telegram 한 줄이고 화면에는 아무것도 없다. 걸린 시간도 메모리도 남지 않는다.
- 2026-12-04 10:13 KST 아카이버가 `MemoryMax=4G`에 걸려 강제로 끝났다. 앞 실행이 얼마나 가까웠는지(2026-11-30 최대 약 2.9 GB, 손으로 잼)는 어떤 패널에도 없었다. 상한에 가까워지는 것을 미리 보지 못하면 다음 실패도 실패한 뒤에야 안다.
- `lake_l0_bytes_total`(하루치 양), `lake_audit_not_audited_files`(검증 안 된 파일), `lake_l0_write_errors_total`(L0 쓰기 오류), 수집기의 오류 줄(`MdErrorLogs`)은 알림만 있고 패널이 없었다. 2026-12-03의 L0는 디스크에서 1.39 GB로 앞 날들(0.46~0.64 GB)의 두 배가 넘었지만 화면에 나오지 않았다.
- `DailyJobFailed`는 처리기가 Alertmanager에 바로 올리므로 vmalert의 `ALERTS`에 없고, D3의 "지금 울리는 알림"에도 나오지 않는다.

## 2. 일반적으로 만족해야 하는 성질

- 일일 작업마다 마지막 실행의 결과(성공/실패), 마지막 성공 뒤 지난 시간, 걸린 시간, 메모리 최대치와 상한, CPU 시간이 화면에 있다. 상한에 가까워지는 추세가 보인다.
- 지표를 보내는 쪽이 실패해도 실패 알림은 지금처럼 간다(알림이 먼저). 지표가 가지 않았으면 처리기는 실패로 끝나 `systemctl list-units --failed`에 남는다.
- 루프백에만 보낸다. 받아들이는 단위 이름은 ADR-043의 네 작업뿐이고, 거부한 이름은 어디에도 아무것도 보내지 않는다.
- 하루 데이터의 흐름(수집 → 시간 봉인 → 날짜 봉인 → L1 → 감사)과 각 단계를 보는 패널이 한 화면에 있다.
- 배치 검사가 새 지표 이름, 처리기 명령 줄, 새 대시보드를 고정한다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| systemd는 끝난 단위의 `ExecMainStartTimestampMonotonic`·`ExecMainExitTimestampMonotonic`(마이크로초), `MemoryPeak`, `MemoryMax`, `CPUUsageNSec`를 `systemctl show`로 보여 준다. 아카이버가 OOM으로 끝나고 14시간 뒤에도 `MemoryPeak=4294967296`, `MemoryMax=4294967296`이었다. 값이 없으면 `[not set]`, 상한이 없으면 `infinity` | 이 PC(systemd 259, cgroup v2), 스펙, 2026-12-05 개발자 계정으로 7개 속성을 읽음(가정 A-27) |
| VictoriaMetrics는 `POST /api/v1/import/prometheus`로 Prometheus 글 형식(밀리초 시각 포함)을 받는다(성공 204) | 이 PC의 임시 VictoriaMetrics v1.157.0에 처리기를 돌려 확인(2026-12-05) |
| vmalert-logs는 이미 `-remoteWrite.url=http://127.0.0.1:8428`로 VictoriaMetrics에 쓴다. vlogs 기록 규칙은 by 그룹마다 계열 하나에 `stats_result` 라벨(결과 이름)을 붙인다 | `deploy/observability/systemd/vmalert-logs.service`; 임시 VictoriaLogs v1.54.0 + vmalert v1.157.0에서 확인(가정 A-28) |
| 처리기 단위의 `TimeoutStartSec=90`, `MemoryMax=32M`, `IPAddressAllow=localhost` | ADR-043 |
| 처리기의 최대 RSS(디버그 빌드, `/usr/bin/time -v`, 자식 `systemctl show` 포함 최대): 7.7~8.1 MB | 이 PC, 2026-12-05, 네 작업 단위로 돌림 |

## 4. 필수 조건과 선택 조건

필수: 일일 작업의 결과·시간·메모리·CPU 지표, 알림 먼저와 그 종료 코드 유지, 지표 실패는 종료 코드 1, 루프백만, 거부한 단위는 아무 데도 보내지 않음, 없는 값은 보내지 않음, 지표 목록, 배치 검사, CI의 처리기 시험, 계보와 하루치 양과 감사 패널. 선택: 실행 중의 메모리, 실패 역사 경보 규칙.

## 5. 대안

- 가. 처리기(ADR-043)가 끝난 단위의 `systemctl show`를 읽어 VictoriaMetrics에 게이지를 올린다.
- 나. node_exporter의 systemd 수집기(또는 텍스트 파일 수집기)를 들이고 긁는다.
- 다. 각 작업 프로그램(md-lake, md-archiver, 감사 스크립트, oms-export)이 스스로 지표를 올린다.
- 라. Alertmanager의 알림을 화면에 그린다(Grafana의 Alertmanager 데이터 소스).

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 부품이 늘지 않음; systemd가 재는 값(커널의 cgroup 최대치, 강제 종료 뒤에도 남음); 작업 넷이 한 곳에서 같은 모양 | 처리기가 돌지 않으면(설치 안 됨, 단언 실패) 지표가 없음; 실행이 끝날 때만 값 | 처리기에 함수 몇 개, 단위 두 줄 |
| 나 | 실행 중의 상태와 모든 단위 | 새 구성 요소(설치·긁기·생존 규칙); 끝난 oneshot의 최대치를 놓칠 수 있음(긁기 사이) | 구성 요소 하나와 규칙 |
| 다 | 작업 안의 자세한 값(날짜별 행 수 등) | 강제 종료(OOM)된 프로그램은 자기 최대치를 보내지 못함 — 이 문제의 핵심 | 프로그램 넷을 고침 |
| 라 | 실패를 화면에 | Grafana 데이터 소스 G4 위반(vm·vl만); 시간·메모리 없음 | 데이터 소스 하나 |

## 7. 선택과 이유

가. 강제로 끝난 프로그램은 자기 최대치를 보낼 수 없으므로(다) 바깥에서 읽어야 하고, systemd는 이미 그 값을 재고 끝난 뒤에도 갖고 있다. 그 순간에 이미 도는 것이 처리기다(ADR-043). 나는 새 구성 요소와 생존 규칙을 더하고, 라는 화면에 시간·메모리를 주지 못한다.

- 구현 위치: `crates/daily-job-alert`(`src/lib.rs`의 `run`, `usage`, `metrics`; `src/main.rs`의 `PROPERTIES`), `deploy/observability/systemd/daily-job-alert@.service`·`daily-job-resolve@.service`, `deploy/observability/vmalert/logs/market-data-logs.rules.json`(그룹 `md-logs-recording`), `deploy/observability/grafana/dashboards/d6-pipeline.json`·`d3-system.json`, `deploy/observability/metrics.toml`, `install.toml`, 배치 검사 `crates/xtask/tests/deploy/`(`units.rs` U25, `catalogue.rs`, `grafana.rs` G8, `tree.rs`).
- 명령 줄: `daily-job-alert --alertmanager <주소> --vm <주소> fire|resolve <단위>`. 두 주소 모두 루프백만(아니면 종료 코드 2), 플래그는 이 순서로만. 단위 둘은 `--vm 127.0.0.1:8428`(U25가 고정).
- 읽기: fire와 resolve 모두 `/usr/bin/systemctl show -p Result -p ExecMainStatus -p ExecMainStartTimestampMonotonic -p ExecMainExitTimestampMonotonic -p MemoryPeak -p MemoryMax -p CPUUsageNSec -- <단위>`를 한 번 읽는다. 알림 본문은 ADR-043 그대로(앞 둘만 씀).
- 지표: 알림을 보낸 **뒤** `POST /api/v1/import/prometheus`(`Content-Type: text/plain`)에 줄마다 `이름{job="<템플릿>",venue="<v>"} 값 <벽시계 밀리초>`. `job`은 `md-lake-seal`·`md-archiver`·`crypto-lake-audit`·`oms-export`, `venue`는 내보내기에 없다. 이름: `daily_job_last_end_ts`(벽시계 초), `daily_job_last_ok`(resolve 1, fire 0), `daily_job_last_success_ts`(resolve만), `daily_job_duration_seconds`(끝 − 시작 단조 시각; 둘 중 하나가 0이거나 없거나 끝이 시작보다 앞이면 뺌), `daily_job_memory_peak_bytes`, `daily_job_memory_max_bytes`, `daily_job_cpu_seconds`(셋 다 `[not set]`, `infinity`, 빈 값, 정수가 아닌 값이면 뺌). 라벨 값은 단위 이름 검사(`[a-z0-9_-]+`)를 지난 것뿐이라 이스케이프할 것이 없다.
- 재시도와 종료 코드: 지표도 알림과 같은 `Retry::DEFAULT`(시도 넷, 2초 간격, 시도마다 5초, 모두 30초, 판단(모델 아님)). 알림 성공·지표 실패면 종료 코드 1(`Failure::NotPushed`, 처리기 단위가 실패로 남음). 알림이 실패해도 지표는 보낸다(Alertmanager가 죽은 동안에도 D6에 실패가 보이게, 판단(모델 아님)); 그때 종료 코드는 지금처럼 1이고 문장이 지표의 결과도 적는다. 처리기의 최악 시간은 `systemctl show` 25초 + 30초 + 30초 = 85초 < `TimeoutStartSec=90`(시험 `the_default_retry_fits_the_handler_units_start_timeout`).
- 메모리: 처리기의 일이 POST 하나 늘었을 뿐이고 잰 최대 RSS가 8.1 MB이므로 `MemoryMax=32M`을 그대로 둔다.
- 시계: 게이지의 시각과 `daily_job_last_end_ts`는 `run`에 준 벽시계다(시계가 뒤로 가면 그만큼 뒤 시각으로 저장됨). 걸린 시간은 systemd의 단조 시각 차이라 벽시계와 무관하다.
- 오류 줄 지표: vmalert-logs의 그룹 `md-logs-recording`(30초)이 `_time:5m service:="md-collector" level:=error | stats by (venue) count() as errors`를 `md_collector_error_lines_5m`으로 기록한다(`MdErrorLogs`의 식에서 `| filter errors:>0`만 뺌). 계열은 `{venue, stats_result="errors"}`(A-28). 오류 줄이 없으면 계열이 없으므로 D3 패널은 `sum by (venue) (md_collector_error_lines_5m) or 0 * max by (venue) (md_collector_heartbeat_ts)`: 수집기가 살아 있으면 0, 죽으면 빈 선.
- 지표 목록: 새 게이지 일곱은 `metrics.toml`의 `[[metric]]`(출처 `crates/daily-job-alert/src/lib.rs`, R2가 글자를 확인하도록 배치 검사가 그 파일을 읽음). 로그 기록 규칙의 이름은 목록이 기록 규칙으로 안다: 라벨은 `stats by (…)`의 필드와 `stats_result`, 규칙의 `labels`(전에는 로그 기록 규칙을 목록에 넣지 않았음).
- D6(uid `d6-pipeline`, "D6 하루 데이터 파이프라인: 어제 데이터가 다 저장되고 검증됐나"): 행 넷. **흐름 (계보)**: 단계마다 단위, 시각(KST와 UTC), `/mnt/nvme/lake/crypto/` 아래 경로, 보는 패널의 글 표. **하루 작업**: 작업·거래소마다 한 줄의 표(마지막 결과 성공/실패 색, 마지막 성공 뒤(26시간 넘으면 빨강, 판단(모델 아님)), 걸린 시간, 메모리 최대치, 상한, 최대치/상한(80% 주황·100% 빨강, 판단(모델 아님)), CPU; 30일 안의 마지막 값), 최대치/상한의 시계열(80% 점선)과 걸린 시간의 시계열(각 26시간 안의 마지막 값). **하루치 양**: `max by (venue) (increase(lake_l0_bytes_total{venue=~"$venue"}[1d] offset -1d))`, 1일 간격의 막대(UTC 날짜가 시작하는 시각에 그 날짜의 양, 오늘은 지금까지; zstd 전의 바이트, `increase`가 수집기 재시작의 0부터 다시 세기를 이어 붙임). **감사**: `LakeNotAudited`의 식에서 ` > 0`을 빼고 거래소 변수를 둔 값(G8 고정), L0 쓰기 오류의 누적과 10분 증가. 변수 `거래소`는 D2와 같다. 작업 패널의 선택자는 `venue=~"$venue|"`: 거래소가 없는 내보내기가 어느 거래소를 골라도 남는다.
- D3: 패널 "수집기가 남긴 오류 줄 (5분)"을 더하고, 글 패널 "매일 도는 작업이 실패했을 때"는 D6를 가리킨다(`[MON P2] DailyJobFailed`와 `systemctl list-units --failed …`는 남김, G6). "지금 울리는 알림"의 설명에 `DailyJobFailed`는 여기 없고 D6에 보인다고 적는다.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: 실행 중의 메모리와 진행(끝날 때만 값). 실행 하나의 시간 분해(잠금을 기다린 시간이 걸린 시간에 들어감: 아카이버·감사·내보내기의 `flock`).
- 위험: 처리기가 돌지 않으면(설치하지 않음, `AssertPathIsMountPoint=` 실패로 `OnFailure=`가 시작되지 않음, ADR-043 §8) 지표도 없다. 표의 줄은 앞 실행의 값으로 남고 "마지막 성공 뒤"가 늘어난다.
- 위험: 의존 단위가 실패해 작업이 돌지 못하면 fire는 앞 실행의 시각·메모리를 다시 보낸다(단위에 그 값이 남아 있음). 결과는 실패(0)로 맞다.
- 위험: 어떤 값이 이번 실행에서 빠지면 표는 30일 안의 앞 실행 값을 보인다(값마다 따로 마지막 값).
- 위험: VictoriaMetrics가 죽어 있으면 처리기는 알림을 보낸 뒤 30초 재시도하고 실패로 끝난다(종료 코드 1, `systemctl list-units --failed 'daily-job-*'`). 다음 실행이 새 값을 보낸다. 빠진 실행은 채우지 않는다.
- 위험: 시계가 뒤로 가면 `daily_job_last_end_ts`와 게이지의 시각이 그만큼 앞선 실행보다 이를 수 있다(벽시계). 걸린 시간은 단조 시각이라 그대로다.
- 위험: `md_collector_error_lines_5m`의 이름·라벨은 vmalert의 동작에 기댄다(A-28).
- 소유자가 정할 것: 없음(스펙이 정했다). 26시간·80%·100%는 판단(모델 아님)이고 주간 검토에서 고친다. 설치(X1) 뒤 `systemctl start daily-job-resolve@oms-export.service.service`로 D6 표에 내보내기 줄이 생기는지 본다.

## 9. 근거

- 시험(`crates/daily-job-alert/tests/alert.rs`, loopback `http-fake`가 Alertmanager와 VictoriaMetrics): `a_failed_job_pushes_its_result_duration_memory_and_cpu`, `a_succeeded_job_pushes_ok_and_its_success_time`, `values_systemd_does_not_set_are_left_out`, `a_vm_that_refuses_fails_the_handler_after_the_alert_was_posted`, `a_failed_alert_still_pushes_the_metrics_and_fails`, `a_down_or_hung_vm_ends_within_the_total_bound`, `a_bad_unit_name_posts_nothing_and_is_refused`(둘 다 요청 없음), `only_a_loopback_alertmanager_and_known_modes_are_accepted`(`--vm`의 주소·이름·순서), `the_default_retry_fits_the_handler_units_start_timeout`, `the_binary_exits_1_when_vm_refuses_after_the_alert_was_posted`, `the_binary_refuses_a_bad_unit_or_address_with_exit_2_and_posts_nothing`.
- 배치 검사: `units::a_handler_posts_to_the_loopback_alertmanager_only`(`--vm 127.0.0.1:8428`), `catalogue::a_log_recording_rule_names_a_metric_with_its_by_fields`, `grafana::the_pipeline_dashboard_exists_and_follows_the_not_audited_alert`, `the_deploy_tree_passes`.
- 손으로 한 변이(처리기): 시작 시각 0 검사, 끝 ≥ 시작 검사, 성공 시각은 resolve만, `--vm`의 루프백 검사, 플래그 이름, 알림 실패 뒤의 지표 보내기, `infinity` 빼기를 하나씩 없애면 위 시험 중 하나가 실패한다.
- 실제 값(이 PC, 2026-12-05): 디버그 빌드 처리기를 임시 VictoriaMetrics와 가짜 Alertmanager에 대고 네 작업 단위로 돌려 아카이버 `Result=oom-kill`, 212.3초, 최대치 = 상한 4 GiB, CPU 188.9초가 저장되고, D6 작업 식이 내보내기(거래소 없음)를 포함해 작업마다 한 줄을 돌려줌을 봤다. 운영 VictoriaMetrics(읽기 전용)에서 D6·D3의 새 식이 모두 `success`, 하루치 양은 날짜마다 막대(2026-12-03 8.1 GB, zstd 전).

## 10. 재검토 조건

- 일일 작업을 더하거나 이름을 바꿀 때(처리기의 단위 목록, D6의 계보 글과 이름 바꾸기).
- 단위 상태를 내보내는 수집기를 들일 때(그때 이 게이지는 남거나 그쪽으로 옮긴다).
- systemd나 vmalert의 판을 올릴 때(A-27, A-28).
- 26시간·80% 판단을 측정으로 바꿀 만큼 실행이 쌓였을 때.
