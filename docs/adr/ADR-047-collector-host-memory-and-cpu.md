# ADR-047 수집기가 자기 메모리·CPU와 이 PC의 메모리·스왑·CPU를 올린다; node_exporter 없음

상태: 채택 (2026-12-05).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §4.2, §9, §12, §12.2, §12.5; [docs/operations/md-collector.md](../operations/md-collector.md) §5.1. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사, 지표 목록, 단위의 `MemoryMax`), [ADR-045](ADR-045-daily-job-metrics-and-pipeline-dashboard.md)(일일 작업의 메모리는 D6). 소유자 지시: "빈곳 다 채워주셈"(2026-12-05 00:24 KST, DM; 스펙 `.scratch/obs-host-metrics/spec.md`).

## 1. 문제와 발생 가능한 실패

- D3의 메모리 패널은 관측 도구 다섯(VictoriaMetrics, VictoriaLogs, vmalert 둘, Alertmanager)만 그렸다. 시세 수집기는 메모리를 내보내지 않았다(패널 설명이 그렇게 적었다). 수집기가 `MemoryMax=1G`에 닿으면 강제로 끝나고 다시 뜨는 2초 동안의 시세를 잃는데, 다가가는 것이 보이지 않았다.
- CPU 패널이 없었다. 수집기가 코어 하나를 다 쓰면 받는 데이터가 늦어지는데 그 원인을 화면에서 가를 수 없었다.
- 이 PC 전체의 메모리와 스왑은 어느 화면에도 없었다. 2026-12-05 00:3x KST에 RAM 30 GiB 중 쓸 수 있는 것 15 GiB, 스왑 7/7 GiB가 차 있었다(`free -g`, 스펙). 연구 작업이 메모리를 다 쓰면 커널이 프로세스를 끝내고(수집기는 `OOMScoreAdjust=-900`로 가장 나중), 스왑이 다 차 있으면 내보낼 곳이 없다.
- Grafana도 메모리를 내보내지 않는다. 그리고 Grafana의 `/metrics`는 기본으로 켜져 있고 로그인을 묻지 않는다. 이 PC의 Grafana는 Tailscale 주소에서만 듣고(2026-12-05 `ss -ltn`: 이 PC의 Tailscale 주소(100.64.0.0/10 안, 공개 저장소에 두지 않음, §12.1)의 `:3000`만, 루프백 리스너 없음) Tailscale Funnel로도 닿는다(스펙).

## 2. 일반적으로 만족해야 하는 성질

- 수집기가 자기 단위의 메모리를 그 단위의 상한과 함께 보이고, 상한의 90%에 오래 머물면 알림이 울린다. 상한은 단위에서 읽는다(다른 거래소는 드롭인으로 다른 상한을 둘 수 있다).
- 수집기와 관측 도구의 CPU, 이 PC가 바쁜 비율이 한 패널에 있다.
- 이 PC의 쓸 수 있는 메모리, 스왑, 부하가 한 패널에 있고, 메모리가 모자라거나 스왑이 찬 채 오래 가면 알림이 울린다.
- 값을 읽지 못해도 수집은 멈추지 않는다. 읽지 못한 값은 0이 아니라 없음이다.
- 시험은 이 PC의 `/proc`을 읽지 않는다.
- 로그인 없이 바깥에서 닿는 지표 끝점을 새로 열지 않는다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| 수집기 단위는 cgroup v2 `/sys/fs/cgroup/trading.slice/md-collector@bybit.service`에 있고 그 아래 `memory.current`, `memory.max`(`1073741824`), `memory.peak`, `cgroup.procs`가 읽힌다. 2026-12-05 04:2x KST: current 79 892 480 B(anon 34.5 MB, file 41.0 MB), peak 190.9 MB | 이 PC, 개발자 계정으로 읽음(가정 A-30) |
| `memory.current`는 그 cgroup에 매긴 파일 캐시를 포함한다. 상한에 닿으면 커널은 캐시를 먼저 되찾고 그다음 강제 종료한다 | 커널 cgroup v2 문서(가정 A-30) |
| `/proc/self/stat`의 14·15번째 칸(utime, stime)과 `/proc/stat` 첫 줄은 USER_HZ 단위다. 이 PC `getconf CLK_TCK` = 100 | proc(5); 이 PC |
| `/proc/meminfo`의 `MemAvailable`(커널 3.14부터), `SwapTotal`, `SwapFree`는 `kB`(= KiB). 2026-12-05 04:2x KST: MemTotal 31 825 444 kB, MemAvailable 21 443 388 kB, SwapTotal 8 388 604 kB, SwapFree 644 488 kB(스왑 92.3% 참) | proc(5); 이 PC |
| 수집기는 이미 `slow_ms`(기본 10초)마다 이 PC의 `node_clock_offset_ms{host}`를 올린다 | `crates/md-collector/src/obs.rs` |
| 관측 도구 다섯은 `process_cpu_seconds_total`을 낸다(긁기 작업별 다섯 계열) | 운영 VictoriaMetrics, 2026-12-05 읽기 전용 질의 |
| Grafana 단위: `MemoryMax=512M`; cgroup `memory.current` 366 MB, `memory.peak` 524.8 MB(상한의 97.8%) | 이 PC 2026-12-05 04:2x KST, `systemctl show`와 cgroup 파일 |
| Grafana의 `[metrics] enabled`는 기본 `true`이고 `/metrics`는 `basic_auth_username`·`basic_auth_password`를 둘 다 정해야만 로그인을 묻는다 | Grafana 설정 문서(가정 A-31). 이 PC에서 끝점을 부르지 않았다(작업 규칙: 운영 서비스 호출 금지) |
| 긁기 대상은 `127.0.0.1:<포트>`만(U8). 이 PC의 Tailscale 주소는 공개 저장소에 두지 않는다(§12.1) | 배치 검사 U8, R9 |

