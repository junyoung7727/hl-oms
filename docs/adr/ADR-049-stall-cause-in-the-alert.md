# ADR-049 규칙 평가를 놓친 알림은 하나이고, 이 PC가 멈춘 원인을 함께 적는다

상태: 채택 (2026-12-08).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §4.2, §7, §9, §11, §12.5; [docs/operations/md-collector.md](../operations/md-collector.md) §5.1. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(규칙 파일과 배치 검사, 지표 목록 D7), [ADR-047](ADR-047-collector-host-memory-and-cpu.md)(수집기가 이 PC의 값을 올림). 소유자 지시: "저렇게 반복적으로 뜰게 아닌 것 같은데. 그리고 멈춘이유도좀 표시해주면 안되나. 메모리떄문이다 뭐 떄문이다"(2026-12-08 19:20 KST, DM; 스펙 `.scratch/obs-stall-cause/spec.md`).

## 1. 문제와 발생 가능한 실패

- 2026-12-08 16:37:35와 16:44:44 KST에 이 PC의 메모리(30 GiB)와 스왑(8 GiB)이 다 차 커널이 프로세스를 강제로 끝냈다. 그때마다 앞의 2~3분 동안 이 PC가 거의 돌지 않았다(스펙의 측정).
- `VmalertIterationMissed`는 `increase(vmalert_iteration_missed_total[10m]) > 0`이었다. 이 카운터는 규칙 그룹마다 계열이 하나라 알림도 그룹마다 하나이고, Alertmanager는 그것을 한 문자에 글자까지 같은 여섯 줄로 보냈다.
- 문자는 "저장소 응답 시간과 vmalert 메모리를 본다"고만 했다. 원인(이 PC의 메모리)은 `host_memory_available_bytes`에 이미 보였지만(최저 0.5 GiB) 문자에 없었다. `HostMemoryLow`는 10분 지속이 조건이라 울리지 않았다.

## 2. 일반적으로 만족해야 하는 성질

- 멈춤 한 번에 알림 하나, 문자 한 줄. 놓친 그룹의 수와 무관하다.
- 문자에 멈춘 원인(메모리, 디스크, CPU, 이 PC가 아님, 모름)이 있다. 모르는 것을 "멈추지 않았다"로 적지 않는다.
- 해소 문자도 울릴 때와 같은 원인을 말한다.
- 값이 없어도 문자는 나간다.
- 알림 문구 안의 질의도 식과 같은 검사를 받는다: 없는 지표를 읽는 문구는 늘 "정보 없음"이다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| 커널의 PSI: `/proc/pressure/{cpu,memory,io}`의 `some`(하나라도 기다림)·`full`(일하려던 작업이 모두 기다림) 줄, `total=`은 부팅 뒤 누적 마이크로초. 시스템 전체의 CPU `full`은 0이다(이 PC 부팅 뒤 20일 `total=0`) | 이 PC 커널 7.0, 2026-12-08(가정 A-32) |
| `/proc/vmstat`의 `oom_kill`은 부팅 뒤 모든 OOM 강제 종료의 수. 단위 자신의 `MemoryMax`에 걸린 것도 들어간다 | 이 PC, 스펙의 측정(A-32) |
| 2026-12-08 19:26 KST, 부팅 뒤 20일 17시간의 누적: CPU `some` 181 745초(10분에 평균 61초), 디스크 `full` 16 791초(평균 5.6초), 메모리 `full` 6 442초(평균 2.2초) | 이 PC `/proc/pressure` |
| vmalert의 알림 문구 틀에 `query`가 있고, 규칙을 평가하는 시각으로 같은 저장소에 묻는다. 울리는 동안 평가마다 다시 그린다. 문구를 그리다 실패하면 알림은 나가고 문구 전체가 오류 글로 바뀐다 | vmalert-tool v1.157.0으로 확인 |
| `vmalert-tool unittest`는 문구의 `query`도 실제로 돌린다. `vmalert -dryRun`은 문구 속 질의의 문법을 보지 않는다 | 같음 |
| 놓친 평가는 멈춤이 끝난 뒤에 세어지고, 알림은 그 뒤 10분 동안 울린다 | 위의 식 |

## 4. 필수 조건과 선택 조건

필수: 알림 하나(P2, `for` 없음), 놓친 그룹 수, 원인 줄; 멈춘 시간과 강제 종료 수의 지표, 읽기 실패는 그 표본만 뺌; 문구 속 질의의 배치 검사; D3 패널. 범위 밖: Alertmanager 경로·억제·문자 틀, 새 알림, 단위의 상한.

## 5. 대안

- 가. 식을 `count(…)`로 묶고, 문구의 `query`가 평가 때 원인을 묻는다.
- 나. 원인마다 알림 하나(`HostStalledMemory` 등)를 둔다.
- 다. 문구는 그대로 두고 Alertmanager 문자 틀이 같은 줄을 합친다.

원인의 창:

- 라. 지난 10분.
- 마. 지난 20분 가운데 가장 나빴던 10분.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 알림 하나에 원인까지; 새 알림 없음 | 질의가 실패한 평가에서는 문구가 오류 글이 됨(다음 평가에 다시 그림) | 긴 문구 하나와 검사 |
| 나 | 문구가 짧음 | 멈춤 한 번에 문자 여러 개(소유자가 바라지 않은 것) | 알림 셋 |
| 다 | 규칙은 그대로 | 원인이 없음; 다른 알림의 문자도 바뀜 | 틀 하나 |
| 라 | 짧은 창 | 알림이 울리는 10분 동안 멈춤이 창 밖으로 나가, 해소 문자가 "이 PC는 멈추지 않았다"고 말함(vmalert-tool로 봄) | — |
| 마 | 울릴 때부터 해소까지 같은 원인 | 10~20분 앞의 다른 멈춤도 들어감 | 하위 질의 하나 |