## 4. 필수 조건과 선택 조건

필수: 수집기의 cgroup 메모리(지금, 상한, 최대치)와 CPU 시간, 이 PC의 메모리·스왑·부하·모드별 CPU 시간; 읽기 실패는 그 값만 뺌; D3의 메모리(수집기 포함)·CPU·이 PC 패널; `ObsMemoryNearCap`에 수집기, `HostMemoryLow`, `HostSwapHigh`와 vmalert-tool 시험; 지표 목록과 배치 검사. 선택: Grafana의 메모리.

## 5. 대안

- 가. 수집기가 `slow_ms`마다 자기 cgroup과 `/proc`을 읽어 지금처럼 VictoriaMetrics에 올린다.
- 나. node_exporter를 설치하고 긁는다(`--collector.meminfo`, `cpu`, `loadavg`, 수집기의 cgroup은 `systemd` 수집기나 cAdvisor).
- 다. 이 PC의 값만 vmalert나 VictoriaMetrics 쪽에서 얻는다: 둘 다 이 PC의 `/proc`을 내보내지 않는다(VictoriaMetrics의 `process_*`는 자기 프로세스뿐). 현실적인 대안이 아니므로 비교하지 않는다.

Grafana의 메모리:

- 라. grafana.ini에 `/metrics`의 basic auth(암호는 `$__file{/etc/hl-oms/…}`)를 두고 긁는다.
- 마. `/metrics`를 끄고 긁지 않는다.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 설치하고 지킬 바이너리가 늘지 않음; 이미 이 PC의 시계를 올리는 같은 길; 수집기 단위의 상한을 단위에서 직접 읽음 | 수집기가 죽으면 이 PC의 값도 끊김(그때는 `MdCollectorDown`이 P1으로 울림); 수집기가 둘이면 이 PC의 계열을 둘이 올림(같은 값) | 순수 함수 여섯과 반복 하나 |
| 나 | 표준 이름, 수집기와 무관하게 살아 있음, 디스크·네트워크 등 더 많은 값 | 구성 요소 하나 더(설치·갱신·단위·`MemoryMax`·생존 알림·긁기 작업·배치 검사 규칙); 수집기의 cgroup 상한은 따로 얻어야 함 | 바이너리 하나와 그 운영 |
| 라 | Grafana의 상주 메모리가 D3와 `ObsMemoryNearCap`에 | Grafana는 Tailscale 주소에서만 들어 긁기 대상이 루프백이 아님(U8 위반, 주소를 설치본에서만 바꿔야 함); 암호 파일 하나 더 | 설정 키 둘, 암호 파일, 긁기 작업, U8 예외 |
| 마 | 로그인 없이 바깥에서 닿는 끝점 하나가 닫힘 | Grafana의 메모리는 여전히 화면에 없음 | 설정 키 하나 |

## 7. 선택과 이유

가와 마. node_exporter는 이 PC에 바이너리 하나와 그 운영(단위, 상한, 생존 알림, 갱신)을 더한다. 필요한 값은 `/proc` 다섯 파일과 cgroup 세 파일뿐이고, 수집기는 이미 이 PC의 시계를 같은 방식으로 올린다. 수집기가 죽은 동안 이 PC의 값이 끊기는 것은 그때 P1이 이미 울리므로 받아들였다. 이것은 기본값이며 소유자가 바꿀 수 있다(결정 U-26). Grafana는 루프백 리스너가 없어 스펙이 말한 "루프백 리스너의 `/metrics`"가 없다. 긁으려면 루프백이 아닌 대상과 설치본에서만 바꾸는 주소가 필요하므로 긁지 않고(라를 버림), 로그인 없이 바깥에서 닿던 `/metrics`는 끈다(마, 결정 U-27).

- 구현 위치: `crates/md-collector/src/host.rs`(`ProcFiles`, `RealProc`, 파서 `cgroup_path`·`cgroup_bytes`·`process_ticks`·`meminfo`·`load1`·`cpu_modes`, 조립 `samples`), `crates/md-collector/src/obs.rs`(`host_loop`), `crates/md-collector/src/collector.rs`(`Deps::proc_files`), `deploy/observability/vmalert/metrics/system.rules.json`, `deploy/observability/grafana/dashboards/d3-system.json`, `deploy/observability/grafana/grafana.ini`, `deploy/observability/metrics.toml`, 배치 검사 `crates/xtask/tests/deploy/`(`rules.rs` R9, `grafana.rs` G2·G8, `tree.rs`).
- 읽기: `slow_ms`마다 막는 스레드(`spawn_blocking`)에서. `/proc/self/cgroup`의 `0::` 줄이 단위 경로이고 `/sys/fs/cgroup<경로>/memory.current`·`memory.max`·`memory.peak`을 읽는다. `memory.max`가 `max`(상한 없음)이면 보내지 않는다. `/proc/self/stat`은 마지막 `)` 뒤에서 칸을 센다(명령 이름에 공백과 `)`가 올 수 있음). USER_HZ는 `sysconf(_SC_CLK_TCK)`(`rustix::param::clock_ticks_per_second`), 0이면 CPU 초를 보내지 않는다. `/proc/stat` 첫 줄의 user·system·idle·iowait만 보내고 nice·irq·softirq·steal은 보내지 않는다.
- 지표: `md_collector_memory_bytes`, `md_collector_memory_max_bytes`, `md_collector_memory_peak_bytes`, `md_collector_cpu_seconds_total`(라벨 `venue`); `host_memory_total_bytes`, `host_memory_available_bytes`, `host_swap_total_bytes`, `host_swap_free_bytes`, `host_load1`(라벨 `host`), `host_cpu_seconds_total`(`host`, `mode`). 파일 하나를 읽지 못하거나 칸이 없으면 그 표본만 빠진다. 수집은 계속된다.
- 시계: 표본 시각은 벽시계 밀리초(다른 수집기 지표와 같음). 값은 시각과 무관한 누적값과 지금 값이라 시계가 뒤로 가도 `rate()`가 다루는 범위다(누적값은 줄지 않는다).
- 알림(`system.rules.json` 그룹 `system`, 10초, 문턱값 판단(모델 아님)): `ObsMemoryNearCap`(P3, 10분)에 항 `md_collector_memory_bytes > 0.9 * md_collector_memory_max_bytes`(상한이 없으면 오른쪽이 없어 울리지 않음). `HostMemoryLow`(P2, 10분): `host_memory_available_bytes < 0.1 * host_memory_total_bytes`. `HostSwapHigh`(P3, 30분): `host_swap_total_bytes - host_swap_free_bytes > 0.8 * host_swap_total_bytes`(스왑이 없으면 0 > 0이라 울리지 않음).
- D3: 메모리 패널에 둘째 식 `md_collector_memory_bytes / md_collector_memory_max_bytes`(G8 고정); 새 패널 "CPU를 얼마나 쓰나 (코어 수)"(수집기 `rate(md_collector_cpu_seconds_total[5m])`, 도구 `sum by (job) (rate(process_cpu_seconds_total[5m]))`, 오른쪽 축에 이 PC가 바쁜 비율 = user+system / user+system+idle+iowait); 새 패널 "이 PC 메모리와 스왑이 남았나"(쓸 수 있는 메모리 비율, 스왑 사용 비율, 오른쪽 축에 1분 부하).
- Grafana: `[metrics] enabled = false`, G2가 요구한다. Grafana는 긁지 않는다.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: node_exporter의 표준 이름과 더 많은 값(디스크 입출력, 네트워크, 파일 시스템). 수집기와 무관하게 사는 이 PC의 값.
- 위험: 수집기가 죽거나 다시 뜨는 동안 이 PC의 값도 없다. 이때 `HostMemoryLow`·`HostSwapHigh`는 값이 없어 풀린다(`MdCollectorDown` P1이 울린다).
- 위험: 수집기의 `memory.current`는 파일 캐시를 포함해 상주 메모리(관측 도구의 값)보다 크게 나올 수 있다. 상한에 가까우면 커널이 캐시를 되찾으므로 90% 근처에서 오래 머무는 것은 캐시일 수 있다(A-30). 첫 주의 값으로 문턱값을 주간 검토에서 본다.
- 위험: 바쁜 비율은 nice·irq·softirq·steal을 뺀 네 모드로 계산한다. 이 PC에서 nice는 user의 약 1%(2026-12-05 `/proc/stat`)라 비율이 조금 낮게 나온다.
- 위험: 수집기가 둘(거래소 둘)이면 같은 `host` 계열을 둘이 올린다. 같은 커널 값이라 누적값은 줄지 않지만 표본이 두 배다.
- 위험: Grafana의 메모리는 여전히 화면에 없다. 2026-12-05 최대치가 상한의 97.8%였다(§3). 강제 종료되면 화면만 끊기고 알림은 vmalert·Alertmanager가 그대로 낸다.
- 위험: 지금 이 PC의 스왑이 92% 차 있어 설치하면 30분 뒤 `HostSwapHigh`(P3, 대시보드만)가 울린다.
- 소유자가 정할 것: node_exporter를 들일지(U-26, 기본값: 들이지 않음), Grafana의 메모리를 볼 길(U-27, 기본값: `/metrics` 끔, 긁지 않음). 10%·80%·90%·10분·30분은 판단(모델 아님)이고 주간 검토에서 고친다.