## 7. 선택과 이유

가와 마.

- 식: `count(increase(vmalert_iteration_missed_total[10m]) > 0)`. 라벨이 없으므로 알림이 하나이고 값은 놓친 그룹의 수다.
- 지표(`crates/md-collector/src/host.rs`, `slow_ms`마다): `host_pressure_stall_seconds_total{host, resource, kind}`(PSI `total=` ÷ 10⁶), `host_oom_kills_total{host}`. 누적값이라 수집기가 함께 멈췄다가 깨어나도 멈춘 시간이 빠지지 않는다.
- 어느 줄을 읽나: 메모리와 디스크는 `full`. `some`은 작업 하나가 기다려도 늘어 이 PC가 멈춘 것과 다르다. CPU는 `some`: 시스템 전체의 CPU `full`은 늘 0이라 쓸 수 없다.
- 원인 낱말: 셋 중 가장 큰 것이 5초(판단(모델 아님)) 이상이면 `메모리 부족`, `디스크가 느림`, `CPU 부족`. 같으면 이 순서. 모두 5초 아래면 `이 PC는 멈추지 않았다: VictoriaMetrics·VictoriaLogs 자체를 본다`. 이 말은 셋이 다 있고 마지막 표본이 2분 안일 때만 한다. 아니면 `원인 정보 없음(수집기가 PC 지표를 올리지 않음)`.
- 값: `max_over_time(increase(…[10m])[10m:10s])`, 남은 메모리와 스왑은 `min_over_time(…[20m])`. 질의마다 `with`로 감싸 결과가 없으면 그 구절만 빠진다.
- 배치 검사: 문구의 `query` 글자도 R1·R3·R4와 R9의 `job` 검사를 받는다. 글자 그대로가 아닌 인자(변수, `printf`)는 읽을 수 없으므로 R4다. R7이 이 알림의 식·등급·`for`를 고정한다.
- D3 패널 "이 PC가 무엇 때문에 멈췄나": 같은 세 줄의 1분당 초(5분 평균)와 강제 종료 수.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: 어느 그룹이 놓쳤는지가 문자에 없다. `vmalert_iteration_missed_total`을 그룹별로 본다.
- 위험: CPU `some`은 작업 하나만 기다려도 늘어 이 PC에서 평소에도 10분에 평균 61초다(§3). 그래서 메모리·디스크 멈춤이 그보다 짧으면 원인이 `CPU 부족`으로 적히고, `이 PC는 멈추지 않았다`는 거의 나오지 않는다. 세 초를 모두 적으므로 문자에서 가릴 수 있다. 문턱값을 나누는 것은 소유자가 정한다(U-28).
- 위험: 메모리가 모자라면 디스크에서 다시 읽느라 디스크 `full`도 늘어 원인이 `디스크가 느림`으로 적힐 수 있다. 남은 메모리 최저가 함께 있다(§4.2가 그렇게 읽으라고 적는다).
- 위험: 질의가 실패한 평가에서 나간 문자는 문구 대신 오류 글이다. Alertmanager가 30초 묶어 기다리는 동안(P2) 10초마다 다시 그린다.
- 위험: 수집기가 죽어 있으면 원인을 모른다(그때 `MdCollectorDown` P1).
- 위험: 강제 종료 수에는 연구 작업이 자기 상한에 걸린 것도 든다. 문자에 적었다.

## 9. 근거

- 시험(`crates/md-collector/tests/host.rs`, 고정 글): `pressure_totals_of_some_and_full`, `oom_kills_is_the_oom_kill_line`, `one_period_pushes_the_collector_and_the_host`, `a_failed_read_omits_only_its_samples`. 끝에서 끝: `crates/md-collector/tests/outputs.rs`의 `collector_pushes_metrics_and_logs`.
- 배치 검사: `expr::the_queries_of_a_template_are_the_literals_after_query`, `rules::an_annotation_query_passes_the_checks_of_an_expr`, `rules::the_missed_evaluation_alert_is_one_alert`, `rules::the_missed_evaluation_alert_says_why_the_pc_stalled`.
- vmalert-tool v1.157.0 `tests/system.test.json`(CI 밖): 그룹 셋이 한꺼번에 놓쳐도 알림 하나, 놓치지 않으면 없음; 원인 낱말 다섯과 글 전체; 첫 평가와 해소 직전(멈춤 뒤 10분)의 같은 글; 이 PC의 값이 없음, 하나만 없음, 수집기가 먼저 멈춤. 옛 규칙에 대고 돌리면 실패했다. 식과 문구를 하나씩 바꾼 변이 18개(그룹별로 되돌림, 창을 10분으로, `some`/`full` 바꿈, 5초를 4·6초로, 비교 하나 뺌 등)를 모두 잡았다.
- 운영 VictoriaMetrics(읽기 전용, 2026-12-08): 새 식은 07:38 UTC에 6, 07:46 UTC에 8(알림 하나), 07:55 UTC에 없음. 남은 메모리 최저 0.5 GiB(2%), 스왑 0.0 GiB. 새 지표는 설치 전이라 비어 있다.

## 10. 재검토 조건

- 원인 낱말이 실제와 다른 문자가 왔을 때(U-28).
- vmalert의 판을 올릴 때(문구의 `query`, 실패한 문구), 커널을 올릴 때(A-32).
- node_exporter를 들일 때(U-26: PSI와 `oom_kill`도 그쪽에 있다).