## 9. 근거

- 시험(`crates/md-collector/tests/host.rs`, 고정 글): `cgroup_v2_path_is_the_0_line`, `cgroup_bytes_omit_max`, `process_ticks_are_utime_plus_stime`, `meminfo_fields_in_bytes_and_a_missing_one`, `load1_is_the_first_field`, `cpu_modes_of_the_first_line_and_a_missing_one`, `one_period_pushes_the_collector_and_the_host`, `a_failed_read_omits_only_its_samples`. 끝에서 끝: `crates/md-collector/tests/outputs.rs`의 `collector_pushes_metrics_and_logs`(주입한 `/proc` 글로 수집기를 돌려 loopback 가짜 VictoriaMetrics가 새 이름과 값을 받음, `memory.peak`가 없으면 보내지 않음).
- vmalert-tool v1.157.0 `tests/system.test.json`: 수집기 95%는 11분에 울리고 85%와 상한 없는 수집기는 울리지 않음, 쓸 수 있는 메모리 5%는 11분에 울리고 15%는 아님, 스왑 92%는 32분에 울리고 70%와 스왑 없는 호스트는 아님. 옛 규칙 파일에 대고 돌리면 새 경우가 실패함을 봤다.
- 배치 검사: `rules::memory_alerts_follow_the_unit_caps`(수집기 항이 없음, 0.95, 고정 상한이면 R9), `grafana::the_market_data_and_system_dashboards_exist`(D3 메모리 패널의 수집기 식이 없음, 고정 상한, 최대치면 G8), `grafana::grafana_alerting_and_anonymous_access_are_off`(`[metrics]`가 켜짐, 없음, basic auth 키면 G2), `the_deploy_tree_passes`.
- 실제 값(이 PC, 2026-12-05): 운영 VictoriaMetrics(읽기 전용)에서 새 식이 모두 `success`(새 지표는 설치 전이라 비어 있음, 도구의 CPU는 다섯 계열). loopback의 임시 VictoriaMetrics v1.157.0에 이 PC의 `/proc`과 수집기 cgroup을 20초 간격으로 두 번 읽어 넣자 수집기 메모리 / 상한 0.083, 수집기 CPU 0.0165코어, 바쁜 비율 0.036, 쓸 수 있는 메모리 0.667, 스왑 사용 0.918, 부하 1.74, `HostSwapHigh`의 조건이 참이었다.

## 10. 재검토 조건

- node_exporter나 다른 이 PC 지표 내보내기를 들일 때(그때 `host_*`는 그쪽으로 옮긴다).
- Grafana가 루프백에서도 듣게 되거나 긁기 규칙(U8)이 바뀔 때(U-27).
- 커널이나 cgroup 구성이 바뀔 때(A-30), Grafana의 판을 올릴 때(A-31).
- 첫 주의 값으로 10%·80%·90% 판단을 다시 볼 때.
