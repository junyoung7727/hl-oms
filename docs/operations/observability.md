# 관측 스택과 시세 단위 배치 (deploy/observability)

주인: 준영
검토일: 2026-12-08

이 PC(Linux, 단일 호스트)에서 VictoriaMetrics·VictoriaLogs·vmalert 둘·Alertmanager·Grafana와 시세 수집기·봉인·아카이버·레이크 감사를 systemd로 돌리는 방법이다. 결정과 대안은 [ADR-035](../adr/ADR-035-observability-deployment-files.md)에 있다. 판단(모델 아님)은 측정이나 모델 없이 정한 숫자다.

## 1. 무엇이 여기 있고 무엇은 설치하지 않았나

`deploy/observability/`에는 **파일만** 있다. 이 저장소는 아무것도 설치하거나 켜거나 시작하지 않는다. 설치는 소유자가 §8의 순서로 한다.

| 파일 | 내용 |
|---|---|
| `systemd/victoriametrics.service`, `victorialogs.service` | 지표·로그 저장소. 보관 1년, `127.0.0.1` |
| `systemd/vmalert-metrics.service`, `vmalert-logs.service` | 규칙 평가기 둘(지표 10초, 로그 30초) |
| `systemd/alertmanager.service`, `grafana.service` | 알림 전달, 화면 |
| `systemd/tg-relay.service` | Alertmanager에서 Telegram으로 가는 중계 `tg-relay`(`127.0.0.1:18081`, 실행 파일은 이 저장소의 crate `tg-relay`, §10, ADR-042) |
| `systemd/trading.slice` | 거래 서비스의 CPU 가중치와 메모리 예약 |
| `systemd/md-collector@.service` | 거래소마다 수집기 하나(인스턴스 = 거래소) |
| `systemd/md-lake-seal@.service`, `.timer` | 매시 5분 봉인 |
| `systemd/md-archiver@.service`, `.timer` | 매일 01:10 L1 만들기 |
| `systemd/crypto-lake-audit@.service`, `.timer` | 매일 02:30 레이크 감사: 최근 9일 중 바뀐 날짜의 verify, qdp 감사기, Bybit 체결 파일과의 값 비교(§4.1) |
| `systemd/oms-node.service`, `watcher.service`, `oms-projector.service` | OMS(사람만 시작), 워처(부팅 때 시작), 프로젝터(§13) |
| `systemd/oms-export.service`, `.timer` | 매일 03:30 저널의 끝난 날짜를 레이크 `crypto/trading/`에(§13.7) |
| `systemd/daily-job-alert@.service`, `daily-job-resolve@.service` | 일일 작업 넷(봉인, 아카이버, 감사, 내보내기)의 `OnFailure=`·`OnSuccess=` 처리기(인스턴스 = 작업 단위의 전체 이름). 실패하면 Alertmanager에 `DailyJobFailed`(P2)를 올리고 다음 성공에 해소한다(§4, §9, ADR-043). 그 뒤 둘 다 작업의 결과·걸린 시간·메모리·CPU를 VictoriaMetrics에 올린다(D6, §12.11, ADR-045). 실행 파일은 이 저장소의 crate `daily-job-alert` |
| `polkit/50-hl-oms-watcher-stop.rules` | 워처의 사용자 `hloms`가 `oms-node.service`를 멈추는 것만 허락(§13.1, ADR-036) |
| `bin/crypto-lake-audit.sh` | 감사 단위가 돌리는 스크립트(POSIX `sh`, GNU `find`·`date`, `curl` 필요) |
| `install.toml` | 저장소 파일 → 설치 경로와 권한, 그리고 이 저장소에서 빌드해 스택 단위가 돌리는 실행 파일(`[[binary]]`)(§8) |
| `venues.toml` | 이 PC가 수집하는 거래소 `venues`와 OMS가 거래하는 거래소 `trading`(둘 다 `bybit`). 거래소마다 생존 규칙이 있어야 한다(§9) |
| `vmalert/metrics/market-data.rules.json`, `lake.rules.json`, `system.rules.json`, `oms.rules.json`, `watcher.rules.json` | 지표 알림 규칙(vmalert-metrics). 알림마다 등급과 할 일(§9) |
| `vmalert/metrics/lake-dag.rules.json`, `grafana/dashboards/d7-lake-dag.json` | 레이크 작업의 상태 판정과 DAG 화면 D7. **손으로 고치지 않는다**: `crates/lake-dag/src/lib.rs`를 고치고 `cargo run -p xtask -- docs`를 돌린다. 판정 기준은 [docs/generated/lake-dag.md](../generated/lake-dag.md), 이유는 ADR-051 |
| `vmalert/logs/market-data-logs.rules.json` | 로그 알림 규칙과 기록 규칙 하나(수집기 오류 줄 수 `md_collector_error_lines_5m`, vmalert-logs가 VictoriaMetrics에 씀)(vmalert-logs, `type: vlogs`) |
| `vmalert/tests/*.test.json` | 지표 규칙 파일마다 하나인 `vmalert-tool unittest` 파일(설치하지 않음, §11) |
| `victoriametrics/scrape.json` | VictoriaMetrics가 15초마다 스택 다섯(VM, VL, vmalert 둘, Alertmanager)의 `/metrics`를 긁는 설정 |
| `metrics.toml` | 지표 목록: 규칙이 쓰는 지표 이름과 라벨, 그 이름을 내보내는 소스 파일(설치하지 않음, §7) |
| `alertmanager/alertmanager.json` | 알림 전달: 등급별 경로, 묶음, 억제 규칙, Telegram 수신자와 문자 모양(§10) |
| `grafana/grafana.ini` | Grafana 설정: 자리 표시 주소, 저장 경로, 끈 기능(§12) |
| `grafana/provisioning/datasources/hl-oms.yaml`, `grafana/provisioning/dashboards/hl-oms.yaml` | Grafana의 데이터 소스 둘과 대시보드 제공자(§12) |
| `grafana/dashboards/d1-trading.json`, `d2-market-data.json`, `d3-system.json`, `d4-events.json`, `d5-market-data.json`, `d6-pipeline.json` | 대시보드 D1(거래), D2(시세 수집 감시), D3(시스템), D4(사건 타임라인), D5(시세 데이터), D6(하루 데이터 파이프라인)(§12) |

모든 JSON 파일은 도구가 읽는 YAML이기도 하다(JSON은 YAML이다). 주석을 쓸 수 없으므로 알림마다 `annotations.summary`에 뜻과 할 일을 적었다.

Grafana는 `grafana.ini`의 자리 표시 주소 `192.0.2.1`을 이 PC의 Tailscale 주소로 바꾸기 전에는 시작하지 않는다(§12.1).

배치 검사(`cargo test --locked -p xtask --test deploy`)가 이 파일들을 읽고 규칙을 확인한다(§7). CI의 `cargo test --workspace`에도 들어간다.

## 2. 저장 위치

| 경로 | 무엇 | 장치 |
|---|---|---|
| `/mnt/nvme/lake` | 레이크(L0·L1·감사 결과) | 970 EVO Plus |
| `/mnt/nvme/observability/victoria-metrics` | 지표 | 같음 |
| `/mnt/nvme/observability/victoria-logs` | 로그 | 같음 |
| `/mnt/nvme/observability/alertmanager` | 침묵·알림 상태 | 같음 |
| `/mnt/nvme/observability/grafana` | Grafana 데이터와 플러그인 | 같음 |
| `/mnt/nvme/hl-oms-journal` | OMS 저널. 데이터 디렉터리 `data`는 OMS만 쓰고 워처·프로젝터·내보내기는 읽기만 한다(§13) | 같은 장치의 전용 파일 시스템 |
| `/var/lib/hl-oms` | 킬 마커 `kill.marker`(OMS와 워처의 `StateDirectory`, 0700 `hloms`) | `/` |
| `/var/lib/oms-projector` | 프로젝터의 커서 | `/` |

- 저장소마다 `/mnt/nvme` 아래 자기 디렉터리를 쓴다. 배치 검사가 `-storageDataPath`, `--storage.path`, `LAKE=`, `--lake` 값이 `/mnt/nvme/` 아래가 아니면 실패한다(`${LAKE}`는 단위의 `Environment=LAKE=` 값으로 바꿔 본다). 플래그는 도구가 읽는 모든 철자로 읽는다: 대시 하나나 둘, `이름=값`이나 `이름 값`, 따옴표. 저장소마다(VM, VL, Alertmanager, 봉인, 아카이버) 이 플래그가 꼭 한 번 있어야 한다: 없으면 도구가 상대 경로의 기본값에 쓴다.
- OMS 저널은 고정 크기(약 64 GB, 설계값) ext4 파일 시스템에 둔다. 예: 이미지 파일 `/mnt/nvme/hl-oms-journal.img`를 loop 장치로 `/mnt/nvme/hl-oms-journal`에 붙인다(운영 항목 X10). 레이크나 지표가 디스크를 채워도 저널이 쓸 자리가 남는다. 공간만 나누고 지연은 나누지 않는다(같은 장치).
- 저널을 `/`(980 500GB)에 두지 않는다. 그 장치는 지연 수용 기준을 넘었다(ADR-012: p99 27.2 ms, 기준 20 ms).

## 3. 단위와 메모리 상한

| 단위 | 사용자 | 듣는 곳 | MemoryMax | 다시 시작 |
|---|---|---|---|---|
| `victoriametrics` | `hlobs` | 127.0.0.1:8428 | 1G | 실패 시 5초 뒤 |
| `victorialogs` | `hlobs` | 127.0.0.1:9428 | 1G | 같음 |
| `vmalert-metrics` | `hlobs` | 127.0.0.1:8880 | 200M | 같음 |
| `vmalert-logs` | `hlobs` | 127.0.0.1:8881 | 200M | 같음 |
| `alertmanager` | `hlobs` | 127.0.0.1:9093, 클러스터 포트 없음 | 100M | 같음 |
| `grafana` | `hlobs` | `grafana.ini`의 주소(Tailscale) | 512M | 같음 |
| `tg-relay` | `hlobs` | 127.0.0.1:18081 | 50M | 같음 |
| `md-collector@<거래소>` | `hllake` | — | 1G(Bybit) | 항상, 2초 뒤 |
| `md-lake-seal@<거래소>` | `hllake` | — | 1G | 타이머 |
| `md-archiver@<거래소>` | `hllake` | —(`127.0.0.1:8428`에 보냄) | 4G | 타이머 |
| `crypto-lake-audit@<거래소>` | `hllake` | — | 4G | 타이머 |
| `oms-node` | `hloms` | 설정의 `[http] listen`(루프백) | 512M | **안 함**(사람이 시작) |
| `watcher` | `hloms` | — | 100M | 실패 시 5초 뒤, 종료 코드 2는 안 함 |
| `oms-projector` | `hlobs`(보조 그룹 `hloms`) | — | 100M | 실패 시 10초 뒤 |
| `oms-export` | root | — | 4G | 타이머 |
| `daily-job-alert@<작업 단위>`, `daily-job-resolve@<작업 단위>` | `hlobs` | —(`127.0.0.1:9093`과 `127.0.0.1:8428`에 보냄) | 32M | 안 함(작업 단위의 `OnFailure=`·`OnSuccess=`가 시작, 시작 제한 90초) |

- 상한은 설계 §8.5(TN 표 8-6)의 값이다. `tg-relay`의 50M은 설계에 없는 판단(모델 아님)이다: 디버그 빌드의 시작 직후 RSS가 8.6 MB였다(이 PC, 요청 중의 값은 재지 않음, ADR-042). 처리기 둘의 32M도 판단(모델 아님)이다: 이 PC에서 디버그 빌드 처리기의 최대 RSS 2.3 MB, 그것이 부른 `systemctl show`의 7.9 MB를 쟀다(`/usr/bin/time`, ADR-043). 지표도 올리게 된 뒤(ADR-045) 네 작업 단위로 다시 재니 `systemctl show`를 포함한 최대 RSS가 7.7~8.1 MB였다(2026-12-05). 배치 검사가 이 표와 다르면 실패한다(`MemoryMax`는 바이트로 비교, `1024M` = `1G`).
- VictoriaMetrics `-retentionPeriod=1y`, `-memory.allowedBytes=600MiB`(설계 §8.5 "약 0.6 GB"), VictoriaLogs도 1년과 600MiB(600MiB는 판단(모델 아님)). 기본 보관은 VM 1개월, VL 7일이다.
- vmalert는 `-rule.evalDelay` 기본값(30초)을 쓴다. 규칙은 30초 전의 저장소를 본다. vmalert 둘은 VM·VL·Alertmanager 뒤에 시작하되(`After=`) `Requires=`는 없다: VM을 다시 시작해도 vmalert가 멈추지 않는다.
- 스택 단위는 `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`이고 자기 데이터 디렉터리만 쓴다(`ReadWritePaths=`, vmalert와 `tg-relay`는 없음). 배치 검사가 이 설정과 `Restart=on-failure`, `RestartSec=5`, 그리고 `Requires=`·`Requisite=`·`BindsTo=`·`PartOf=`가 없음을 고정한다.
- 일일 작업 처리기 둘은 `oneshot`이고 같은 격리 넷에 쓰는 곳이 없으며 다른 단위에 묶이지 않는다(U18). 다시 시작하지 않는다: 한 번의 실행 안에서 다시 시도한다. 네트워크는 루프백뿐이다(`IPAddressDeny=any`, `IPAddressAllow=localhost`, U25).
- 아카이버의 네트워크는 루프백뿐이다(`IPAddressDeny=any`, `IPAddressAllow=localhost`): 날짜마다 내용 지표를 `--vm 127.0.0.1:8428`로 보낸다(U26, ADR-046).
- 시세 단위(수집기, 봉인, 아카이버, 감사)는 지금처럼 root로 돈다(레이크의 소유자를 옮기지 않는 한. 소유자가 정할 것: ADR-035 §8).

### 3.1 수집기의 보호 설정 (TN 표 8-6a)

| 설정 | 뜻 |
|---|---|
| `Slice=trading.slice` | 거래 서비스 묶음에 들어간다 |
| `OOMScoreAdjust=-900` | 메모리가 모자라 커널이 프로세스를 죽일 때 거의 마지막에 고른다 |
| `MemorySwapMax=0` | 스왑으로 밀려나지 않는다(밀리면 받기가 늦어진다) |
| `MemoryMin=512M` | `MemoryMax`의 절반. 이만큼은 다른 프로세스 때문에 회수되지 않는다 |
| `IOWeight=1000` | 디스크 입출력 가중치. 이 PC의 스케줄러에서는 효과가 없을 것으로 본다(표 8-6a) |
| `Restart=always`, `RestartSec=2` | 죽으면(메모리 상한 초과 포함) 약 2초 뒤 다시 뜬다 |
| `StartLimitIntervalSec=0` | 시작 횟수 제한 없음. 기본(10초에 5번)이면 `RestartSec=2`에서 수집기가 영영 멈출 수 있다(판단(모델 아님)) |
| `WatchdogSec=30s`, `Type=notify` | 쓰기 루프의 박동이 30초 없으면 systemd가 죽이고 다시 띄운다 |
| `RestartPreventExitStatus=2` | 설정 오류(종료 코드 2)는 다시 시작해도 낫지 않으니 다시 띄우지 않는다 |

- **재시작 지연을 늘리지 않았다**(`RestartSteps=`, `RestartMaxDelaySec=` 없음, 배치 검사가 거부). systemd 문서는 재시작 횟수가 언제 0으로 돌아가는지 말하지 않는다. `Restart=always`에서 돌아가지 않는다면 수명 중 다섯 번째 충돌 뒤의 모든 재시작이 최대 지연을 기다리고 그만큼 원본 데이터를 잃는다(확인 안 함). 대가: 시작하자마자 죽는 수집기는 사람이 멈출 때까지 약 2초마다 거래소에 다시 접속한다(소유자가 정할 것: ADR-035 §8).
- 다른 거래소를 더하면 그 거래소의 `MemoryMax`(설계 0.5 GB)와 `MemoryMin`(그 절반)을 drop-in(`/etc/systemd/system/md-collector@<거래소>.service.d/*.conf`)에 쓰고, `trading.slice`의 `MemoryMin`을 그 거래소의 `MemoryMin`만큼 손으로 올린다. 배치 검사는 템플릿 파일 하나의 `MemoryMin`만 세고 인스턴스 수와 drop-in은 읽지 못한다.
- `trading.slice`: `CPUWeight=1000`, `MemoryMin=512M`. cgroup v2에서 자식의 실제 `memory.min`은 조상의 값으로 제한된다(커널 문서 `Documentation/admin-guide/cgroup-v2.rst`, memory.min). 그래서 슬라이스는 그 안 모든 단위의 `MemoryMin` 합 이상을 예약해야 한다. 단위를 슬라이스에 더하면 슬라이스의 `MemoryMin`도 올린다. 배치 검사가 합보다 작으면 실패한다.
- 수집기 설정의 `telemetry.slow_ms`(기본 10 000)는 20 000 이하로 둔다. 생존 알림 규칙(심박이 60초 없음)과 남은 일수 알림의 준비 시간(12시간)이 이 주기로 오는 값에 기댄다. 배치 검사는 `/etc/md-collector/<거래소>.toml`을 읽지 못하므로 이것은 사람이 지킨다.

## 4. 타이머와 하루 순서

| 타이머 | 시각(UTC) | 서비스 | 상한 |
|---|---|---|---|
| `md-lake-seal@.timer` | 매시 5분 | `md-lake seal`: 닫힌 시간 봉인, 날짜가 끝났으면 일별 봉인 | 1G, 시작 6시간 |
| `md-archiver@.timer` | 매일 01:10 | `md-archiver run`: 일별 봉인된 날짜 중 L1이 없는 것을 오래된 순으로, 날짜마다 내용 지표를 VictoriaMetrics에(ADR-046) | 4G, 시작 6시간 |
| `crypto-lake-audit@.timer` | 매일 02:30 | `crypto-lake-audit.sh`: 최근 9일 중 바뀐 날짜 verify → qdp 감사기 → 값 비교 | 4G, 시작 6시간 |

- 하루 순서: 00:05 23시 봉인과 일별 봉인 → 01:10 아카이버(여유 65분, 판단(모델 아님)) → 02:30 최근 9일 중 바뀐 날짜의 `md-lake verify` → 감사(02:30은 판단(모델 아님)).
- **매일 볼 때는 D6를 먼저 본다**(§12.11): 계보 글이 이 순서와 단계마다의 경로·패널을, 작업 표가 작업마다 마지막 결과(성공/실패)·마지막 성공 뒤 지난 시간·걸린 시간·메모리 최대치와 상한·CPU를, 아래 패널이 하루치 원본 양·검증 안 된 파일·L0 쓰기 오류를 보인다. 처리기가 작업이 끝날 때마다 이 값을 올린다(ADR-045). 계보 글 아래의 통계가 "어제 데이터 완료"(L1이 어제까지 있고 오늘 00:00 UTC 뒤 감사가 돎)와 단계마다의 나이를, 맨 아래 행 "내용 (날짜별)"이 날짜마다 표별 행 수·빈 구간 종류·중복·원본 크기·가격 폭을 7일 중앙값과 함께 보인다(ADR-046). 표에 실패가 있거나 줄이 비면 아래의 `DailyJobFailed`와 확인 명령으로 간다. 12:00 KST까지 어제가 L1에 없으면 `LakeDailyIncomplete`(P2, §9)가 온다.
- 모든 타이머는 `Persistent=true`다. PC가 꺼져 놓친 실행은 다음 부팅 때 한 번 돈다. 그러면 세 타이머가 부팅 때 함께 울린다. 감사 단위의 `After=md-archiver@%i.service`가 두 시작 작업이 함께 대기할 때 아카이버를 먼저 세운다. 그래도 감사가 먼저 돌면 L1이 없는 날짜는 `fail`이 아니라 `not_audited`이고 다음 날 감사된다. 배치 검사가 세 타이머의 `OnCalendar`와 `Persistent`를 고정한다.
- **일일 작업 잠금.** 아카이버와 감사의 명령은 `/usr/bin/flock /run/lock/hl-oms-daily.lock …`로 시작한다. 일일 작업(모든 거래소의 아카이버와 감사, 뒤에 더할 일일 작업)은 한 번에 하나만 돌아 4G 상한이 더해지지 않는다. `flock`은 기다리고, `TimeoutStartSec=6h`(판단(모델 아님))가 기다림을 포함한 한 번의 실행을 묶는다. 잠금을 쓰는 단위는 모두 root로 돈다: `/run/lock`은 누구나 쓰는 sticky 디렉터리라 `fs.protected_regular`이 켜져 있으면 다른 사용자가 root가 만든 잠금 파일을 `O_CREAT`로 열지 못한다.
- **봉인의 6시간 제한**은 걸린 봉인을 끝낼 뿐이다. systemd는 돌고 있는 oneshot을 두 번 시작하지 않고, 봉인에는 자기 잠금이 있다(종료 코드 3). 짧은 제한이면 부하에서 오래 걸리는 시간이 매시 죽고 다시 시작해 영영 봉인되지 않는다. 제한에 걸려 죽은 봉인은 다음 시간에 봉인 기록부터 이어 한다.
- **아카이버 4G의 여유.** 아카이버는 토픽의 행을 시간마다 쓰므로 하루 행 수와 함께 커지는 것은 체결 ID 표뿐이다(ADR-048). 실측 2026-12-03(Bybit 두 종목, 체결 1,566만 행) 최대 RSS 1.77 GB([md-archiver.md](md-archiver.md) §5)라 4 GB에 그날 체결의 약 두 배 반까지 든다(판단(모델 아님)). 넘으면 그 날짜에서 상한에 걸려 죽고, 아카이버는 가장 오래된 날짜부터 만들므로 뒤 날짜도 모두 막힌다. 손실은 없다(L0는 남고 `--retain-l1-days`는 꺼져 있음). 사람이 잠금을 잡고 더 높은 상한으로 한 번 돌린다: `systemd-run --wait -p MemoryMax=8G /usr/bin/flock /run/lock/hl-oms-daily.lock /usr/local/bin/md-archiver run --venue <v> --lake /mnt/nvme/lake --threads 1`(8G는 예, 판단(모델 아님)). 위의 실측은 ADR-053 이전 값이다. ADR-053 뒤에는 체결이 가장 많던 2026-12-05(1,996만 행)에 `--threads 1`로 최대 RSS 1.19 GiB, 138초다.
- 배치 검사가 봉인·아카이버·감사의 `TimeoutStartSec=6h`(그리고 `TimeoutSec=` 없음), 아카이버의 `--threads`가 1이고 `RETAIN_ARGS=`가 비어 있으며 `--retain-l1-days`가 명령에 없음, 어느 단위에도 `EnvironmentFile=`이 없음(검사가 그 파일의 값을 읽지 못함)을 고정한다. `oneshot` 서비스에는 기본 시작 제한 시간이 없어, 제한이 없으면 걸린 아카이버가 일일 작업 잠금을 끝없이 쥔다.
- **실패 알림 `DailyJobFailed`** (ADR-043): 봉인·아카이버·감사·내보내기 단위가 실패하면 그 단위의 `OnFailure=daily-job-alert@%n.service`가 Alertmanager에 `DailyJobFailed`(P2)를 올리고 Telegram에 `[MON P2] DailyJobFailed <거래소> 발생 …`이 온다(소리 없음, §9). 문자에 단위, `Result`와 종료 코드(`Result=exit-code`일 때. 강제 종료·시간 초과처럼 다른 `Result`면 `ExecMainStatus=<값>`이라 적는다: 신호 번호일 수 있다. 의존 단위나 마운트가 실패해 돌지 못했으면 단위에 앞 실행의 `Result=success`가 남아 있으므로 "작업이 돌지 못함"과 `systemctl status <단위>`), 다음 할 일이 있다: `journalctl -u <단위>`로 원인을 보고, 아카이버의 메모리 상한(`Result=oom-kill`)이면 아래의 더 높은 상한으로 한 번 돌린다. 같은 단위가 다음에 성공하면 `OnSuccess=daily-job-resolve@%n.service`가 알림을 풀고 해소 문자가 온다. 실패한 적 없는 작업의 성공(매시 봉인, 하루 24번)은 문자를 만들지 않는다: 알림은 `unit`으로도 묶이므로(§10) 작업마다 묶음이 따로이고, Alertmanager는 한 번도 알리지 않은 묶음이나 울리는 알림이 없는 묶음의 해소만으로는 문자를 보내지 않는다(A-26). `alertname`과 `venue`로만 묶으면 같은 거래소의 다른 작업이 울리는 동안 그 묶음에 들어온 해소마다 `(해소) … 다시 성공` 문자가 간다. 봉인의 종료 코드 3(자기 잠금)은 성공이라 알리지 않는다. 다시 성공하지 않으면 알림은 26시간 뒤 저절로 끝나고(판단(모델 아님)), 그동안 4시간마다 되풀이된다. 단, Alertmanager가 다시 시작되면(재부팅 포함) 울리던 알림을 잃는다: Alertmanager는 침묵과 알림 기록만 디스크에 두고 알림은 두지 않으며, vmalert와 달리 처리기는 한 번만 올린다. 그 뒤로는 되풀이 문자가 없다. 재부팅은 작업 단위의 실패 상태도 지우므로 아래 `list-units --failed`도 비게 된다. 작업이 다음에 돌 때(정해진 시각, 또는 꺼진 동안 놓친 실행이면 부팅 때, `Persistent=true`) 여전히 실패하면 다시 알린다. 실패한 아카이버 실행, 감사의 날짜 하나 쓰기 오류(종료 코드 3), verify 실패(5), 내보내기의 레이크 쓰기·스키마 오류(종료 코드 1, §13.7)는 작업 자신의 지표가 없어 이 알림과 D6의 작업 표(처리기가 올린 `daily_job_last_ok` = 0, §12.11)만 보인다(§4.1).
- **알림이 오지 않을 때의 확인**: 어디가 죽었는지에 따라 다르다.
  - Alertmanager가 죽어 있으면 처리기는 2초 간격으로 네 번, 모두 30초 안에(판단(모델 아님)) 보내 보고 실패로 끝난다(종료 코드 1). 문자는 오지 않는다. 지표는 그래도 올리므로 D6 표에 실패가 보인다(VictoriaMetrics가 살아 있을 때). 처리기에는 `OnFailure=`가 없어 다른 것을 시작하지 않는다(고리 없음). 실패한 처리기는 `systemctl list-units --failed 'daily-job-*'`, 이유는 `journalctl -u 'daily-job-alert@*'`.
  - Alertmanager는 살아 있고 `tg-relay`가 죽어 있으면 Alertmanager가 알림을 받으므로(2xx) 처리기는 성공으로 끝난다: 실패한 처리기는 없다. 알림은 Alertmanager에 남고, Alertmanager는 Telegram 전송이 성공해야 알림 기록을 남기므로 묶음 간격(5분)마다 다시 보내 본다. 중계가 돌아오면 그때 문자가 늦게 온다(알림이 아직 울리는 동안: 26시간 안, Alertmanager가 다시 시작되지 않았을 때).
  - 위 두 경우(Alertmanager, `tg-relay`) 모두 작업 단위는 실패로 남으므로 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'`가 그것을 보여 준다(D3의 글 패널, §12.5): 재부팅이나 그 작업의 다음 성공까지. Alertmanager가 죽은 것은 `ObsComponentDown`, 중계가 죽은 것은 `AlertmanagerTelegramFailing`으로 대시보드에만 보인다(§9, §10).
  - VictoriaMetrics가 죽어 있으면 처리기는 알림을 보낸 뒤 지표를 같은 방식으로 30초 동안 보내 보고 실패로 끝난다(종료 코드 1, 실패한 처리기는 `systemctl list-units --failed 'daily-job-*'`). 알림과 문자는 그대로 간다. D6에는 그 실행이 빠지고 다음 실행이 새 값을 올린다. 아카이버도 날짜마다 30초씩 보내 보고 날짜를 모두 확정한 뒤 종료 코드 1로 끝난다(위 "내용 지표").
- **내용 지표** (ADR-046): 아카이버는 날짜를 확정할 때마다 그 날짜의 행 수·빈 구간 종류·중복·원본 크기·가격 폭·뒤집힌 호가를 그 날짜 끝 시각으로, 실행 끝에 `lake_l1_built_through_ts`(L1이 있는 가장 최근 날짜의 끝)와 `lake_archiver_waiting_dates`(봉인이 끝났는데 L1이 없는 날짜 수, 보통 0)를 지금 시각으로 VictoriaMetrics에 보낸다. 만들 날짜가 없어도 실행 끝의 둘은 보낸다. VictoriaMetrics가 받지 않으면(2초 간격 네 번, 모두 30초, 판단(모델 아님)) 확정한 날짜는 그대로 두고 다음 날짜로 가며, 모든 날짜 뒤 종료 코드 1로 끝난다: `DailyJobFailed`가 오고 문장과 `journalctl -u md-archiver@<v>`의 `metrics_not_pushed` 줄이 날짜를 적는다. 받지 않은 날짜의 묶음은 `crypto/l1/.md-archiver-<v>.metrics-pending`에 남고, 다음 실행(`--vm`)이 가장 먼저 같은 시각·같은 값으로 보내고 지운다. 남은 것이 있는 동안 실행은 종료 코드 1이라 다음 날 성공으로 알림이 풀려도 빠진 날짜가 숨지 않는다. 문장에 "not kept"나 "could not write"가 있는 날짜만 `--rebuild <날짜>..<날짜> --vm 127.0.0.1:8428`로 채운다(md-archiver.md 6절; 다시 보낸 표본은 저장소에 하나 더 남는다: A-29, U-25).
- `--retain-l1-days`(L1 지우기)는 꺼 둔다(`RETAIN_ARGS=` 비움). 켜기 전 두 조건: (1) 바로 앞에 `--full` 감사를 돌린다(qdp `docs/crypto/auditor.md`, "Run `--full` right before `md-archiver --retain-l1-days`"), (2) 밀린 날짜를 알리는 지표와 알림이 있다: `lake_l1_built_through_ts`와 `LakeDailyIncomplete`(ADR-046)가 그것이다. 그 전에는 죽은 아카이버 실행이 뒤 날짜를 모두 막아도 `DailyJobFailed`(그 실행의 실패)만 알렸다.

### 4.1 레이크 감사 (`crypto-lake-audit@<거래소>`)

감사 단위는 잠금 아래서 `crypto-lake-audit.sh <거래소>` 하나를 돌린다. 스크립트는 이 순서로 한다:

1. `venue`(인자), `LAKE`, `STATE_DIRECTORY`, `QDP_CHECKOUT`, `UV`, `MD_LAKE` 중 빈 것이 있으면 stderr에 한 줄 쓰고 종료 코드 2로 멈춘다. 아무 파일도 쓰지 않는다.
2. 어제부터 9일 전까지 UTC 날짜마다(9는 판단(모델 아님)): 그 날짜에 봉인된 `*.qraw.zst` 파일이 `crypto/l0/venue=<v>/` 아래 하나라도 있고, 다음 중 하나이면 `md-lake verify`를 돌린다.
   - verify 결과 `crypto/l0/_verify/venue=<v>/date=<d>.json`이 없다.
   - 확인 도장 `/var/lib/qdp-crypto-audit/verify-<v>-<d>.stamp`가 없다.
   - 그 날짜의 봉인 파일 중 도장 뒤에 상태가 바뀐(ctime) 것이 있다(`find -cnewer`).
   - 도장의 시각이 지금(스크립트 시작 시각)보다 뒤다. 도장을 찍은 뒤 시계가 뒤로 갔다는 뜻이고, 그런 도장은 그 사이 봉인된 파일을 가리므로 없는 것으로 본다.

   봉인 파일이 없는 날짜(PC가 꺼진 날, 설치 전)는 건너뛴다. 빈 결과를 쓰지 않기 위해서다.
3. verify는 이렇게 한다: 도장 `….stamp.new`를 찍고 1초 쉰 뒤 verify를 돌린다. 성공하면 `….stamp.new`를 `….stamp`로 옮긴다(`mv`는 찍은 시각을 지킨다). 실패하면 stderr에 쓰고 옛 도장을 두고 다음 날짜로 간다.
   - 도장을 verify **전에** 찍는 이유: 일별 봉인은 일일 작업 잠금 밖에서 돈다. verify는 날짜의 파일을 한 번 나열하고 끝에 결과를 쓴다. 나열 뒤에 `.partial`에서 이름이 바뀐 파일은 결과에 없고, 그 ctime은 결과 파일보다 오래다. 결과 파일과 비교하면 그 날짜를 다시 고르지 않는다. 도장과 비교하면 그 파일이 더 새로우므로 다음 실행이 다시 verify한다.
   - ctime인 이유: 이름 바꾸기는 파일의 ctime을 바꾸고 mtime은 그대로 둔다. `-newer`(mtime)는 그런 파일을 놓친다. 1초 쉬는 이유: 커널 시각은 거칠어서 찍기와 같은 틱의 이름 바꾸기는 같은 시각이 되고, `-cnewer`는 "더 새로움"만 센다.
   - 도장과 파일의 ctime은 둘 다 벽시계 시각이다. 한 verify 실행 **도중** 시계가 뒤로 가면(운영자, 또는 재시작 뒤 chrony의 `makestep 1 3`) 그 실행 중 봉인된 파일의 ctime이 도장보다 앞설 수 있고, 그 날짜를 다시 고르지 않는다. 위의 "지금보다 뒤인 도장" 검사는 이 경우를 잡지 못한다. 02:30 UTC 무렵에 `clock_step`이 보이면 9개 날짜를 손으로 verify한다(아래 명령).
   - 도장은 거래소·날짜마다 빈 파일 하나이고 지우지 않는다(거래소마다 1년 약 365개, 판단(모델 아님)).
4. `cd /opt/qdp-crypto`(실패하면 종료 코드 2, 감사기를 돌리지 않음) 뒤 `uv run --no-sync python -m quant_data.crypto audit --lake /mnt/nvme/lake --venue <v> --state /var/lib/qdp-crypto-audit/audit-<v>.json --vm-url http://127.0.0.1:8428`. 상태 파일은 레이크 밖이다(감사기의 조건). 감사기는 근거가 있는 모든 날짜를 감사하고 날짜마다 verify 결과를 읽는다. verify 결과가 없는 날짜의 봉인 파일은 `lake_audit_not_audited_files`에 센다.
5. 값 비교([ADR-054](../adr/ADR-054-lake-values-against-the-venue-file.md)). 감사기가 실패해도 돈다. `values --wanted`가 적은 Bybit 체결 파일(`https://public.bybit.com/trading/…`)을 `curl`로 `/var/lib/qdp-crypto-audit/venue-files/`에 받고, `values --files`가 `lake_house`의 체결과 호가를 비교한 뒤, 받은 파일을 지운다. 한 번에 오래된 것부터 7일치, 날짜마다 약 250 MB와 1분이다. 결과는 `/var/lib/qdp-crypto-audit/values-<v>.json`과 저널에 남는다. 결과의 뜻은 qdp `docs/crypto/values.md`에 있다.

**9일인 이유.** 일별 봉인의 되돌아보기는 `last_closed`의 날부터 7일이다. N일 00:05 봉인은 N−8일을, 02:30 뒤의 봉인은 N−7일을 아직 봉인할 수 있다. 9일 창이면 N일 감사가 N−1…N−9, N+1일 감사가 N…N−8을 보므로, 보통의 봉인 실행이 닿는 날짜는 모두 어떤 다음 감사의 창에 든다.

**창보다 오래된 날짜는 손으로 verify한다.** 밀린 봉인이 한꺼번에 풀린 뒤(첫 봉인 시간부터 모든 날짜를 봉인함)나 `md-lake seal-days --from D`를 돌린 뒤, 9일보다 오래된 날짜마다 한 번:

```sh
md-lake verify --venue <v> --lake /mnt/nvme/lake --date <YYYY-MM-DD> --json
```

다음 감사가 그 결과를 읽는다. verify가 계속 실패하는 날짜(예: 읽을 수 없는 봉인 파일)도 같다: 스크립트는 그 날짜가 창 안에 있는 9일 동안만 매일 다시 verify하고 종료 코드 5를 낸다. 9일이 지나면 어떤 실행도 다시 시도하지 않고 단위는 다시 초록이 된다(그때 `DailyJobFailed`도 풀린다). 그 전에 원인을 고치고 손으로 verify한다.

**종료 코드와 어디서 보이나** (알림은 §9)

| 코드 | 뜻 | 어디서 보이나 |
|---|---|---|
| 0 | 감사 끝, verify 실패 없음 | — |
| 1 | 감사기가 `fail` 날짜를 찾음 | `LakeAuditFailed`(P2) |
| 1 | Python 자체의 예외(감사기가 잡지 않는 것)나 깨진 `.venv`(`--no-sync`는 고치지 않음). 아무것도 보내지 않음 | 36시간 뒤 `LakeAuditStale`(P2). `journalctl -u crypto-lake-audit@<v>`에 traceback이 있으면 이 경우, `audit: <날짜>` 줄이면 위의 경우 |
| 2 | 사용 거부: 스크립트의 빈 설정·없는 qdp 체크아웃, 또는 감사기의 사용·상태 거부 | 36시간 뒤 `LakeAuditStale` |
| 3 | 쓰기 오류나 버그. 지표를 보내기 전이면 | 36시간 뒤 `LakeAuditStale` |
| 3 | 날짜 하나의 쓰기 오류. 감사기는 `lake_audit_last_run_ts`를 보내고 그 날짜를 상태에서 지운다 | `DailyJobFailed`(P2)와 D6 작업 표만(§4). 알림이 오지 않을 때는 `systemctl list-units --failed` |
| 4 | 지표 보내기 실패 | 36시간 뒤 `LakeAuditStale` |
| 5 | 감사기는 성공, verify 하나 이상이 돌지 못함(`md-lake verify`의 오류 종료, 나열·도장 쓰기 실패; 감사기는 5를 쓰지 않음). verify가 손상(예: `framing_errors`)을 찾으면 verify는 0으로 끝나고 손상은 감사기의 `fail`(코드 1)과 D7의 `verify_raw` FAIL로 보인다 | `DailyJobFailed`(P2)와 D6 작업 표만(§4). 다음 실행이 그 날짜를 다시 verify하고, 성공하면 알림이 풀린다. 단 그 날짜가 9일 창 안에 있는 동안만이다(위의 "창보다 오래된 날짜") |
| 6 | 감사기와 verify는 성공, 값 비교가 차이를 찾았거나 돌지 못했거나, 3일이 넘은 날짜의 Bybit 파일이 없음 | `DailyJobFailed`(P2). `journalctl -u crypto-lake-audit@<v>`의 `"status": "fail"` 줄에 날짜와 종류가 있다. 비교한 날짜는 다시 비교하지 않으므로 다음 날 알림이 풀려도 차이는 남아 있다 |
| 그 밖 | `uv` 자신의 오류 코드를 그대로 넘김 | 36시간 뒤 `LakeAuditStale` |

0이 아닌 코드는 모두 단위를 실패로 남기고, 그래서 모두 `DailyJobFailed`(P2)도 보낸다(위 표의 다른 알림과 함께). 모두 실제로 볼 일이다.

- **손으로 돌리기**: `systemctl start crypto-lake-audit@<v>.service`. 스크립트를 systemd 밖에서 바로 돌리면 `STATE_DIRECTORY`가 비어 종료 코드 2로 멈춘다(도장과 상태 파일이 `/`로 가지 않게).
- **KR 파이프라인은 건드리지 않는다.** `/opt/qdp-crypto`는 qdp main의 전용 체크아웃이고 자기 `.venv`가 있다(`uv sync --frozen` 한 번). KR 파이프라인의 체크아웃(`/mnt/nvme/gitproject/` 아래)을 쓰지 않는다. 배치 검사가 그 경로를 이름한 배치 파일과 레이크 아래의 `--state`를 거부한다.
- **쓰는 곳.** 단위는 `crypto/l0`과 `crypto/l1`을 읽기만 하고 `crypto/l0/_verify`(verify)와 `crypto/audit`(감사기)에만 쓴다(`ReadOnlyPaths=`, `ReadWritePaths=`; systemd는 더 구체적인 경로를 따르므로 읽기 전용 `l0` 안의 `_verify`에 쓸 수 있다). 이 넷 중 하나라도 없으면 단위가 준비 단계에서 실패한다(§8).

### 4.2 이 PC가 멈추거나 메모리가 모자랄 때 (`VmalertIterationMissed`, `HostMemoryLow`, `HostSwapHigh`, 수집기의 `ObsMemoryNearCap`)

값은 수집기가 `slow_ms`(10초)마다 `/proc`과 자기 cgroup에서 읽어 올린다(ADR-047, ADR-049). D3의 "이 PC가 무엇 때문에 멈췄나", "이 PC 메모리와 스왑이 남았나", "메모리 사용률", "CPU를 얼마나 쓰나"에서 본다.

- **`VmalertIterationMissed`(P2).** vmalert가 규칙을 제때 평가하지 못했다. 대개 이 PC 전체가 잠깐 멈춘 것이다. 놓친 규칙 그룹이 몇 개든 알림은 하나이고, 문자 끝에 원인이 있다(ADR-049):

  `원인 추정(이 PC, 지난 20분 중 가장 나빴던 10분): 메모리 부족. 메모리 때문에 멈춘 시간 140초, 디스크 120초, CPU 30초. 남은 메모리 최저 0.5GiB(전체의 2%), 스왑 남은 최저 0.0GiB. 커널 강제 종료 2번(작업 상한에 걸린 것 포함).`

  창이 20분인 것은 알림이 멈춤 뒤 10분 동안 울리기 때문이다: 10분만 보면 해소 문자에서 원인이 사라진다. 멈춘 시간은 커널의 PSI다. 메모리와 디스크는 일하려던 작업이 **모두** 기다린 시간(`full`)이다. CPU는 작업이 **하나라도** 차례를 기다린 시간(`some`)이다(이 PC 전체의 CPU `full`은 늘 0이라 쓸 수 없다). 그래서 CPU는 평소에도 10분에 평균 61초다(2026-12-08, 부팅 뒤 20일 평균). 셋 중 가장 큰 것이 5초(판단(모델 아님)) 이상이면 그것을 원인으로 적는다. 첫 낱말마다 할 일:

  | 문자의 말 | 할 일 |
  |---|---|
  | `메모리 부족` | `systemd-cgtop -m -n 1`로 많이 쓰는 단위를 찾고, 연구 작업(§5)이면 멈춘다(`systemctl --user stop <단위>`). 거래 단위(`trading.slice`)는 멈추지 않는다. 강제 종료가 있었으면 `journalctl -k -g 'Out of memory|oom-kill'`로 무엇이 끝났는지 본다 |
  | `디스크가 느림` | `sudo iotop -oa`로 많이 읽고 쓰는 프로세스를 찾고 연구 작업이면 멈춘다. `df -h`와 `journalctl -k -p err`로 디스크가 찼거나 고장인지 본다. 남은 메모리 최저가 10% 아래면 메모리가 모자라 디스크에서 다시 읽은 것일 수 있다: `메모리 부족`의 할 일을 한다 |
  | `CPU 부족` | `top`으로 CPU를 많이 쓰는 프로세스를 찾고 연구 작업이면 멈춘다. 메모리나 디스크도 5초를 넘었으면 그 할 일을 먼저 한다(CPU는 평소에도 크다, 결정 U-28) |
  | `이 PC는 멈추지 않았다: VictoriaMetrics·VictoriaLogs 자체를 본다` | `systemctl status victoriametrics victorialogs vmalert-metrics vmalert-logs`, 그 단위의 `journalctl`, D3의 "메모리 사용률" |
  | `원인 정보 없음(수집기가 PC 지표를 올리지 않음)` | 수집기가 죽었거나(`systemctl status md-collector@<v>`) 이 지표가 없는 옛 판이다. `free -g`, `journalctl -k -g 'Out of memory|oom-kill'`로 직접 본다 |

  원인 대신 `error evaluating template`으로 시작하는 글이 오면 그때 저장소가 문구의 질의에 답하지 못한 것이다. 알림 자체는 맞다: D3의 패널에서 원인을 본다.
- **`HostMemoryLow`(P2, 쓸 수 있는 메모리 < 10%, 10분).** 무엇이 쓰는지 본다: `systemd-cgtop -m -n 1`(단위별), `ps -eo pid,rss,cmd --sort=-rss | head`. 일일 작업(아카이버 `MemoryMax=4G`, 봉인 1G)이 도는 시각인지 §4의 표와 맞춘다. 연구 작업(§5)이면 그것을 멈춘다(`systemctl --user stop <단위>`). 거래 단위(`trading.slice`: 수집기, OMS, 워처, 프로젝터)는 멈추지 않는다. 수집기·OMS·워처는 `MemoryMin`만큼 회수되지 않고 `OOMScoreAdjust=-900`이라 커널이 거의 마지막에 고른다(§3, §3.1). 관측 도구가 원인이면 그 단위의 `MemoryMax` 안에서 끝나므로 주간 검토에서 본다.
- **`HostSwapHigh`(P3, 스왑 > 80%, 30분, 대시보드만).** 스왑 자체는 고장이 아니다. 어느 프로세스가 스왑에 있는지 본다: `grep VmSwap /proc/[0-9]*/status | sort -t: -k3 -n | tail`. 수집기는 스왑하지 않는다(`MemorySwapMax=0`). 오래 쓰지 않은 프로세스면 그대로 두고, 연구 작업이면 끝난 뒤 풀리는지 본다. 스왑을 비우려고 `swapoff -a`를 돌리지 않는다(쓸 수 있는 메모리가 스왑보다 작으면 커널이 프로세스를 끝낸다). 계속 울리면 주간 검토에서 연구 작업의 `MemoryHigh`나 스왑 크기를 정한다. 2026-12-05에는 스왑 92%가 차 있었다(ADR-047).
- **수집기의 `ObsMemoryNearCap`(P3, 자기 cgroup 상한의 90%, 10분).** D3 메모리 패널에서 수집기 선이 늘어나는 추세인지 본다. `memory.current`는 파일 캐시를 포함하므로 상한에 가까우면 커널이 캐시를 먼저 되찾는다: 오르내리며 머물면 캐시일 수 있고, 계속 오르면 받기 대기열이 차는 것이다. D2의 "받았지만 아직 저장 못 한 데이터"(`md_queue_bytes`)가 차 있으면 디스크가 느린 것이다. 상한에 닿으면 수집기는 강제 종료되고 약 2초 뒤 다시 뜬다(그동안의 시세를 잃음). 상한은 바꾸지 않고(설계 U6) 주간 검토에서 정한다.

## 5. 연구 작업

연구 작업(백테스트, 큰 질의)은 이렇게 돌린다:

```sh
systemd-run --user --slice=research.slice -p MemoryHigh=8G -p CPUWeight=50 <명령>
```

`MemoryHigh=8G`를 넘으면 그 작업이 먼저 회수·감속되고, `CPUWeight=50`이면 `trading.slice`(1000)와 다툴 때 CPU를 적게 받는다(설계 R5). 이 둘 없이 셸에서 바로 돌린 큰 작업은 수집기와 같은 무게로 경쟁한다.

## 6. 시계(chrony)

`/etc/chrony/chrony.conf`에 다음 한 줄을 둔다:

```text
makestep 1 3
```

chrony가 시작한 뒤 첫 세 번의 갱신에서만 1초가 넘는 차이를 한 번에 옮기고(step), 그 뒤로는 천천히 맞춘다(slew). 운영 중 시계가 뒤로 뛰면 수집기의 수신 시각이 거꾸로 가기 때문이다.

그래도 뒤로 뛰면 이렇게 남는다:

1. 수집기는 연결마다 수신 시각이 앞 프레임보다 작으면 세션 파일에 `clock_step` 노트를 쓴다(`detail.back_ns` = 거꾸로 간 나노초).
2. 아카이버는 그 노트를 L1 `crypto/l1/gap/venue=<v>/date=<d>/day.parquet`의 `kind = 'clock_step'` 행으로 옮긴다(`detail`은 JSON 문자열).

   ```sql
   -- DuckDB
   SELECT conn_id, start_recv_ns, json_extract(detail, '$.back_ns') AS back_ns
   FROM read_parquet('/mnt/nvme/lake/crypto/l1/gap/venue=bybit/date=2026-12-01/day.parquet')
   WHERE kind = 'clock_step';
   ```
3. 감사기(qdp)는 가장 새로 감사한 날짜의 종류별 gap 행 수를 `lake_audit_gap_rows{kind="clock_step"}`로 보낸다.

재생은 `rec_no` 순이라 호가창은 맞다. 수신 지연(`recv_ns` − 거래소 시각)과 거래소 사이의 선행·후행 분석에서는 그 구간을 뺀다.

## 7. 설치 전 확인

1. `cargo test --locked -p xtask --test deploy`. 실패하면 줄마다 `deploy: <파일>: <규칙>: <내용>`이 나온다. 규칙: P1(파일이 종류대로 읽힘), U1(서비스마다 `MemoryMax` 하나, 크기, `infinity` 아님), U2(oneshot 서비스 ↔ 같은 이름의 타이머, 타이머에 `Unit=` 없음. 일일 작업 처리기 둘은 타이머 없음), U3(수집기의 재시작·감시 설정, 시작 제한의 옛 이름과 `[Service]` 쪽 키. 수집기·OMS·워처의 보호 설정, `MemoryHigh` 없음), U4(슬라이스의 가중치와 예약), U5(네 타이머의 시각과 `Persistent`), U6(설계 상한), U7(아카이버·감사·내보내기의 일일 작업 잠금. 잠금 파일을 root로 만드는 `ExecStartPre=` 한 줄만 예외), U8(`127.0.0.1`에서만 듣고 Alertmanager 클러스터 포트 없음. 리스너 플래그(`httpListenAddr`, `web.listen-address`, `listen`)는 어떤 철자로 써도 모두 셈. `tg-relay.service`의 `--listen`은 한 번, 정확히 `127.0.0.1:18081`: Alertmanager의 `api_url`이 가리키는 주소), U9(저장소가 `/mnt/nvme/` 아래, 저장소마다 경로 플래그 한 번), U10(보관 1년, VM 메모리 한도), U11(vmalert 둘의 원본·알림·간격), U12(어느 배치 파일도 KR qdp 체크아웃을 이름하지 않음, 감사 스크립트의 `venue=$1`과 `--state "$STATE_DIRECTORY/audit-$venue.json"`, 감사 단위의 `StateDirectory=qdp-crypto-audit`. 스크립트는 CI에서 돌지 않으므로 다시 verify할 날짜와 종료 코드를 정하는 줄도 글자 그대로 고정: 9일 창, `-cnewer "$stamp"`, 지금보다 뒤인 도장 검사, 도장 → `sleep 1` → verify → `mv` 순서, 실패 시 옛 도장 유지, `exit 5`, `--vm-url http://127.0.0.1:8428`), U13(`venues.toml`의 거래소가 수집기와 아카이버 모두에 등록됨), U14(설치 지도: `[[file]]`마다 원본이 있고 설치 경로와 권한이 종류대로, 단위가 이름하는 `/etc/hl-oms-obs/`·`/usr/local/lib/hl-oms-obs/` 경로가 지도에 있음. `[[binary]]`마다 `package`·`dst`·`mode`가 문자열이고 `dst`는 `/usr/local/bin/<package>`, 권한 0755, 한 번씩, 어느 단위의 `Exec*` 줄이 그것을 돌림. `tg-relay.service`와 일일 작업 처리기 둘의 프로그램은 `[[binary]]`의 `dst`), U15(스택과 일일 작업 처리기는 `hlobs`, 수집기·봉인·아카이버·감사는 `hllake`, 어느 단위에도 `User=root`를 쓰지 않음), U16(`md-lake verify`나 감사 스크립트를 돌리는 단위가 읽기 전용 `l0` 아래의 `_verify`에, 감사는 `crypto/audit`에도 쓸 수 있음. 감사 스크립트를 돌리는 다른 단위도 `crypto/audit`에 쓸 수 있어야 함. 감사 단위의 두 경로 줄은 정확히 §4.1의 값이고 `LAKE=/mnt/nvme/lake` 한 번), U17(`Exec*` 줄에 `$(`, 백틱, `%i`·`%I`·`%n`·`%%`가 아닌 `%` 없음: systemd는 셸을 돌리지 않음), U18(스택 단위의 재시작·격리 설정, 쓰는 디렉터리, 다른 단위에 묶이지 않음. 일일 작업 처리기 둘은 격리 넷, 쓰는 곳 없음, 묶이지 않음), U19(봉인·아카이버·감사·내보내기 실행의 시간 제한, 아카이버의 스레드 1개와 L1 삭제 꺼짐, `EnvironmentFile=` 없음), U20(`oms-node.service`는 `Restart=no` 한 줄, `Type=simple`, 다시 띄우는 키(`RestartSec`, 종료 코드 목록, 지연 늘림, `OnFailure`·`OnSuccess`·`Upholds`, `WatchdogSec`) 없음, `[Install]` 없음, `ExecStart=`는 정해진 한 줄이고 다른 `Exec*` 줄 없음. 다른 단위는 `oms-node`와 `watcher`를 `After=`·`Before=`에만 쓸 수 있고, `oms-node.timer`·`.socket`·`.path`는 없음), U21(워처의 `Restart=on-failure`, `RestartSec=5`, `RestartPreventExitStatus=2`, `After=`에 `oms-node.service`, `WantedBy=multi-user.target`, `ExecStart=`는 정해진 한 줄이고 다른 `Exec*` 줄 없음, 다른 단위를 따라 멈추는 키 없음, 시작 제한(`StartLimit*`)과 `SuccessExitStatus`·`RestartForceExitStatus` 없음), U22(OMS는 `hloms:hloms`와 `UMask=0027`, 워처는 OMS와 같은 사용자·그룹, 프로젝터는 `hlobs`와 보조 그룹 `hloms`, 내보내기는 `User=` 없음. `polkit/`의 파일은 하나이고 줄마다 공백을 빼고 빈 줄을 빼면 §13.1의 규칙 글 그대로(줄 나눔은 그대로: 한 줄로 합치면 첫 줄의 `//` 주석이 규칙 전체를 덮는다), `/etc/polkit-1/rules.d/` 아래에 설치), U23(네 OMS 단위의 저널 마운트 확인과 `RequiresMountsFor=`, 데이터 디렉터리는 OMS만 씀, 내보내기의 쓰는 곳은 정확히 `crypto/trading`과 `/run/lock`, `/run/lock`에서 flock하는 `ProtectSystem=strict` 단위는 `/run/lock`을 씀, 킬 마커는 `StateDirectory=hl-oms`(0700)이고 `RuntimeDirectory=hl-oms`는 없음, 프로젝터의 `StateDirectory=oms-projector`와 `ProcSubset=` 없음), U24(네 OMS 단위의 격리, OMS·워처의 `LimitCORE=0`과 정지 시간 60초·30초, 프로젝터는 `trading.slice`, 내보내기는 아님), U25(일일 작업 넷(봉인·아카이버·감사·내보내기)마다 `[Unit]`에 `OnFailure=daily-job-alert@%n.service`와 `OnSuccess=daily-job-resolve@%n.service`가 정확히 한 번씩. 처리기 이름(`daily-job-alert@`, `daily-job-resolve@`)은 그 두 줄과 처리기 자신의 `ExecStart=`에만 나옴: 다른 단위, 다른 키, `[Service]`의 같은 키는 실패. 처리기마다 `ExecStart=/usr/local/bin/daily-job-alert --alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 fire %i`(`resolve %i`) 한 줄이고 다른 `Exec*` 줄 없음, `Type=oneshot`, `TimeoutStartSec=90`, `TimeoutSec` 없음, `IPAddressDeny=any`, `IPAddressAllow=localhost`, `OnFailure=`·`OnSuccess=` 없음(ADR-043, ADR-045)), U26(아카이버의 명령에 `--vm`이 정확히 `127.0.0.1:8428`로 한 번, `IPAddressDeny=any`와 `IPAddressAllow=localhost`가 한 번씩: 날짜마다 내용 지표를 루프백 VictoriaMetrics에만 보낸다, ADR-046. 봉인의 명령에도 같은 `--vm`이 한 번, ADR-051). P1은 `.rules`를 `polkit/` 아래에서만 받는다(읽지 않고 U22가 글을 고정). 규칙 파일과 지표 목록: R1(규칙의 모든 지표 이름이 목록에 있음: `metrics.toml`, 고정된 qdp `contracts/lake/xrepo/metrics.json`, 규칙 파일의 기록 규칙 이름. 로그(`vlogs`) 기록 규칙의 라벨은 `stats by (…)`의 필드와 `stats_result`, 규칙의 `labels`), R2(`metrics.toml`의 `[[metric]]` 행마다 `source` 파일에 그 이름이 문자열 그대로 있음, `[[stack]]` 행은 구성 요소와 판이 있음), R2b(qdp가 hl-oms 몫으로 남긴 이름(`reserved`)마다 쓰는 쪽이 있음, 한 이름에 쓰는 쪽은 하나), R3(라벨이 목록의 어떤 지표의 라벨이거나 `job`·`instance`), R4(허용된 함수만(기준선의 `quantile_over_time` 포함, ADR-046), 검사기가 읽지 못하는 모양 없음). R1·R3·R4와 R9의 `job` 값은 지표 규칙의 알림 문구 속 `query` 질의에도(ADR-049, 질의는 글자 그대로만: 변수나 `printf`는 R4), R5(알림마다 `severity` P1·P2·P3와 `summary`, `Watchdog`은 하나이고 `vector(1)`·`watchdog`, `for` 없음, `system.rules.json`의 그룹 `watchdog`), R6(`venues.toml`의 거래소마다 `MdCollectorDown`(P1)과 `MdLakeGaugesMissing`(P2)(그룹 `market-data`), `LakeAuditStale`(P2)과 `LakeDailyIncomplete`(P2)(그룹 `lake-audit`)이 정확히 하나씩, 정해진 식과 그룹, `for` 없음, 목록에 없는 거래소의 것은 없음. `trading`의 거래소마다 같은 방식으로 `JournalDiskGaugeMissing`(P2), `OmsDown`(P1), `ProjectorDown`(P2)(`oms.rules.json` 그룹 `oms`)과 `WatcherDown`(P1)(`watcher.rules.json` 그룹 `watcher`)), R7(설계의 레이크·디스크·저널 규칙: 남은 일수 기록 규칙, `LakeDiskDaysLeftLow`·`Critical`, `LakeL0WriteError`, `LakeSealLag`, `LakeAuditFailed`, 저널의 `journal_disk_days_left`와 `JournalDiskDaysLeftLow`·`Critical`, 워처의 `WatcherApiKeyExpiring`(키 남은 날 < 14, P2), 곧바로 P1인 `WatcherMismatchActive`·`WatcherKillActive`·`WatcherKillHaltOwed`·`WatcherAuthRejected`, P2인 `WatcherPublicIpNotOk`·`WatcherCheckStale`·`WatcherHeartbeatStale`·`WatcherW5Unarmed`·`WatcherJournalError`·`WatcherAlertsFailing`·`WatcherAlertsDropped`(§9의 표), 이 PC의 `HostMemoryLow`(P2)·`HostSwapHigh`(P3)(그룹 `system`, §4.2, ADR-047)와 `VmalertIterationMissed`(P2, 알림 하나, ADR-049)의 식·`for`·등급·그룹. `WatcherDown`은 R6. R6·R7·R12 규칙과 `Watchdog`이 든 그룹의 간격: `market-data` 10초, `lake-recording`·`lake-audit`·`journal-recording` 1분, `lake`·`watchdog`·`system`·`oms`·`projector`·`watcher`는 간격 없음(vmalert-metrics의 기본 10초, U11) 또는 `10s`), R8(`vmalert/logs/`의 그룹은 `type: vlogs`, `vmalert/metrics/`의 그룹은 `type` 없음), R9(`scrape.json`의 작업 다섯과 간격 15초, 작업마다 대상이 그 단위의 리스너, 규칙이 쓰는 `job` 값은 긁는 작업(`daily_job_*`와 `lake_job_status`에서는 레이크의 배치 작업도), `ObsMemoryNearCap`은 작업마다 `process_resident_memory_bytes{job="<작업>"} > 0.9 * <U6의 설계 상한>` 항 하나씩과 수집기의 항 `md_collector_memory_bytes > 0.9 * md_collector_memory_max_bytes` 하나이고 다른 항은 없음. 항을 통째로 비교하므로 자릿수가 더 붙은 상한도 걸림), U8은 긁는 대상에도(`127.0.0.1`만). Alertmanager 설정: R10(경로 나무가 §10의 표 그대로: 기본 수신자 `null`은 아무 데도 보내지 않음, `group_by`에 `alertname`, `venue`, `unit`, 자식 경로 넷이 이 순서로 각각 맞춤 조건 하나: `Watchdog` → `deadman`, P1 → `telegram-p1`, `LakeAuditFailed` → `telegram-p2-noresolve`, P2 → `telegram-p2`. 자식 경로마다 묶음 대기·간격·반복 시간이 §10의 표 값 그대로 적혀 있음(빠지면 Alertmanager 기본값을 쓰므로 실패). 자식 경로에 `continue`·묶음·음소거·하위 경로 없음. 최상위 경로에는 수신자·묶음·자식 경로·시간 말고 다른 키 없음, `group_by`에 `...` 없음. `deadman`은 연동 없음(Q1 전까지), Telegram 수신자 셋은 `telegram_configs` 말고 다른 연동 없음. 경로가 이름한 수신자는 모두 있고 이름은 한 번씩. Telegram 수신자 셋은 설정 하나씩, 문자가 `[MON P1] `·`[MON P2] `로 시작, P2 둘은 소리 없음, P1은 소리 있음, `parse_mode` 빈 값, `LakeAuditFailed`의 수신자만 해소 문자 없음(키가 없으면 Alertmanager는 해소 문자를 보낸다). 억제 규칙은 정확히 셋, 이 순서: `MdCollectorDown`이 같은 거래소의 P2·P3 `Md.*|LakeSealLag|LakeDiskDaysLeft.*`를 막고, `ProjectorDown`이 같은 거래소의 P2·P3 `JournalDiskGaugeMissing`을, `OmsDown`이 같은 거래소의 P2·P3 `WatcherCheckStale|WatcherHeartbeatStale|WatcherW5Unarmed`를 막음. 대상 패턴의 이름마다 규칙 파일에 그 알림이 있음(낡은 이름 없음). 수집기의 이름 패턴에 걸리는 알림이 수집기가 넣지 않는 지표(`lake_audit_*`, `oms_*`, `projector_*`, `watcher_*`, `journal_*`)나 `service="md-collector"` 없는 `obs_push_*`를 읽으면 실패), R11(설정에 `bot_token`, `chat_id`, `http_config`, `telegram_api_url`, `url` 키 없음: 비밀과 웹훅 주소는 파일 경로로만. `api_url`은 Telegram 설정 안에만 있고, 그 셋 모두에 정확히 `http://127.0.0.1:18081`(중계 `tg-relay`, §10)이다. 다른 값, 빠짐, Telegram 설정 밖의 `api_url`은 실패하고 찾은 값은 출력하지 않는다(토큰이 든 주소일 수 있다). Telegram 설정마다 `bot_token_file`과 `chat_id_file`이 `/etc/` 아래 파일 경로. 어느 배치 파일에도 Telegram 토큰 모양(숫자 6개 이상`:`문자 30개 이상)이나 `chat` 키 옆의 6자리 이상 숫자가 없음. 찾아도 그 값을 출력하지 않는다. `*_file` 키에 토큰이나 채팅 ID를 붙여 넣어도 값은 출력하지 않는다), R12(보류 알림 등급: `crates/oms-core/src/model.rs`의 `HoldReason` 변형마다(전략 보류에만 나오는 `operator_strategy`·`strategy_link` 빼고) 래치·관문·지나감·운영자 등급 중 정확히 하나, 관문은 `unmonitored` 하나. 네 보류 알림 `OmsHoldLatched`·`OmsUnmonitored`·`OmsHoldLasting`·`OmsOperatorHalt`의 식은 그 등급의 사유 목록으로 정해진 그대로이고, 관문·지나감 둘은 30초 창에 `oms_up` = 1이 있을 때만(`OmsDown`이 아닐 때)), R13(`venues.toml`의 `trading`이 빈 목록이 아니고, 그 거래소마다 `crates/watcher/src/metrics.rs`에 `("venue", "<거래소>")`가 있음: 워처가 대조하지 않는 거래소에서는 거래하지 않는다). Grafana: G1(`[server] http_addr`가 한 번, `192.0.2.1`이나 100.64.0.0/10의 Tailscale 주소. `grafana.service`에 `GF_*` 환경 변수가 없고 `Exec` 줄은 `ExecStart=/opt/grafana/bin/grafana server --homepath /opt/grafana --config /etc/hl-oms-obs/grafana/grafana.ini` 하나뿐: 환경 변수, `cfg:` 인자, `--configOverrides`는 파일을 덮고 `--profile-addr`는 리스너를 연다), G2(`[unified_alerting]`, `[auth.anonymous]`, `[metrics]`의 `enabled = false`가 한 번씩. `grafana.ini`에는 §12의 키 목록에 있는 키만: `[auth.proxy]`나 OAuth 같은 다른 로그인 길, 다른 어떤 키도 실패. 값은 출력하지 않음), G3(`admin_password`가 `$__file{/etc/…}` 한 번. 값을 출력하지 않음), G4(데이터 소스 둘이 §12의 값 그대로: uid·형식·루프백 주소·`access: proxy`·VictoriaMetrics가 기본·화면에서 고칠 수 없음·다른 키 없음), G5(파일 제공자 하나가 대시보드가 설치되는 디렉터리를 읽고 화면에서 지우거나 저장하지 못함. `[paths] provisioning`이 프로비저닝 파일의 설치 위치), G6(대시보드 uid가 하나씩, 패널마다 제목, 패널과 식이 데이터 소스 `vm`이나 `vl`(식은 패널과 같은 것), 식이 비지 않음, 글 패널과 행에는 식이 없음, 변수는 `vm`의 질의 변수, D3에 글 패널 `매일 도는 작업이 실패했을 때`가 하나이고 `[MON P2] DailyJobFailed`와 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'`를 담음), G7(VictoriaMetrics 식과 `label_values(<지표>, <라벨>)` 변수가 R1·R3·R4를 통과하고 라벨은 그 지표의 라벨. VictoriaLogs 식은 읽지 않음), G8(D1·D2·D3·D4·D5·D6·D7이 그 uid와 제목으로 하나씩. D1에는 표 패널 `한도와 거리` 하나가 있고 그 식은 정확히 `oms_limit{venue=~"$venue"}`와 `oms_limit_distance{venue=~"$venue"}`, 변환은 정확히 `filterFieldsByName`(`__name__`과 `Time` 뺌) 뒤 `merge`(§12.8). D4의 `주문·체결`과 `정지·킬·불일치`는 VictoriaLogs 패널 하나씩이고 식 하나가 §12.9의 틀 그대로(종류 목록만 다름). D2는 `MdTopicsStale`의 식에서 ` > 0.1`을 빼고 선택자마다 맨 앞에 `venue=~"$venue", `를 둔 값과, `MdReconnectsHigh`·`MdGapsHigh`의 식에서 ` > 10`·` > 20`을 빼고 선택자에 `{venue=~"$venue"}`를 둔 값(시장마다 모든 채널의 합)을, D2의 표 `topk(20, max by (venue, market, symbol, channel) (md_last_msg_age_s{venue=~"$venue", <MdTopicsStale의 첫 채널 조건>}))`(그 알림이 세는 주제만)를, D3는 `LakeAuditFailed`의 식에서 ` > 0`을 뺀 값과, 긁는 구성 요소마다 `process_resident_memory_bytes{job="<작업>"} / <U6의 설계 상한>` 항을 정확히, 그리고 식 `md_collector_memory_bytes / md_collector_memory_max_bytes`를 보여 줌. D6는 `LakeNotAudited`의 식에서 ` > 0`을 빼고 선택자에 `{venue=~"$venue"}`를 둔 값을 보여 주고, 통계 `어제 데이터 완료`는 `LakeDailyIncomplete`의 식에서 ` > ` 앞의 나이 항(거래소 조건을 `venue=~"$venue"`로 바꾼 값)을, `L1이 만들어진 마지막 날짜`는 그 항에서 `time() - `를 뺀 값을 읽음), G9(`[paths] data`와 `plugins`가 `/mnt/nvme/` 아래), G10(`crates/oms-core/src/event.rs`의 `impl Event` 안 `pub fn name`이 돌려주는 이름마다 D4의 두 종류 목록과 검사의 뺀 목록(§12.9) 중 정확히 하나에 있고, 목록의 이름은 모두 그런 이름: 새 이벤트 종류가 어디에도 없거나, 두 패널에 있거나, 철자가 틀리면 실패), G11(규모 규칙, §12.4·§12.10·§12.11, ADR-044, ADR-046: D2와 D6에 종목 위의 변수(이름 `symbol`이거나 `label_values(…, symbol)`)가 없고, D2와 D6의 VictoriaMetrics 식마다 지표 목록에서 `symbol` 라벨을 가진 지표의 선택자는 그것을 버리는 집계(`by (…)`에 `symbol` 없음, `without (…)`에 있음, 목록 없음) 안에 있거나 식 전체가 `topk(N, …)`·`bottomk(N, …)`이고 N ≤ 20, 표 패널, 순간 질의(범위 질의를 함께 켜지 않음). D5의 `symbol` 변수는 하나이고 `includeAll: false`, D5의 식은 `symbol`이 남는 선택자마다 `symbol=~"$symbol"`가 있거나 같은 조건의 표). 검사기는 MetricsQL의 부분 집합만 읽는다(파서가 아님). 문법은 §11의 `vmalert -dryRun`이 본다. LogsQL 식은 읽지 않는다.
2. `systemd-analyze verify`: 단위 사본의 실행 파일 경로(`/usr/local/bin/`, `/usr/local/lib/hl-oms-obs/`, `/opt/grafana/bin/`)를 내려받은 공식 바이너리와 `/bin/true` 링크가 있는 임시 디렉터리로 바꾸고, 템플릿은 인스턴스 링크(`md-collector@bybit.service` 등)로 검사한다. 일일 작업 처리기는 작업 단위의 전체 이름을 인스턴스로 한 링크(`daily-job-alert@md-archiver@bybit.service.service`, `daily-job-resolve@oms-export.service.service`)로 검사한다: 이 PC의 systemd 259는 `@`가 든 인스턴스를 받는다(ADR-043). 모르는 키는 `Unknown key`로 나온다. 감사 스크립트는 `sh -n bin/crypto-lake-audit.sh`로 문법만 본다.

## 8. 설치 순서 (소유자, 운영 항목 X1)

1. 시스템 사용자 `hlobs`와 `hllake`를 만든다(로그인 없음). `hllake`는 레이크에 쓰는 네 프로그램(수집기, 봉인, 아카이버, 감사)의 계정이고 `crypto/l0`, `crypto/l1`, `crypto/audit`을 소유한다(ADR-052).
2. 디렉터리: §2의 다섯 곳(`/mnt/nvme/observability/*`는 `hlobs` 소유). 레이크의 `crypto/l0`, `crypto/l1`, `crypto/l0/_verify`, `crypto/audit`을 첫 실행 전에 만든다(아카이버와 감사의 `ReadOnlyPaths=`·`ReadWritePaths=`에 없는 경로가 있으면 단위가 시작 단계에서 실패한다). `l1`은 아카이버가 처음 돌 때 생기므로, 만들지 않고 설치 직후 감사를 손으로 시작하면 없는 경로 때문에 감사 단위가 실패한다.
3. 실행 파일: OMS 쪽은 §13.1. `/usr/local/bin/{victoria-metrics-prod,victoria-logs-prod,vmalert-prod,alertmanager,md-collector,md-lake,md-archiver,uv}`, Grafana는 `/opt/grafana`. 중계는 `install.toml`의 `[[binary]]`대로 저장소 맨 위에서 빌드해 넣는다:

   ```sh
   cargo build --release --locked -p tg-relay --target-dir target/install
   install -D -m 0755 target/install/release/tg-relay /usr/local/bin/tg-relay
   cargo build --release --locked -p daily-job-alert --target-dir target/install
   install -D -m 0755 target/install/release/daily-job-alert /usr/local/bin/daily-job-alert
   ```

   `--target-dir`가 `.cargo/config.toml`의 이 PC 전용 빌드 디렉터리를 덮으므로 실행 파일의 경로가 정해진다.

   감사용 qdp: `/opt/qdp-crypto`에 qdp main을 따로 체크아웃하고 그 안에서 `uv sync --frozen`을 한 번 돌린다(§4.1).
4. `install.toml`의 각 줄을 설치한다(저장소의 `deploy/observability`에서):

   ```sh
   install -D -m 0644 systemd/victoriametrics.service /etc/systemd/system/victoriametrics.service
   install -D -m 0644 systemd/victorialogs.service    /etc/systemd/system/victorialogs.service
   install -D -m 0644 systemd/vmalert-metrics.service /etc/systemd/system/vmalert-metrics.service
   install -D -m 0644 systemd/vmalert-logs.service    /etc/systemd/system/vmalert-logs.service
   install -D -m 0644 systemd/alertmanager.service    /etc/systemd/system/alertmanager.service
   install -D -m 0644 systemd/tg-relay.service        /etc/systemd/system/tg-relay.service
   install -D -m 0644 systemd/grafana.service         /etc/systemd/system/grafana.service
   install -D -m 0644 systemd/trading.slice           /etc/systemd/system/trading.slice
   install -D -m 0644 systemd/md-collector@.service   /etc/systemd/system/md-collector@.service
   install -D -m 0644 systemd/md-lake-seal@.service   /etc/systemd/system/md-lake-seal@.service
   install -D -m 0644 systemd/md-lake-seal@.timer     /etc/systemd/system/md-lake-seal@.timer
   install -D -m 0644 systemd/md-archiver@.service    /etc/systemd/system/md-archiver@.service
   install -D -m 0644 systemd/md-archiver@.timer      /etc/systemd/system/md-archiver@.timer
   install -D -m 0644 systemd/crypto-lake-audit@.service /etc/systemd/system/crypto-lake-audit@.service
   install -D -m 0644 systemd/crypto-lake-audit@.timer   /etc/systemd/system/crypto-lake-audit@.timer
   install -D -m 0755 bin/crypto-lake-audit.sh        /usr/local/lib/hl-oms-obs/crypto-lake-audit.sh
   install -D -m 0644 systemd/daily-job-alert@.service   /etc/systemd/system/daily-job-alert@.service
   install -D -m 0644 systemd/daily-job-resolve@.service /etc/systemd/system/daily-job-resolve@.service
   install -D -m 0644 victoriametrics/scrape.json     /etc/hl-oms-obs/victoriametrics/scrape.json
   install -D -m 0644 vmalert/metrics/market-data.rules.json /etc/hl-oms-obs/vmalert/metrics/market-data.rules.json
   install -D -m 0644 vmalert/metrics/lake.rules.json        /etc/hl-oms-obs/vmalert/metrics/lake.rules.json
   install -D -m 0644 vmalert/metrics/system.rules.json      /etc/hl-oms-obs/vmalert/metrics/system.rules.json
   install -D -m 0644 vmalert/metrics/oms.rules.json         /etc/hl-oms-obs/vmalert/metrics/oms.rules.json
   install -D -m 0644 vmalert/logs/market-data-logs.rules.json /etc/hl-oms-obs/vmalert/logs/market-data-logs.rules.json
   install -D -m 0644 alertmanager/alertmanager.json  /etc/hl-oms-obs/alertmanager/alertmanager.json
   install -D -m 0644 grafana/grafana.ini             /etc/hl-oms-obs/grafana/grafana.ini
   install -D -m 0644 grafana/provisioning/datasources/hl-oms.yaml /etc/hl-oms-obs/grafana/provisioning/datasources/hl-oms.yaml
   install -D -m 0644 grafana/provisioning/dashboards/hl-oms.yaml  /etc/hl-oms-obs/grafana/provisioning/dashboards/hl-oms.yaml
   install -D -m 0644 grafana/dashboards/d2-market-data.json /etc/hl-oms-obs/grafana/dashboards/d2-market-data.json
   install -D -m 0644 grafana/dashboards/d3-system.json      /etc/hl-oms-obs/grafana/dashboards/d3-system.json
   install -D -m 0644 grafana/dashboards/d6-pipeline.json    /etc/hl-oms-obs/grafana/dashboards/d6-pipeline.json
   ```

   Grafana는 켜기 전에 설치본 `/etc/hl-oms-obs/grafana/grafana.ini`의 `http_addr`를 이 PC의 Tailscale 주소로 바꾸고(§12.1), VictoriaLogs 플러그인을 깐다(§12.3).
5. 비밀 파일(토큰, 채팅 ID, Grafana 관리자 암호)은 `/etc/hl-oms/` 아래 권한 0640, 그룹 `hlobs`로 둔다. Alertmanager의 것은 `/etc/hl-oms/alertmanager-telegram-token`(봇 토큰 한 줄)과 `/etc/hl-oms/alertmanager-telegram-chat-id`(채팅 ID 한 줄)다(§10). Grafana 관리자 암호는 `/etc/hl-oms/grafana-admin-password`(암호 한 줄, §12.2). 저장소에는 경로만 있다. 수집기와 `md-lake seal`의 토큰 파일은 `/etc/md-collector/telegram.json`(`hllake` 소유, 0600)이다: `hllake`는 `/etc/hl-oms/`에 들어가지 못한다. `/etc/md-collector/<거래소>.toml`의 `[alert] telegram`도 이 경로로 적는다.
6. `systemctl daemon-reload` 뒤 `systemctl enable --now`는 소유자가 X1에서 한다. **`tg-relay`를 Alertmanager보다 먼저 켠다**: 중계가 없으면 Alertmanager의 Telegram 전송은 모두 실패한다(Alertmanager는 다시 시도하므로 순서가 바뀌어도 문자를 잃지는 않지만, 그동안 `AlertmanagerTelegramFailing`이 쌓인다). 켠 뒤 `journalctl -u tg-relay`에 `relay listening` 한 줄이 있어야 한다. **일일 작업 처리기 둘(`daily-job-alert@.service`, `daily-job-resolve@.service`)과 `/usr/local/bin/daily-job-alert`는 봉인·아카이버·감사·내보내기의 타이머를 켜기 전에 넣는다**(위 3·4의 `install` 줄, 그다음 `daemon-reload`): 처리기 파일이 없을 때 실패한 작업은 `OnFailure=`가 시작할 단위를 찾지 못해 알림 없이 실패로만 남는다. 처리기는 켜지(`enable`) 않는다(`[Install]` 없음, 작업 단위가 시작한다). Alertmanager와 중계를 켠 뒤 한 번 `systemctl start daily-job-alert@oms-export.service.service`로 `[MON P2] DailyJobFailed 발생 1건`이 오는지(작업이 실패하지 않았으므로 문자는 "작업이 돌지 못함(…, Result는 앞 실행의 success)"이라 적는다), `systemctl start daily-job-resolve@oms-export.service.service`로 해소 문자가 오는지 본다. 그 뒤 매시 봉인의 성공에 해소 문자가 오지 않는지도 본다(A-26). **수집기를 vmalert보다 먼저 켠다.** 그러면 수집기 생존 알림 `MdCollectorDown`(P1)을 막을 필요가 없다. vmalert를 먼저 켰을 때만 이 한 줄로 10분(판단(모델 아님)) 막는다:

   ```sh
   amtool silence add alertname=MdCollectorDown --duration=10m --comment=first-install
   ```

   `MdCollectorDown`은 시작 자체보다 길게 막지 않는다. 막힌 동안 수집기가 죽으면 어디서도 알림이 오지 않고 원본 데이터를 잃는다.

   처음 켠 뒤 첫 감사가 올 때까지는 감사 지표가 없어 `LakeAuditStale`(P2)이 울린다. 이것은 따로 한 줄로 막는다(다른 알림에 36시간이 붙지 않게):

   ```sh
   amtool silence add alertname=LakeAuditStale --duration=36h --comment=first-install
   ```
7. 수집기가 12시간 넘게 멈췄다 돌아오면 디스크 남은 일수 알림은 최대 12시간 꺼져 있다(준비 시간). 그동안 디스크가 차는 것은 L0 쓰기 오류 알림과 수집기의 `[MD P1]` 디스크 하한이 알린다.

### 8.1 계약 3판과 `hllake`로 올리기 (2026-12-24, 한 번)

순서를 바꾸지 않는다. 감사기가 먼저인 이유: 지금 설치된 감사기는 2판까지만 읽어 새 파일을 실패로 판정한다.

| 순서 | 할 일 | 확인 |
|---|---|---|
| 1 | 매시 봉인이 끝난 뒤(10분 이후) 봉인·아카이버·감사 타이머 셋을 멈춘다 | `systemctl list-timers`에 셋이 없음 |
| 2 | `/opt/qdp-crypto`를 계약 3판의 qdp main으로 올린다 | `uv run --no-sync python -c "from quant_data.crypto import CONTRACT_VER; print(CONTRACT_VER)"` = 3 |
| 3 | 사용자 `hllake`를 만들고 `/etc/md-collector/telegram.json`을 둔다(§8의 1, 5) | `sudo -u hllake test -r` 성공 |
| 4 | `md-collector`, `md-lake`, `md-archiver`를 깨끗한 main에서 빌드해 넣고 단위 넷과 감사 스크립트를 넣는다. `daemon-reload` | `md-archiver version`의 첫 숫자가 0이 아님 |
| 5 | 수집기를 멈추고 `crypto/l0`, `crypto/l1`, `crypto/audit`의 소유자를 `hllake`로 바꾼 뒤 수집기를 켠다. 그동안의 시세는 `gap`에 남는다 | `journalctl -u md-collector@bybit`에 오류 없음, 하트비트가 다시 옴 |
| 6 | 잠금 아래서 `hllake`로 `md-archiver run --lake <레이크> --venue bybit --rebuild 2026-11-29..<어제> --threads 1`을 돌린다(`--vm` 없이, U-25). `--threads 1`을 빼면 기본값 4로 돌아 메모리가 토픽 수만큼 는다: 연습에서 `--threads 2`는 4 GiB를 넘어 강제 종료됐다 | 날짜마다 `gap` 파일의 `builder_ver`가 4의 숫자 |
| 7 | 감사를 한 번 돌리고 타이머 셋을 켠다 | 날짜가 모두 `clean`, `2026-12-22`는 `no_data` |

되돌리기: 옛 실행 파일과 단위, 옛 qdp로 바꾸고 소유자를 root로 돌린 뒤, 새로 만든 날짜를 옛 아카이버로 `--rebuild`한다. `raw_data`(`crypto/l0`)는 바뀌지 않는다.

## 9. 알림 (vmalert 규칙)

등급(설계 §8.3): P1 = 원본 데이터를 잃거나 관측을 잃는 중(즉시, 소리). P2 = 저하(소리 없음). P3 = 추세(대시보드와 주간 검토만). `Watchdog`은 등급이 아니라 늘 울리는 신호다. Alertmanager의 경로와 억제는 §10에 둔다. 문턱값은 설계가 정한 것(60초·2분 생존, 7일·2일, 2시간 봉인 지연, 5 ms 시각 오프셋) 말고는 판단(모델 아님)이고 주간 검토에서 고친다(소유자 질문 Q5).

수집기 쪽 알림은 수집기가 VictoriaMetrics에 직접 넣는 값(`/api/v1/import`)으로 판단하고, 감사 알림은 qdp 감사기가 넣는 값으로, 스택 알림은 VictoriaMetrics가 긁는 값으로 판단한다. vmalert는 30초 전의 저장소를 보므로(`-rule.evalDelay` 기본값) 모든 알림은 조건이 생긴 뒤 30초 넘게 지나서 울린다. 수집기 생존 알림이 Alertmanager의 P1 수신자에 닿는 시간은 마지막 심박 뒤 약 90~170초다(판단(모델 아님), 설치 뒤 X1에서 잰다).

**시세 수집** (`market-data.rules.json`, 그룹 `market-data`, 10초)

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| `MdCollectorDown` | P1 | 거래소마다 하나. 심박(`md_collector_heartbeat_ts`)이 60초 넘게 낡았거나 2분 동안 값이 없음 | 수집기가 죽었거나 멈췄다. 원본 시세를 잃는 중이다. 죽은 수집기는 자기 `[MD P1]`을 보낼 수 없어서 이 규칙이 있다 | `systemctl status md-collector@<v>`, `journalctl -u md-collector@<v>`로 원인을 찾고 다시 띄운다 |
| `MdLakeGaugesMissing` | P2 | 거래소마다 하나. `lake_disk_free_bytes`나 `lake_seal_lag_hours`가 10분 동안 없음 | 수집기는 살아 있는데 디스크 여유(`statvfs` 실패)나 봉인 지연(`_open` 목록 실패) 값이 안 온다. 그동안 남은 일수와 봉인 지연 알림은 울릴 수 없다 | 수집기 로그에서 그 오류를 찾는다 |
| `MdCollectorRestarting` | P2 | 10분 안에 `lake_l0_bytes_total`이 한 번이라도 줄었음(재시작마다 0부터 다시 셈) | 수집기가 심박은 보내지만 몇 분마다 죽었다 다시 뜬다(예: 메모리 상한에서 강제 종료, panic). 재시작마다 그 사이의 원본 데이터와 호가창 상태를 잃는다. 운영자가 직접 재시작해도 한 번 울린다. 옛 프로세스가 마지막으로 보낸 값이 새 프로세스의 첫 값보다 클 때만 재시작을 본다(값을 보내기 전에 죽는 프로세스는 보지 못함) | `systemctl status md-collector@<v>`와 `journalctl -u md-collector@<v>`로 종료 원인(`oom-kill`, panic)을 찾는다 |
| `MdConnectionSilent` | P2 | 돌고 있는 연결 하나가 2분 동안 메시지 0개, 1분 지속 | 거래소 쪽 구독이 멈췄을 수 있다. 멈춘 연결은 값이 없으므로 여기 없고 `MdTopicsStale`·`MdReconnectsHigh`가 본다 | 그 연결의 재연결·구독 기록을 본다 |
| `MdTopicsStale` | P2 | 호가창 토픽의 10% 넘게가 60초 넘게 메시지 없음, 5분 지속 | 일부 종목이 비었다 | D2 대시보드에서 어느 종목인지 본다 |
| `MdRecvLagHigh` | P2 | 수신 지연 p99 > 1,000 ms, 5분 지속 | 이 PC가 느리거나 네트워크가 막혔다 | 연구 작업·디스크·시계 오프셋을 본다. 그 구간은 거래소 간 선후 분석에서 뺀다 |
| `MdReconnectsHigh` | P2 | 10분에 재연결 > 10 | 재연결마다 공백이 생긴다 | 거래소 장애 공지와 이 PC의 네트워크를 본다 |
| `MdGapsHigh` | P2 | 10분에 호가창 공백 > 20 | 공백 구간은 L1 gap 행으로 남는다 | 수신 지연·재연결 알림과 함께 본다 |
| `MdQueueHigh` | P2 | L0 쓰기 대기열 > 8 MiB(칸 상한 16 MiB의 절반), 1분 지속 | 디스크가 느리거나 막혔다. 상한에 닿으면 그 연결이 끊긴다 | 디스크 I/O와 연구 작업을 본다 |
| `MdObsPushDropping` | P2 | 10분에 수집기의 `obs_push_dropped_total{service="md-collector"}`이 늘었음(프로젝터의 것은 `ProjectorObsPushDropping`) | 수집기가 VM·VL로 보내지 못한 줄을 버리고 있다(설계 §8.3 "VM/VL 쓰기 실패") | 두 저장소가 살아 있는지 본다 |
| `ClockOffsetHigh` | P2 | 시계 오프셋 절댓값 > 5 ms, 5분 지속 | 그 구간의 수신 지연과 선후 분석을 믿을 수 없다 | `chronyc tracking`(§6) |

같은 파일의 그룹 `market-data-baseline`(5분, 판단(모델 아님))은 알림이 아니라 기준선 기록 규칙 셋이다(ADR-046): `md_bytes_per_msg` = `sum by (venue, market, channel) (sum_over_time(md_bytes[5m])) / sum by (venue, market, channel) (sum_over_time(md_msgs[5m]))`(메시지 하나의 평균 바이트; `md_msgs`·`md_bytes`는 내보낼 때마다 0으로 되돌리는 주기별 값이라 `rate()`를 쓰면 틀린다), `md_bytes_per_msg:median7d` = `quantile_over_time(0.5, md_bytes_per_msg[7d])`, `md_spread_bp:median1d` = `quantile_over_time(0.5, md_spread_bp[1d])`(종목마다 하루 스프레드 중앙값). D2·D5가 그린다(§12.4, §12.10). 기록 규칙도 `vmalert-tool` 시험이 있다(`metricsql_expr_test`).

**레이크** (`lake.rules.json`)

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| 기록 `lake_disk_days_left` | — | `lake_disk_free_bytes / clamp_min(-deriv(lake_disk_free_bytes[24h]) * 86400, 1)`, 1분마다(그룹 `lake-recording`) | 지난 24시간의 속도로 디스크가 차기까지 남은 일수. 저장된 값으로 계산하므로 수집기를 다시 시작해도 0부터 다시 세지 않는다. 디스크가 줄지 않으면 매우 큰 값 | — |
| `LakeDiskDaysLeftLow` | P2 | 남은 일수 < 7, 10분 지속. 지난 24시간의 가장 오래된 값이 12시간보다 오래됐을 때만 | 7일 안에 찬다 | 옮기거나 지울 계획을 세운다(L0는 지우지 않는다) |
| `LakeDiskDaysLeftCritical` | P1 | 남은 일수 < 2, 같은 조건 | 2일 안에 찬다. 차면 L0 쓰기가 멈춘다 | 지금 공간을 만든다 |
| `LakeL0WriteError` | P1 | `lake_l0_write_errors_total` > 0, 또는 10분 안에 늘었음(새 프로세스는 0부터) | L0 쓰기가 실패했다. 쓰기는 첫 오류에서 멈추므로 원본 시세를 잃는 중이다 | 오류를 보고 디스크를 확인한 뒤 수집기를 다시 띄운다 |
| `LakeSealLag` | P2 | 봉인 지연 > 2시간 | 봉인이 멈췄거나, 6시간 제한에 걸려 매시 다시 시작되고 있다 | `journalctl -u md-lake-seal@<v>`로 둘을 구분한다 |
| `LakeAuditFailed` | P2 | 감사 실패 카운터의 지금 값 − 26시간 전 값(그때 값이 없으면 0) > 0(그룹 `lake-audit`, 1분) | 감사가 새 실패 파일을 찾았다(설계 §8.3 "감사 실패") | `crypto/audit/venue=<v>/date=<d>.json`을 읽는다 |
| `LakeAuditStale` | P2 | 거래소마다 하나. 마지막 감사의 끝난 시각이 36시간보다 오래됐거나 36시간 동안 값이 없음 | 감사가 돌지 않았거나 보내기 전에 실패했다(종료 코드 1의 Python 예외, 2, 3, 4, §4.1) | `systemctl status crypto-lake-audit@<v>`, `journalctl -u crypto-lake-audit@<v>` |
| `LakeDailyIncomplete` | P2 | 거래소마다 하나(그룹 `lake-audit`). `time() - max by (venue) (last_over_time(lake_l1_built_through_ts{venue="<v>"}[3d])) > 97200` 또는 3일 동안 값이 없음. 어제(UTC 날짜)가 L1에 있으면 값이 오늘 00:00 UTC라 24시간 안이고, 없으면 03:00 UTC(12:00 KST)에 27시간을 넘는다 | 하루 목표의 L1 쪽이 늦었다: 아카이버가 실패했거나, 어제·그제가 일별 봉인 전이라 기다리거나(봉인 지연), 아카이버가 지표를 보내지 못했다. 감사 쪽은 `LakeAuditStale`·`LakeAuditFailed`(ADR-046) | D6 흐름 행에서 어느 단계가 늦었는지 보고 `systemctl status md-archiver@<v>`, `journalctl -u md-archiver@<v>`(`waiting` 줄, 실패) |
| `LakeNotAudited` | P3 | verify 결과가 없는 봉인 L0 파일 > 0, 1시간 지속 | 9일 창 밖의 날짜일 수 있다 | §4.1의 손 verify |

- `LakeDailyIncomplete`는 아카이버가 `--vm`으로 보내는 값에 기댄다. 설치 전이나 아카이버가 한 번도 보내지 않았으면 3일 동안 값이 없어 울린다(설치 X1에서 아카이버를 한 번 돌리면 풀림). 27시간은 01:10 아카이버 + 여유(판단(모델 아님)), 11:30 KST 감사 목표보다 30분 늦다.
- 남은 일수 알림의 준비 시간(12시간)은 처음 켠 날 아카이버의 첫 폭주가 페이지를 내지 않게 한다(판단(모델 아님)). 수집기가 12시간 넘게 멈췄다 돌아와도 같다(§8). 그동안 디스크가 차는 것은 `LakeL0WriteError`와 수집기의 `[MD P1]` 디스크 하한이 알린다. 수집기의 `telemetry.slow_ms`는 20 000 이하로 둔다(§3.1).
- 설계 §8.3의 "디스크 80%"는 9.4의 남은 일수로 대체됐고 규칙이 없다. 저널 디스크 규칙은 아래 OMS 표에 있다.
- `LakeAuditFailed`는 26시간 뒤 저절로 끝난다. 그것은 파일이 고쳐졌다는 뜻이 아니다. 아무도 고치지 않은 실패 파일은 감사기가 7일마다 다시 감사하므로(qdp `audit.py`의 `MAX_AGE_DAYS`) 이 알림이 7일마다 다시 온다. 감사 상태 파일을 지우거나 바꾼 뒤에는 카운터가 옛 값보다 작게 다시 시작해 26시간 동안 옛 값을 빼므로, 그 첫 전체 실행이 찾은 실패는 알림이 오지 않는다: 그 실행의 `crypto/audit/venue=<v>/date=<d>.json`을 손으로 읽는다.

**OMS와 프로젝터** (`oms.rules.json`, 그룹 `journal-recording` 1분, `oms`·`projector` 10초)

OMS의 값은 모두 프로젝터가 넣는다: 저널을 다시 읽은 상태(`oms_holds`, 포지션, 한도)와 OMS 상태 API의 답(`oms_up`). `oms-node` 자신은 아무 값도 넣지 않는다. 거래 거래소(`venues.toml`의 `trading`)마다 하나씩인 규칙은 R6이 고정한다.

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| 기록 `journal_disk_days_left` | — | `journal_disk_free_bytes / clamp_min(-deriv(journal_disk_free_bytes[24h]) * 86400, 1)`, 1분마다 | 지난 24시간의 속도로 저널 파일 시스템(`/mnt/nvme/hl-oms-journal`)이 차기까지 남은 일수 | — |
| `JournalDiskDaysLeftLow` | P2 | 남은 일수 < 7, 10분 지속, 지난 24시간의 가장 오래된 값이 12시간보다 오래됐을 때만(레이크 규칙과 같은 준비 시간) | 7일 안에 찬다 | 공간을 늘릴 계획을 세운다. 저널 파일은 지우지 않는다 |
| `JournalDiskDaysLeftCritical` | P1 | 남은 일수 < 2, 같은 조건 | 2일 안에 찬다. 여유가 1 GiB보다 작으면 OMS가 새 주문을 모두 거절하고(`storage_low`), 차면 쓰기가 실패해 종료 코드 2로 멈춘다 | 지금 공간을 만든다 |
| `JournalDiskGaugeMissing` | P2 | 거래 거래소마다 하나. `journal_disk_free_bytes`가 5분 동안 없음 | 프로젝터의 `statvfs`가 실패한다. 그동안 남은 일수 알림이 울릴 수 없다. 프로젝터가 죽은 것이면 `ProjectorDown`이 이것을 막는다(§10) | `journalctl -u oms-projector`에서 statvfs 경고를 본다 |
| `OmsDown` | P1 | 거래 거래소마다 하나. 30초 동안 `oms_up`이 모두 0(상태 API가 답하지 않음) | OMS가 죽었거나 멈췄거나 아직 띄우지 않았다. 30초는 워처의 W5(10초 조용하면 킬)보다 길어 워처가 먼저 움직인다 | §13.6. 계획된 정지(§13.5)와 재부팅 뒤(§13.4)에는 울리는 것이 정상 |
| `ProjectorDown` | P2 | 거래 거래소마다 하나. `projector_caught_up`이 2분 동안 없음 | 프로젝터가 죽었다. 그동안 스택에는 OMS 생존 정보가 없다: `oms_up`이 없어 `OmsDown`도 울릴 수 없고 `oms_*` P1이 모두 조용해진다. 그 경로는 OMS와 워처의 직접 알림(`[OMS P1]`, `[WATCH P1]`)이다(설계 §8.1) | `systemctl status oms-projector`, `journalctl -u oms-projector` |
| `OmsHoldLatched` | P1 | 래치 보류(`kill_latched`, `watcher_mismatch`, `venue_change`, `reducing`, `mismatch`, `storage_low`)가 하나라도 1. OMS가 꺼져 있어도 | 곧바로 알릴 보류다. 꺼진 OMS의 래치도 다음 시작에 남는다. 사람이 명령으로 푼다. `storage_low`만은 명령이 없다: 공간을 만들면 다음 측정(5초)에 스스로 풀리고, 여유가 문턱 근처면 켜졌다 꺼졌다 해 이 P1도 울렸다 끝났다 한다(지속 시간 없음) | §13.6의 해제 방법 |
| `OmsUnmonitored` | P1 | `unmonitored`가 1이고 OMS가 살아 있음(30초 안에 `oms_up` = 1이 있음: `OmsDown`이 아님), 2분 지속 | 워처의 하트비트가 오지 않는다. OMS는 새 일반 주문을 거절하고 `unmonitored_cancel_us`(기본 60초) 뒤 걸린 일반 주문을 스스로 취소한다. 시작마다 워처의 첫 하트비트까지 몇 초 켜지므로 2분을 둔다 | 워처를 본다(§13.3) |
| `OmsHoldLasting` | P1 | 지나가는 보류(`link_down`, `resync`, `in_doubt`, `no_config`, `venue_setting`, `account_mode`)가 1이고 OMS가 살아 있음(같은 30초 창), 5분 지속 | 스스로 풀리는 보류가 5분 넘게 남아 거래가 멈췄다 | 런북 7장(연결, 결과 불명 주문, 설정) |
| `OmsOperatorHalt` | P3 | `operator_account`가 1 | 운영자가 멈췄다. 대시보드와 주간 검토만 | 다시 거래하려면 `resume` |
| `OmsLimitPassed` | P1 | `oms_limit_distance` < 0 | 한도를 이미 넘었다 | D1 화면에서 한도와 거리를 보고 포지션이나 주문을 줄인다 |
| `OmsLimitNear` | P2 | 0 ≤ 거리 < 한도 절댓값의 10%, 1분 지속 | 한도에 가깝다. 전략이 한도에 붙어 있으면(거리 0) 계속 울린다: 결함이 아니다 | 주간 검토 |
| `OmsParkedFills` | P2 | `oms_parked_fills` > 0, 5분 지속 | 주문에 붙이지 못한 체결이 남았다 | `omsctl status`로 그 체결을 본다 |
| `ProjectorTailError` | P2 | `projector_tail_error` = 1 | 프로젝터가 저널을 읽다 오류(체크섬 등)를 만나 그 뒤를 읽지 않는다(설계 §8.2). 화면은 멈춘 값이다 | `journalctl -u oms-projector`, `oms-node verify` |
| `ProjectorLagHigh` | P2 | 뒤처진 기록 > 10 000, 5분 지속 | 화면과 `oms_*` 알림이 늦다 | 프로젝터의 CPU·메모리와 VictoriaMetrics를 본다 |
| `ProjectorNotCaughtUp` | P2 | `projector_caught_up` = 0, 10분 지속 | 그동안 `oms_*` 상태 값이 없어 보류·한도 알림이 울릴 수 없다 | 같음 |
| `ProjectorLogsRejected` | P2 | 10분 안에 VictoriaLogs가 거절한 줄이 늘었음 | 사건 타임라인에 구멍이 난다(설계 §8.3 "VM/VL 쓰기 실패") | `journalctl -u victorialogs` |
| `ProjectorObsPushDropping` | P2 | 10분에 `obs_push_dropped_total{service="oms-projector"}`이 늘었음 | 프로젝터가 VM·VL로 보내지 못한 줄을 버린다 | 두 저장소가 살아 있는지 본다 |

- 보류 알림 등급(ADR-037). `HoldReason`의 사유마다 정확히 한 등급이다. 래치: 곧바로 P1이고 꺼진 OMS에서도 울린다. 사람이 명령으로 푼다. 다만 `storage_low`는 공간을 만들면 스스로 풀린다: 디스크가 찬 것은 기다리지 않고 알리는 쪽이 안전해 이 등급에 둔다. 관문(`unmonitored`): 시작마다 워처의 첫 하트비트까지 켜진다. 지나감: 스스로 풀린다. 운영자: 사람이 걸었다. `operator_strategy`와 `strategy_link`는 전략의 보류에만 나와 프로젝터가 넣지 않으므로 등급이 없다. 새 사유를 코어에 더하면 배치 검사 R12가 등급을 정하라고 실패한다.
- `oms_holds`는 저널의 마지막 상태라 OMS가 꺼진 동안에도 남는다. 그래서 관문과 지나감은 OMS가 살아 있을 때만 울린다: 30초 창에 `oms_up` = 1이 하나라도 있을 때, 곧 `OmsDown`과 같은 창으로 `OmsDown`이 아닐 때다. 한 순간의 `oms_up`을 보면 상태 API가 가끔 답하지 못하는 OMS(여섯 번 중 두 번)에서 0인 평가마다 지속 시간이 처음부터 다시 시작해, 보류가 20분 넘어도 `OmsHoldLasting`도 `OmsDown`도 울리지 않는다. 계획된 정지(§13.5)가 남긴 `unmonitored`나 충돌이 남긴 `link_down`이 30분마다 P1을 되풀이하지 않는다. 꺼진 OMS는 `OmsDown`이 알린다. 래치와 운영자 등급은 꺼진 OMS에서도 울린다: 다음 시작에 그대로 걸려 있다. 다만 프로젝터가 OMS가 꺼진 동안 시작하면 저장한 커서까지만 읽는다: 그 뒤에 저널된 래치는 OMS가 다시 답할 때까지 `oms_holds`에 없다. 그때는 `omsctl status`가 답이다(OMS를 띄운 뒤).
- 많은 P1 상태는 OMS와 워처가 직접(`[OMS P1]`, `[WATCH P1]`)도 보낸다. `[MON P1]`은 두 번째의 독립된 길이다(직접 알림 길이 죽거나 보낼 곳이 가득 차도 보인다). 겹친 문자는 주간 검토에서 본다(소유자 질문 Q7).
- 이 규칙은 운영자 설정의 세 값에 기댄다(§13.2): 프로젝터 `poll_ms` ≤ 10 000(넘으면 30초 창이 비어 `OmsDown`이 울리지 않을 수 있음), `disk_every_ms` ≤ 60 000(5분을 넘으면 `JournalDiskGaugeMissing`이 깜박임), 워처 `export_ms` ≤ 20 000. 이 값은 아무것도 검사하지 않는다.
- 문턱값(30초, 2분, 5분, 10%, 10 000 기록, 10분)은 판단(모델 아님)이다. 남은 일수 7·2일과 5분 부재는 설계 값이다(소유자 질문 Q5).

**워처** (`watcher.rules.json`, 그룹 `watcher`, 10초)

워처는 자기 클라이언트로 VictoriaMetrics에 직접 넣는다(`obs-push`를 쓰지 않음). 모든 계열에 `venue="bybit"`, `host`, `watcher`가 붙는다. 뜻과 할 일의 자세한 것은 [watcher.md](watcher.md)의 지표 표.

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| `WatcherDown` | P1 | 거래 거래소마다 하나. `watcher_up`이 1분 동안 없음 | 워처가 죽었거나 VictoriaMetrics에 쓰지 못한다. 그동안 대사(W1~W4)도 OMS가 조용할 때의 킬(W5)도 없다. 저널이 마운트되지 않은 재부팅 뒤에는 워처가 시작하지 않는다(§13.4) | `systemctl status watcher`, `journalctl -u watcher`. 재부팅 뒤면 먼저 `findmnt /mnt/nvme/hl-oms-journal` |
| `WatcherMismatchActive` | P1 | 검사(`check`)마다 확정된 불일치가 1 | 워처가 OMS 저널과 거래소의 차이를 확정했다. OMS는 `watcher_mismatch`로 보류한다 | 원인을 고친 뒤 `clear-hold --reason watcher_mismatch`(§13.6) |
| `WatcherKillActive` | P1 | `watcher_kill_active` = 1 | 킬 실행 중: 마커, `watcher_kill`, OMS 단위 정지, 워처 키로 일괄 취소 | 워처의 `[WATCH P1]`로 단계를 보고, 끝난 뒤 사람이 OMS를 띄워 `clear-hold --reason kill`(§13.6) |
| `WatcherKillHaltOwed` | P1 | `watcher_kill_halt_owed` = 1 | 킬이 OMS에 정지를 빚졌다: OMS가 래치 없이 거래할 수 있다. 재부팅 뒤 OMS가 꺼져 있는 동안은 정상이다(OMS가 답한 적이 없어 마커 경로를 확인 못 함, §13.4) | 재부팅 뒤면 OMS를 띄우고 `늦은 정지: OMS가 다시 답해 watcher_kill로 래치함`을 본 뒤 해제. OMS가 도는데 남거나 `늦은 정지 실패`가 오면 손으로 멈춘다(런북 7.18) |
| `WatcherAuthRejected` | P1 | `watcher_auth_rejected` = 1 | Bybit가 키를 거절했거나 키가 시작 규칙에 더는 맞지 않는다. 재시작까지 워처가 Bybit에 아무것도 보내지 않는다: 대사도 킬의 일괄 취소도 없다 | 오류 줄로 원인(키, IP)을 보고 고친 뒤 워처를 다시 띄운다 |
| `WatcherApiKeyExpiring` | P2 | 키 남은 날 < 14(설계 R5 SHOULD 4). Bybit의 `expiredAt`을 읽지 못하면 계열이 없어 울리지 않는다: `journalctl -u watcher`의 `expiredAt … cannot be read` 경고 한 줄뿐 | 만료되면 위의 거절이 된다 | 새 키를 만들어 `/etc/hl-oms/watcher-bybit.toml`을 바꾸고 다시 띄운다 |
| `WatcherPublicIpNotOk` | P2 | `watcher_public_ip_ok` = 0, 2분 지속 | 이 PC의 공인 IP가 키의 IP 목록에 없거나 확인하지 못했다. 정말 바뀌었으면 곧 키가 거절된다 | `journalctl -u watcher`의 `public IP` 경고, 키의 IP 목록 |
| `WatcherCheckStale` | P2 | 검사의 마지막 성공 뒤 30초 넘음, 1분 지속 | 그 검사가 돌지 못한다. W1·W2가 10초를 넘으면 OMS는 이미 `unmonitored`로 새 일반 주문을 거절한다(`OmsUnmonitored`가 2분 뒤 P1) | 요청 오류(`watcher_request_errors_total`)와 로그 |
| `WatcherHeartbeatStale` | P2 | 마지막으로 기록된 하트비트 뒤 30초 넘음, 1분 지속. 하트비트가 한 번도 기록되지 않았으면 계열이 없어 울리지 않는다(그때는 `OmsUnmonitored`) | OMS의 `monitor.sock`에 하트비트가 닿지 않는다 | OMS가 도는지, `monitor.sock` 줄 |
| `WatcherW5Unarmed` | P2 | `watcher_w5_armed` = 0이고 킬 중이 아님, 5분 지속. `[kill]`이 없는 워처(킬 계열 없음)는 울리지 않음 | OMS가 멈춰도 워처가 킬하지 않는다 | 시작 확인이 다시 묻는 중인지 로그로 본다 |
| `WatcherJournalError` | P2 | `watcher_journal_error` = 1 | 워처가 저널을 읽지 못해 W2·W4가 멈췄다 | 런북 7.17, 데이터 디렉터리의 권한과 마운트 |
| `WatcherAlertsFailing` | P2 | 10분 안에 Telegram 직접 알림 실패가 늘었음 | `[WATCH P1]`이 오지 않을 수 있다 | 토큰 파일, 채팅의 봇, 이 PC의 Telegram 도달성(§10) |
| `WatcherAlertsDropped` | P2 | 10분 안에 버린 직접 알림이 늘었음 | 대기열이 가득 차 알림을 버렸다. 다시 오지 않는다 | `journalctl -u watcher` |

- OMS가 꺼지면 `WatcherCheckStale`, `WatcherHeartbeatStale`, `WatcherW5Unarmed`는 `OmsDown`이 막는다(§10). 워처의 P1과 키·알림 경로 알림은 막지 않는다.
- `WatcherDown`은 워처 `[intervals] export_ms` ≤ 20 000에 기댄다(1분 창에 세 번, §13.2). 코드는 60 000까지 받고 배치 검사는 그 값을 읽지 못한다.
- 문턱값(1분, 2분, 30초, 5분)은 판단(모델 아님)이다. 키 14일은 설계 값이다(소유자 질문 Q5). 킬·불일치·거절된 키는 워처가 `[WATCH P1]`로도 보낸다: `[MON P1]`은 두 번째 길이다(Q7).

**시스템** (`system.rules.json`)

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| `Watchdog` | watchdog | `vector(1)`, 늘 울림(그룹 `watchdog`) | 바깥 dead-man 수신자가 이것이 끊긴 것을 보고 스택이 죽었음을 안다. 바깥 서비스는 소유자가 정한다(Q1). 그때까지 이 층은 바깥으로 아무것도 알리지 않는다 | — |
| `ObsComponentDown` | P2 | `up{job=~"victorialogs|vmalert-logs|alertmanager"} == 0`, 2분 지속 | 그 구성 요소가 응답하지 않는다. 죽은 VictoriaMetrics나 vmalert-metrics는 자기 알림을 낼 수 없다: 그것은 `Watchdog`의 몫이다 | `systemctl status <job 이름>` |
| `VmalertIterationMissed` | P2 | `count(increase(vmalert_iteration_missed_total[10m]) > 0)`: 10분에 평가 주기를 놓친 규칙 그룹이 있음. 그룹이 몇 개든 알림 하나(값 = 그룹 수) | 그동안 알림이 늦다. 대개 이 PC 전체가 멈춘 것이고, 문자 끝에 원인 추정이 있다(메모리·디스크·CPU, ADR-049) | §4.2의 표에서 문자의 말을 찾는다 |
| `AlertmanagerTelegramFailing` | P2 | 10분에 Telegram 보내기 실패 | 알림이 Telegram으로 오지 않을 수 있다(이 알림 자신도) | 대시보드에서 보고 `journalctl -u alertmanager` |
| `ObsMemoryNearCap` | P3 | 구성 요소의 상주 메모리 > 단위 `MemoryMax`의 90%(VM·VL 1G, vmalert 200M, Alertmanager 100M; Grafana는 긁지 않음), 또는 수집기의 cgroup 메모리 > 그 cgroup 상한의 90%(상한이 없으면 이 항은 울리지 않음), 10분 지속 | 상한에 닿으면 강제 종료된다. 수집기는 다시 뜨는 약 2초 동안의 시세를 잃는다 | 주간 검토에서 상한이나 설정을 고친다. 수집기는 §4.2 |
| `HostMemoryLow` | P2 | `host_memory_available_bytes < 0.1 * host_memory_total_bytes`, 10분 지속(판단(모델 아님)) | 이 PC 전체의 쓸 수 있는 메모리가 모자라다. 더 줄면 커널이 프로세스를 강제로 끝낸다(수집기는 가장 나중) | §4.2 |
| `HostSwapHigh` | P3 | `host_swap_total_bytes - host_swap_free_bytes > 0.8 * host_swap_total_bytes`, 30분 지속(판단(모델 아님); 스왑이 없으면 울리지 않음) | 스왑이 거의 찼다. 메모리가 모자랄 때 내보낼 곳이 없다 | §4.2, 주간 검토 |

**로그** (`market-data-logs.rules.json`, 그룹 `md-logs`, `type: vlogs`, 30초)

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| `MdErrorLogs` | P2 | 지난 5분에 `service:="md-collector" level:=error` 줄이 거래소별로 1개 이상 | 수집기가 error 줄을 남겼다. 5분 창이라 줄 하나나 한 번의 폭주가 발생 하나·해소 하나가 된다(30초마다 한 쌍이 아님) | VictoriaLogs에서 그 줄을 읽는다 |

같은 파일의 그룹 `md-logs-recording`(30초)은 알림이 아니라 기록 규칙 하나다: `md_collector_error_lines_5m` = 지난 5분의 그 줄 수(`MdErrorLogs`의 식에서 `| filter errors:>0`을 뺌), 거래소별. vmalert-logs가 VictoriaMetrics에 쓰고(`-remoteWrite.url`) 계열은 `{venue, stats_result="errors"}`다(`stats_result`는 vmalert가 stats 결과의 이름으로 붙임, 가정 A-28). 줄이 없으면 계열이 없다. D3의 "수집기가 남긴 오류 줄" 패널이 그린다(§12.5, ADR-045).

**일일 작업** (vmalert 규칙이 아님: 작업 단위의 처리기가 Alertmanager에 직접 올린다, §4, ADR-043)

| 이름 | 등급 | 조건 | 뜻 | 할 일 |
|---|---|---|---|---|
| `DailyJobFailed` | P2 | 봉인·아카이버·감사·내보내기 단위가 실패함(`OnFailure=`). 라벨 `unit`, 거래소 템플릿이면 `venue`(내보내기는 없음). 같은 단위의 다음 성공이 풀고(`OnSuccess=`), 그렇지 않으면 26시간 뒤 저절로 끝남 | 일일 작업이 끝나지 않았다: 봉인되지 않은 시간, 만들지 못한 L1(뒤 날짜도 밀림), 감사·verify 못 한 날짜, 레이크에 쓰지 못한 저널 날짜 | 문자의 `Result`와 종료 코드를 보고 `journalctl -u <unit>`. 종료 코드의 뜻은 §4.1(감사), §13.7(내보내기). 아카이버의 메모리 상한이면 §4의 손 실행 |

- Alertmanager가 vmalert를 거치지 않고 받으므로 `vmalert/` 규칙 파일과 R1~R8의 검사 대상이 아니다. 배치 검사 U25가 단위의 연결과 처리기를 고정한다(§7).
- 4번 경로(`telegram-p2`, 해소 문자 있음)로 간다. 새 억제 규칙은 없다. 수집기 억제 규칙의 이름 패턴에 걸리지 않으므로 수집기가 죽어 있어도 온다. OMS가 꺼진 날 내보내기가 종료 코드 3으로 실패하면 `OmsDown`(P1)과 `DailyJobFailed`(P2)가 둘 다 온다: 받아들였다(내보내기 쪽은 날짜가 밀렸다는 다른 사실이다).

## 10. 알림 전달 (Alertmanager와 Telegram)

`alertmanager/alertmanager.json`(설치 경로 `/etc/hl-oms-obs/alertmanager/alertmanager.json`)이 vmalert 둘이 보낸 알림을 등급에 따라 보낸다. 묶음 대기·간격·반복 시간은 판단(모델 아님)이고 주간 검토에서 고친다. 배치 검사 R10이 아래 표의 값을 그대로 요구하므로 고칠 때는 검사의 경로 표(`crates/xtask/tests/deploy/alertmanager.rs`의 `ROUTES`)와 이 표를 함께 고친다.

| 순서 | 맞춤 조건 | 수신자 | 묶음 대기 / 간격 / 반복 | 보내는 곳 |
|---|---|---|---|---|
| 1 | `alertname="Watchdog"` | `deadman` | 0초 / 1분 / 1분 | 아무 데도(자리 표시, 아래) |
| 2 | `severity="P1"` | `telegram-p1` | 10초 / 1분 / 30분 | Telegram, 소리 있음, 해소 문자 보냄 |
| 3 | `alertname="LakeAuditFailed"` | `telegram-p2-noresolve` | 30초 / 5분 / 4시간 | Telegram, 소리 없음, 해소 문자 없음 |
| 4 | `severity="P2"` | `telegram-p2` | 30초 / 5분 / 4시간 | Telegram, 소리 없음, 해소 문자 보냄 |
| 그 밖 | P3와 나머지 | `null` | — | 아무 데도: 대시보드와 주간 검토만(설계 §8.3) |

- 알림은 `alertname`, `venue`, `unit`으로 묶는다. 문자 하나는 한 알림 이름, 한 거래소다. `unit` 라벨은 `DailyJobFailed`에만 있어(vmalert 알림에는 없으므로 그 묶음은 그대로) 일일 작업마다 묶음이 따로다: 실패한 적 없는 작업의 해소가 같은 거래소의 다른 작업의 울리는 묶음에 섞여 문자를 만들지 않는다(§4, ADR-043).
- 문자 모양(일반 글자, HTML 아님: 라벨 값이 서식으로 읽히지 않음). 첫 줄 `[MON P1] <알림 이름> <거래소> 발생 <N>건` 또는 `… 해소`, 그다음 알림마다 한 줄 `- <summary> (<MM-DD HH:MM:SS> UTC)`. 해소된 알림의 줄은 `(해소)`로 시작한다. 거래소 라벨이 없는 알림(예: `ObsComponentDown`)은 거래소 자리를 비운다. P2는 `[MON P2] `로 시작한다.
- 직접 알림(`[MD P1]`, `[WATCH P1]`)과 같은 봇이다(설계 Q18: 같은 봇, 머리말로 구분). Alertmanager는 `telegram.json`을 읽지 못하므로 토큰과 채팅 ID는 각각 한 줄짜리 파일이다: `/etc/hl-oms/alertmanager-telegram-token`, `/etc/hl-oms/alertmanager-telegram-chat-id`(0640, 그룹 `hlobs`, §8). 저장소에는 경로만 있다. 배치 검사(R11)는 설정 안의 토큰·채팅 ID 값과 다른 API 주소를 거부한다.
- **Telegram 도달성(운영 항목 X4, ADR-042).** 이 PC에서 `api.telegram.org`의 DNS 주소(`149.154.166.110`)는 시간 초과된다. Alertmanager는 설정한 주소로만 보내므로, Telegram 설정 셋의 `api_url`은 로컬 중계 `http://127.0.0.1:18081`이다(`tg-relay.service`). 길: Alertmanager → `tg-relay` → `alert-direct`의 두 경로(DNS, 그다음 고정 주소 `149.154.167.220`, 둘 다 `api.telegram.org`의 인증서를 확인) → Telegram. 중계는 `POST /bot<토큰>/sendMessage`만 넘기고 Telegram의 상태와 본문을 그대로 돌려주므로 Alertmanager의 재시도와 `alertmanager_notifications_failed_total`이 그대로 동작한다. 경로가 모두 실패하면 502(`"ok": false`). 로그(`journalctl -u tg-relay`)에는 경로 번호와 주소, 상태 또는 오류 종류만 있다(토큰·채팅 ID·문자 없음). **중계가 죽었거나 경로가 모두 실패하면** `[MON …]` 문자는 오지 않는다. 보이는 것: Alertmanager의 전송 실패 → `AlertmanagerTelegramFailing`(P2)이 대시보드에서만 보인다(그 알림도 중계로 가야 하므로). systemd가 실패한 중계를 5초 뒤 다시 띄운다. 직접 알림(`[MD P1]`, `[OMS P1]`, `[WATCH P1]`)은 중계를 거치지 않고 자기 두 경로로 그대로 간다. 중계 자신의 지표와 알림은 없다(ADR-042 §7). 설치(X1) 때 P1·P2 경로마다 시험 알림을 하나씩 보내 도착을 확인한다.
- **dead-man(소유자 결정 D3, 질문 Q1).** `Watchdog`은 늘 울리고 1분마다 `deadman` 수신자로 간다. 지금 이 수신자에는 연동이 없다(자리 표시). 그래서 스택 전체가 죽어도 바깥에서 알려 주는 것이 없다. 바깥 서비스를 정하면 `deadman`에 `webhook_configs`의 `url_file`(주소는 `/etc/hl-oms/` 아래 파일)을 더한다. `url`이나 `http_config`를 쓰지 않는다(R11). 그때까지 배치 검사 R10은 `deadman`에 어떤 연동이 있어도 실패한다. 바깥 서비스를 더하는 변경이 이 규칙을 바꾼다.
- **억제 규칙.** 거래소의 `MdCollectorDown`(P1)이 울리는 동안 같은 거래소의 P2·P3 알림 중 이름이 `Md.*`, `LakeSealLag`, `LakeDiskDaysLeft.*`인 것은 보내지 않는다(설계 §8.3 B3 "파생 알림 억제"). 이것들은 수집기 자신이 넣는 값(`md_*`, `lake_seal_lag_hours`, `lake_disk_free_bytes`)과 그 로그 줄로 판단하므로 수집기가 죽으면 함께 울릴 뿐이다. 막지 않는 것: P1 알림 모두(`LakeL0WriteError`, `LakeDiskDaysLeftCritical`), qdp 감사기가 넣는 값의 알림(`LakeAuditFailed`, `LakeAuditStale`, `LakeNotAudited`), 스택 알림. 거래소 라벨이 없는 알림은 막지 않는다.
- **프로젝터 억제 규칙.** 거래소의 `ProjectorDown`(P2)이 울리는 동안 같은 거래소의 P2·P3 `JournalDiskGaugeMissing`은 보내지 않는다: 그 계열을 넣는 것은 프로젝터뿐이다. 다른 OMS 알림은 막지 않는다(프로젝터가 죽으면 그것들은 값이 없어 어차피 울리지 않는다, §9).
- **OMS 억제 규칙.** 거래소의 `OmsDown`(P1)이 울리는 동안 같은 거래소의 P2·P3 `WatcherCheckStale`, `WatcherHeartbeatStale`, `WatcherW5Unarmed`는 보내지 않는다(설계 §8.3 B3 "oms_down이면 파생 알림 억제", ADR-038): W1 라운드는 OMS 상태 API가 있어야 돌고, 하트비트를 받을 OMS가 없고, W5는 OMS가 답해야 다시 무장한다. 워처의 P1(킬, 빚진 정지, 불일치, 거절된 키)과 `WatcherApiKeyExpiring`, 알림 경로 알림은 막지 않는다.
- **OMS가 꺼진 동안 시세 알림은 막지 않는다**(ADR-037, 소유자 질문 Q4). 수집기는 OMS 없이 혼자 레이크에 쓴다. OMS는 `Restart=no`라 꺼진 시간이 사람이 올 때까지 몇 시간일 수 있고, 그동안 `Md*` 알림을 막으면 원본 시세를 잃는 것이 숨는다. 원하면 억제 규칙 하나를 더하고 배치 검사의 표(`alertmanager.rs`의 `INHIBITS`)도 고친다.
- **`LakeAuditFailed`는 해소 문자를 보내지 않는다.** 이 알림은 26시간 뒤 저절로 끝나지만 그것은 파일이 고쳐졌다는 뜻이 아니다(§9). 그래서 3번 경로가 P2 경로보다 먼저 이 알림을 받아 해소 문자가 없는 수신자로 보낸다. 끝난 뒤에도 `crypto/audit/venue=<v>/date=<d>.json`을 확인한다. 고쳐질 때만 끝나는 지표(현재 실패 수)는 qdp가 지표 이름을 정하므로 qdp 후속 작업이다.

## 11. 규칙 확인과 주간 소음 검토

규칙 파일을 고친 뒤, CI의 `rules` 작업이 돌리는 것과 같은 검사(지표 규칙의 문법과 시험)와, CI에 없는 로그 규칙의 문법을 본다:

```sh
tools/ci/rule_tests.sh <vmalert-prod와 vmalert-tool-prod가 있는 폴더>
vmalert-prod -dryRun -rule.defaultRuleType=vlogs -rule=deploy/observability/vmalert/logs/market-data-logs.rules.json
```

- `-dryRun`은 식의 MetricsQL·LogsQL 문법을 본다. 나쁜 식이면 `fatal` 줄이 나온다. 알림 문구 속 `query`의 문법은 보지 않는다: 이름·라벨·함수는 배치 검사(R1·R3·R4)가, 문법과 그려진 글은 `vmalert-tool unittest`가 본다(`query`를 실제로 돌린다, ADR-049).
- `vmalert-tool unittest`는 알림마다 울리는 경우와 울리지 않는 경우를 시계 없이 재생한다. 테스트 파일의 `exp_annotations`는 규칙의 `summary`(틀이면 그려진 글)와 글자까지 같아야 하므로 `summary`를 고치면 테스트 파일도 고친다. 로그 규칙에는 테스트가 없다(`-dryRun`만).
Alertmanager 설정을 고친 뒤(같은 디렉터리의 `amtool`, 네트워크 없음):

```sh
cd deploy/observability/alertmanager
amtool check-config alertmanager.json
amtool config routes test --config.file=alertmanager.json alertname=Watchdog severity=watchdog   # deadman
amtool config routes test --config.file=alertmanager.json alertname=MdCollectorDown severity=P1 venue=bybit   # telegram-p1
amtool config routes test --config.file=alertmanager.json alertname=LakeAuditFailed severity=P2 venue=bybit   # telegram-p2-noresolve
amtool config routes test --config.file=alertmanager.json alertname=MdGapsHigh severity=P2 venue=bybit   # telegram-p2
amtool config routes test --config.file=alertmanager.json alertname=LakeNotAudited severity=P3 venue=bybit   # null
amtool config routes test --config.file=alertmanager.json alertname=OmsDown severity=P1 venue=bybit   # telegram-p1
amtool config routes test --config.file=alertmanager.json alertname=WatcherCheckStale severity=P2 venue=bybit   # telegram-p2 (OmsDown이 울리면 억제)
```

- `check-config`는 토큰·채팅 ID 파일이 없어도 통과한다(파일은 보낼 때 읽는다). 문자 틀은 `amtool template render --template.glob=<빈 파일> --template.text="<message 값>"`으로 그려 본다(amtool의 예시 데이터라 알림 이름은 비어 나온다).
- `cargo test --locked -p xtask --test deploy`(§7)는 CI에서도 돈다. 규칙이 없는 지표를 쓰거나 등급이 없거나 설계의 식이 바뀌면 실패한다.

주간 소음 검토(설계 §8.3): 매주 알림마다 울린 횟수와 조치 여부를 보고, 조치가 없던 알림은 문턱값을 고치거나 지운다. 고친 문턱값은 규칙 파일과 이 표에 함께 적는다.

## 12. Grafana (화면 D1~D7)

Grafana는 보기만 한다. 알림은 vmalert와 Alertmanager가 낸다(`[unified_alerting] enabled = false`, 설계 표 8-5). 거래 안전 경로는 Grafana에 기대지 않는다(설계 §2). Grafana 자신은 긁지 않으므로 그 메모리와 생존은 D3에 나오지 않는다. Grafana의 `/metrics`는 로그인 없이 Tailscale 리스너에서 닿으므로 끈다(§12.2, ADR-047).

| 저장소 파일 | 설치 경로 | 내용 |
|---|---|---|
| `grafana/grafana.ini` | `/etc/hl-oms-obs/grafana/grafana.ini` | 주소, 포트 3000, 저장 경로(`/mnt/nvme/observability/grafana`, 플러그인은 그 아래 `plugins`), 프로비저닝 경로, 끈 기능. 이 파일의 키 말고 다른 키를 더하면 G2가 실패한다(검사가 읽지 않는 로그인 길을 열지 않게). 키를 더하려면 검사의 목록(`INI_KEYS`)도 함께 고친다 |
| `grafana/provisioning/datasources/hl-oms.yaml` | `/etc/hl-oms-obs/grafana/provisioning/datasources/hl-oms.yaml` | 데이터 소스 둘: `VictoriaMetrics`(uid `vm`, `prometheus` 형식, `http://127.0.0.1:8428`, 기본), `VictoriaLogs`(uid `vl`, `victoriametrics-logs-datasource`, `http://127.0.0.1:9428`). 둘 다 Grafana 서버가 읽는다(`access: proxy`: iPhone의 브라우저는 이 PC의 127.0.0.1에 닿지 못한다). 화면에서 고칠 수 없다 |
| `grafana/provisioning/dashboards/hl-oms.yaml` | `/etc/hl-oms-obs/grafana/provisioning/dashboards/hl-oms.yaml` | 파일 제공자 하나: `/etc/hl-oms-obs/grafana/dashboards`를 읽는다. 화면에서 지우거나 저장하지 못한다 |
| `grafana/dashboards/d1-trading.json`, `d2-market-data.json`, `d3-system.json`, `d4-events.json`, `d5-market-data.json`, `d6-pipeline.json` | `/etc/hl-oms-obs/grafana/dashboards/` | 대시보드 여섯. 설치 지도에 파일마다 한 줄이 있다. 제공자는 디렉터리 전체를 읽으므로 설치(X1)가 파일을 복사하면 Grafana가 다시 읽는다 |

모든 파일은 JSON으로 쓴 YAML이다(§1). 시작할 때 `provisioning/plugins`와 `provisioning/alerting` 디렉터리가 없다는 오류 줄이 나오지만 시작은 계속된다(2026-11-25 시험). 줄이 보기 싫으면 설치본 아래에 빈 디렉터리 둘을 만든다.

### 12.1 주소 (소유자 질문 Q3)

- 저장소의 `http_addr = 192.0.2.1`은 자리 표시다(RFC 5737 TEST-NET-1, 이 PC에 배정되지 않음). 이 값으로는 Grafana가 시작하지 않는다. 확인(2026-11-25, Grafana 13.3.2, 저장소 파일 그대로, 경로만 임시 디렉터리로): `failed to open listener on address 192.0.2.1:3000: listen tcp 192.0.2.1:3000: bind: cannot assign requested address`, 종료 코드 1.
- 값이 비었거나 줄이 없으면 Grafana는 모든 인터페이스에서 듣는다(설계 §8.4). 그래서 비워 두지 않고, 시작을 거부하는 주소를 두었다.
- 설치할 때 설치본만 이 PC의 Tailscale 주소(`tailscale ip -4`, 100.64.0.0/10)로 바꾼다. 저장소 파일은 자리 표시 그대로 둔다(공개 저장소에 이 PC의 주소를 올리지 않음). 다시 설치하면 다시 바꾼다. 배치 검사 G1은 `192.0.2.1`과 이 범위의 주소만 받는다.
- 설정은 `grafana.ini`에만 둔다. `GF_*` 환경 변수, `cfg:` 인자, `--configOverrides`는 파일을 덮고 `--profile-addr`는 따로 리스너를 연다. 배치 검사는 파일만 읽으므로 단위에 이것들이 있으면 G1이 실패한다.

### 12.2 관리자 암호와 접근

- `[security] admin_password = $__file{/etc/hl-oms/grafana-admin-password}`: 암호 한 줄짜리 파일(0640, 그룹 `hlobs`, §8). 저장소에는 경로만 있다. 파일이 없으면 Grafana는 시작하지 않는다(2026-11-25 시험: `got error while expanding security.admin_password with expander 'file': … no such file or directory`, 종료 코드 1).
- 이 값은 첫 시작 때 관리자 계정에 쓰인다(Grafana 13.3.2 `conf/defaults.ini`의 설명: "can be changed before first start of grafana, or in profile settings". 첫 시작 뒤에 파일만 바꾸면 어떻게 되는지는 시험하지 않음). 첫 시작 뒤에 파일을 바꾸면 이렇게 맞춘다(셸 기록에 암호가 남지 않게 표준 입력으로, `--password-from-stdin`은 이 판의 `grafana cli` 도움말에 있음):

  ```sh
  sudo sh -c 'runuser -u hlobs -- /opt/grafana/bin/grafana cli --homepath /opt/grafana --config /etc/hl-oms-obs/grafana/grafana.ini \
    admin reset-admin-password --password-from-stdin < /etc/hl-oms/grafana-admin-password'
  ```

  `<` 넘겨주기는 그 명령을 부르는 셸이 연다. 그래서 root 셸(`sudo sh -c`) 안에 둔다: `hlobs` 그룹이 아닌 운영자의 셸에서 `sudo -u hlobs … < 파일`로 쓰면 Grafana가 돌기 전에 "permission denied"로 멈춘다. 이 명령은 시험하지 않았다(`--help`로 플래그만 확인).
- 익명 접근은 꺼져 있다(`[auth.anonymous] enabled = false`, G2). 시험에서 로그인 없는 `/api/search`는 401이었다.
- Grafana 자신의 지표 끝점 `/metrics`는 꺼져 있다(`[metrics] enabled = false`, G2, ADR-047). 기본은 켜짐이고 basic auth를 따로 정하지 않으면 로그인을 묻지 않는다(가정 A-31). Grafana는 Tailscale 주소에서만 들으므로(루프백 리스너 없음) 긁기 대상(127.0.0.1만, U8)이 될 수 없다. 그래서 Grafana의 메모리는 D3에 없다(결정 U-27). 설치(X1) 뒤 Tailscale 주소의 `:3000/metrics`가 404인지 본다.
- 바깥으로 나가는 호출은 끔(판단(모델 아님)): 사용 통계(`reporting_enabled`), 갱신 확인 둘, 뉴스, 미리 깔리는 플러그인(`preinstall_disabled`), 플러그인 서명 키 내려받기(`public_key_retrieval_disabled`: 첫 시험에서 Grafana가 시작하자마자 grafana.com에서 키를 받으려 한 줄이 있어 끔), 브라우저의 gravatar(`disable_gravatar`). 이 설정으로 돌린 두 번째 시험의 기록에는 바깥 주소로 가는 줄이 없었다.

### 12.3 VictoriaLogs 플러그인

`victoriametrics-logs-datasource`는 Grafana에 들어 있지 않다. 운영자가 한 번 깐다(VictoriaLogs v1.54.0과 맞는 판, 표 8-5):

```sh
sudo -u hlobs /opt/grafana/bin/grafana cli --homepath /opt/grafana --pluginsDir /mnt/nvme/observability/grafana/plugins \
  plugins install victoriametrics-logs-datasource <판>
```

판을 적지 않으면 가장 새 판이 깔린다(`grafana cli plugins install --help`: "install <plugin id> <plugin version (optional)>"). 고른 판을 설치 기록에 적는다. 이 판과 VictoriaLogs v1.54.0이 맞는지, 플러그인을 깐 뒤의 시작은 시험하지 않았다.

플러그인이 없어도 데이터 소스는 목록에 나온다(스펙 단계와 2026-11-25 시험). D1·D2·D3·D5·D6는 VictoriaLogs를 읽지 않는다(D3의 오류 줄 패널은 vmalert-logs가 VictoriaMetrics에 쓴 기록을 읽는다). D4(사건 타임라인)의 사건·프로젝터 로그 패널은 이 플러그인 없이 비어 있다.

### 12.4 D2 시세 수집 감시: 수집이 비거나 늦는 곳이 있나

수집이 건강한지만 본다. 종목의 스프레드와 호가는 D5(§12.10). 종목이 수백 개가 되어도 패널의 선과 행이 늘지 않는다(G11, ADR-044): 패널은 거래소·시장·채널·연결별이고, 종목은 가장 나쁜 20개를 보이는 표(`topk`, 순간 질의)로만 나온다. 알림이 시장 단위로 울리면 그 아래 표에서 원인 종목을 찾는다.

변수: `거래소`(`label_values(md_collector_heartbeat_ts, venue)`) 하나. 종목 변수는 없다. 숫자는 그 알림의 문턱값을 선으로 보여 준다.

| 패널 | 값 | 관련 알림(§9) |
|---|---|---|
| 1초에 받는 데이터 건수, 1초에 받는 데이터 양(시장별) | `md_msgs`·`md_bytes`의 1분 합 / 60 | `MdConnectionSilent` |
| 수집 중인 데이터 흐름 수(시장·채널별) | `count by (venue, market, channel) (md_last_msg_age_s)`: 값을 내는 주제(종목·채널) 수. 종목을 더하면 늘고, 갑자기 줄면 수집기가 주제를 잃었다 | — |
| 10분 동안 빠진 데이터 횟수(시장별) | `sum by (venue, market) (increase(md_gaps_total[10m]))`: 주제마다 센 공백을 시장의 모든 채널에 걸쳐 더한 값, 선 20. `MdGapsHigh`의 식에서 ` > 20`을 뺀 값에 거래소 변수만 더함(G8이 같음을 확인) | `MdGapsHigh` |
| 10분 동안 다시 연결한 횟수(시장별 합, 채널별 최댓값) | 둘: 시장의 모든 채널을 더한 주제 합(알림의 값, 선 10)과 채널마다 주제 중 최댓값. 합은 `MdReconnectsHigh`의 식에서 ` > 10`을 뺀 값에 거래소 변수만 더함(G8이 같음을 확인). 채널별로 나누면 선마다 알림 값의 일부라 알림이 울려도 선이 10에 못 미친다. 재연결은 끊긴 연결의 주제마다 하나씩 세므로(`crates/md-collector/src/telemetry.rs`) 합은 한 번 끊겨도 그 연결의 주제 수만큼 오른다. 최댓값이 가장 많이 끊긴 연결의 실제 횟수다 | `MdReconnectsHigh` |
| 데이터가 늦게 도착한 정도(느린 1% 기준, 시장별) | `max by (venue, market) (md_recv_lag_ms{quantile="0.99"})`, 선 1000 ms | `MdRecvLagHigh` |
| 호가가 멈춘 종목 비율(시장·채널별) | 호가 채널(`orderbook.*`)에서 마지막 메시지가 60초보다 오래된 주제 / 그 채널의 모든 주제, 선 10%. `MdTopicsStale`의 식에서 ` > 0.1`을 뺀 값에 거래소 변수만 더함(G8이 같음을 확인). 거래 채널은 넣지 않는다: 조용한 종목의 거래 채널은 늘 60초를 넘기 때문. 멈춘 주제가 없으면 나누어지는 쪽이 비어 결과가 없으므로 패널 식은 뒤에 ` or 0 * <나누는 쪽>`을 붙인다: 주제가 있으면 0%, 수집기가 아무 주제도 내지 않으면 여전히 빈 패널이다(`or vector(0)`은 수집기가 죽어도 0%를 그리므로 G8이 거부한다) | `MdTopicsStale` |
| 받았지만 아직 저장 못 한 데이터(연결별) | `md_queue_bytes`, 선 8 MiB | `MdQueueHigh` |
| 호가가 가장 오래 안 들어온 종목 20개 | 표: `topk(20, max by (venue, market, symbol, channel) (md_last_msg_age_s{channel=~"orderbook.*"}))`(초). 60초를 넘은 행이 멈춘 주제다. 채널은 `MdTopicsStale`의 것만(G8이 같음을 확인): 모든 채널을 넣으면 조용한 종목의 거래 채널(늘 60초를 넘김)이 20행을 채워 멈춘 호가가 밀려날 수 있다(리뷰 2, 종목이 수백 개일 때, 판단(모델 아님)) | `MdTopicsStale`의 원인 종목 |
| 가장 늦게 도착하는 종목 20개 | 표: `topk(20, max by (venue, market, symbol, channel) (md_recv_lag_ms{quantile="0.99"}))` | `MdRecvLagHigh`의 원인 종목 |
| 10분 동안 데이터가 빠진 종목 | 표: `topk(20, increase(md_gaps_total[10m]) > 0)`. 공백이 없으면 비어 있다 | `MdGapsHigh`의 원인 종목 |
| 메시지 하나의 평균 크기 (시장·채널별) | 실선 `sum by (venue, market, channel) (sum_over_time(md_bytes[5m])) / sum by (…) (sum_over_time(md_msgs[5m]))`, 점선 기록 규칙 `md_bytes_per_msg:median7d`(지난 7일 중앙값, §9). 메시지 수가 그대로인데 실선이 뛰거나 떨어지면 거래소가 형식을 바꿨을 수 있다(다음 날 D6의 `parse_error`). 7일은 판단(모델 아님)이고 처음 7일은 중앙값이 모자란다(ADR-046) | 없음 |

- 표는 지금 값만 보인다(순간 질의). 몇 분 전에 나빴던 종목은 사라질 수 있다. 범위 질의의 `topk`는 단계마다 상위 20이라 시간 범위 전체로는 더 많은 종목을 그리므로 쓰지 않는다. 순간과 범위를 함께 켜도 Grafana는 둘 다 돌리므로 실패다(G11).
- D2의 공백·재연결·멈춘 주제 패널은 그 알림의 식을, 호가 주제 경과 표는 `MdTopicsStale`의 채널을 따라간다. 그 알림을 고치면 패널도 고친다(G8).
- `MdReconnectsHigh`(시장마다 주제 합 > 10)와 `MdGapsHigh`(합 > 20)는 합이라 종목 수와 함께 커진다. 한 연결의 주제가 10개를 넘으면 한 번의 끊김이 `MdReconnectsHigh`를 울린다. 알림 규칙은 바꾸지 않았다(ADR-044 §8, 소유자 결정).

### 12.5 D3 시스템: 서비스가 살아 있고 자원이 남았나

| 패널 | 값 | 관련 알림(§9) |
|---|---|---|
| 수집기 마지막 신호 뒤 지난 시간(거래소별) | `time() - md_collector_heartbeat_ts`, 선 60초 | `MdCollectorDown` |
| 모니터링 프로그램 살아 있나 | `up`(작업별) | `victorialogs`·`vmalert-logs`·`alertmanager`는 `ObsComponentDown`. `victoriametrics`·`vmalert-metrics`는 자기 알림을 낼 수 없어 `Watchdog`이 끊기는 것으로만 보인다(바깥 dead-man은 Q1 전까지 없음) |
| 메모리 사용률(상한 대비) | 구성 요소마다 상주 메모리 / 그 단위의 `MemoryMax`(§3), 그리고 수집기의 `md_collector_memory_bytes / md_collector_memory_max_bytes`(자기 cgroup의 `memory.current` / `memory.max`, 파일 캐시 포함, 상한이 없으면 선 없음), 선 0.9와 1. G8이 상한을 U6 표와 맞추고 수집기 식을 고정한다 | `ObsMemoryNearCap`(P3: 대시보드만) |
| CPU를 얼마나 쓰나 (코어 수) | 수집기 `rate(md_collector_cpu_seconds_total[5m])`, 관측 도구 `sum by (job) (rate(process_cpu_seconds_total[5m]))`(코어), 오른쪽 축에 이 PC가 바쁜 비율 `user+system / user+system+idle+iowait`(`host_cpu_seconds_total`, nice·irq·softirq·steal은 없음) | 없음 |
| 이 PC 메모리와 스왑이 남았나 | `host_memory_available_bytes / host_memory_total_bytes`, `(host_swap_total_bytes - host_swap_free_bytes) / (host_swap_total_bytes > 0)`, 오른쪽 축에 `host_load1`. 수집기가 `/proc`에서 읽어 올리므로 수집기가 죽으면 선이 끊긴다 | `HostMemoryLow`, `HostSwapHigh` |
| 이 PC가 무엇 때문에 멈췄나 | `increase(host_pressure_stall_seconds_total{…}[5m]) / 5`: 메모리 `full`, 디스크(`io`) `full`, CPU `some`의 1분당 멈춘 초(5분 평균), 오른쪽 축에 `increase(host_oom_kills_total[5m])`. 수집기가 죽으면 선이 끊긴다(§4.2, ADR-049) | `VmalertIterationMissed`, `HostMemoryLow` |
| 시세 저장 디스크 남은 용량, 며칠 더 버티나 | `lake_disk_free_bytes`, `lake_disk_days_left`(2일 아래 빨강, 7일 아래 주황, 축은 365일에서 자름: 디스크가 줄지 않으면 값이 남은 바이트만큼 커져 2일·7일 구간이 보이지 않기 때문, 판단(모델 아님)) | `LakeDiskDaysLeftLow`·`Critical` |
| 시간 파일 마감이 밀린 시간(봉인 지연) | `lake_seal_lag_hours`, 선 2시간 | `LakeSealLag` |
| 이 PC 시계 오차 | `node_clock_offset_ms` | `ClockOffsetHigh` |
| 모니터링 데이터 버린 건수(10분) | `increase(obs_push_dropped_total[10m])` | `MdObsPushDropping` |
| 마지막 데이터 감사 뒤 지난 시간 | `time() - lake_audit_last_run_ts`(최근 3일), 선 36시간 | `LakeAuditStale` |
| 최근 26시간 새 감사 실패 | `LakeAuditFailed`의 식에서 ` > 0`을 뺀 값(G8이 같음을 확인). 0보다 크면 `crypto/audit/venue=<v>/date=<d>.json`을 읽는다 | `LakeAuditFailed` |
| 시계가 뒤로 간 구간 수, 감사에서 찾은 빈 구간(종류별) | `lake_audit_gap_rows`(최근 값). `clock_step`은 §6 | — |
| 지표 저장소·로그 저장소 디스크 남은 용량 | `vm_free_disk_space_bytes`, `vl_free_disk_space_bytes` | — |
| 수집기가 남긴 오류 줄 (5분) | `sum by (venue) (md_collector_error_lines_5m) or 0 * max by (venue) (md_collector_heartbeat_ts)`: 로그 기록 규칙의 값(§9), 오류 줄이 없고 수집기가 살아 있으면 0, 수집기가 아무것도 보내지 않으면 빈 선 | `MdErrorLogs` |
| 지금 울리는 알림 | `ALERTS{alertstate="firing"}` 표. 보냈는지는 Alertmanager가 정한다(§10). `DailyJobFailed`는 여기 없다: 처리기가 Alertmanager에 바로 올리고 vmalert를 거치지 않는다(설명에 적음). 일일 작업의 결과는 D6 | — |
| 매일 도는 작업이 실패했을 때 | 글: 일일 작업 넷의 결과는 D6에서 본다는 것, 실패하면 `[MON P2] DailyJobFailed`가 온다는 것, Alertmanager나 `tg-relay`가 죽었거나 처리기가 지표를 올리지 못했을 때 대신 돌리는 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'` | `DailyJobFailed`(§4, §9) |

수집기는 자기 cgroup의 메모리와 CPU, 이 PC의 메모리·스왑·부하·CPU와 멈춘 시간·강제 종료 수를 `slow_ms`마다 올린다(node_exporter 없음, ADR-047, ADR-049, 결정 U-26). Grafana의 메모리는 없다(§12.2). 일일 작업의 실패는 `DailyJobFailed`가 알리고(ADR-043), 결과·시간·메모리는 D6가 보인다(ADR-045, §12.11).

### 12.6 iPhone에서 보기 (운영 항목 X2)

iPhone에서 Tailscale을 켜고 같은 tailnet에서 `http://<이 PC의 Tailscale 주소>:3000`을 연다. 관리자 계정과 §12.2의 암호로 들어간다. 연결은 Tailscale(WireGuard)이 암호화하므로 Grafana는 HTTP로 둔다(판단(모델 아님)). 이 접속은 아직 확인하지 않았다(X2, 소유자).

### 12.7 고칠 때

- 대시보드는 화면에서 저장되지 않는다(`allowUiUpdates: false`, 시험에서 `Cannot save provisioned dashboard`). 저장소의 JSON을 고치고 다시 설치하면 제공자가 파일을 다시 읽는다.
- 패널 식은 규칙 파일과 같은 지표 목록으로 검사된다(G7). 없는 지표나 라벨, 허용되지 않은 함수를 쓰면 `cargo test --locked -p xtask --test deploy`가 실패한다.
- D3의 감사 실패 패널은 `LakeAuditFailed`의 식을 따라간다. 그 알림을 고치면 패널도 고친다(G8).
- D6의 검증 안 된 파일 패널은 `LakeNotAudited`의 식을 따라간다. 그 알림을 고치면 패널도 고친다(G8).
- 일일 작업을 더하거나 이름을 바꾸면 처리기의 단위 목록(ADR-043), D6의 계보 글과 작업 이름 바꾸기(`renameByRegex`, 값 매핑)를 함께 고친다.
- 저널 이벤트 종류를 더하면 D4의 두 목록 중 하나나 배치 검사의 뺀 목록에 넣는다(G10, §12.9).
- 패널 제목은 소유자가 바로 읽는 말로 쓴다(주제·채널·p99·bp 같은 내부 용어를 넣지 않음). 설명은 세 줄로 맞춘다: **무엇**, **정상**, **이상할 때**. 알림 이름은 설명 끝의 괄호에만 둔다. 범례와 표의 라벨 값은 변환으로 바꿔 보인다(`linear` → 선물(USDT), `inverse` → 선물(코인), `spot` → 현물, `option` → 옵션, `orderbook.50` → 호가, `publicTrade` → 체결, `tickers` → 시세 요약): 시계열은 `renameByRegex`, 표는 값 매핑과 열 이름 바꾸기. 식과 라벨 자체는 바꾸지 않는다(G7·G8이 식을 알림과 맞춘다).
- D2에 종목별 선이나 종목 변수를 넣으면 G11이 실패한다. 종목은 D2에서 `topk(N ≤ 20, …)` 표(순간 질의)로, D5에서는 고른 종목(`symbol=~"$symbol"`)이나 같은 표로 그린다(§12.4, §12.10).

### 12.8 D1 거래: 지금 한도까지 얼마나 남았나

변수: `거래소`(`label_values(oms_up, venue)`). 값은 프로젝터가 저널을 다시 읽어 넣은 것이다(§9 OMS 표): 프로젝터가 죽으면(`ProjectorDown`) 모두 비거나 멈춘다.

| 패널 | 값 | 관련 알림(§9) |
|---|---|---|
| OMS 생존 | `oms_up`(1 = 상태 API가 답함) | `OmsDown` |
| 정지 사유 | 지금 켜진 `oms_holds`의 사유 표(저널의 마지막 상태라 OMS가 꺼져도 남음) | `OmsHoldLatched`, `OmsUnmonitored`, `OmsHoldLasting`, `OmsOperatorHalt`. 해제는 §13.6 |
| 포지션 | `oms_position_qty`(종목별) | — |
| 한도와 거리 | 표: `oms_limit`과 `oms_limit_distance`를 종류(`kind`: `open_orders`, `position_max`, `position_min`, `leverage`, `daily_loss`, `mm_buffer`)·종목마다 나란히. 두 식의 표에는 서로 다른 `__name__` 열이 있어 `merge`만으로는 한 줄로 합쳐지지 않는다(merge는 모든 표에 있는 열이 같은 줄끼리 합침): 그 열과 `Time`을 먼저 뺀다. G8이 두 식과 변환을 고정 | 거리 < 0이면 `OmsLimitPassed`, 한도 절댓값의 10% 안이면 `OmsLimitNear` |
| 손익 | `oms_realized_pnl`, `oms_upnl`(종목별), `oms_account_value` | 오늘 손실 한도는 한도 표의 `daily_loss` |
| 증거금 | `oms_margin_ratio`(종목별), `mm_buffer`까지의 거리 | `OmsLimitPassed` |
| 미체결과 결과 불명 | `oms_open_orders`, `oms_in_doubt_orders`, `oms_parked_fills` | `OmsParkedFills` |
| 워처 | 검사별 경과 초, 확정된 불일치, 킬 중, 키 남은 날 | `WatcherCheckStale`, `WatcherMismatchActive`, `WatcherKillActive`, `WatcherApiKeyExpiring` |
| 프로젝터 | `projector_lag_records`, OMS 하트비트 뒤 경과 초 | `ProjectorLagHigh` |
| 열린 알림 | `ALERTS{alertstate="firing"}` 표 | vmalert가 울리는 것. 침묵·억제된 알림도 나온다: 보냈는지는 Alertmanager가 정한다(§10). Alertmanager는 데이터 소스가 아니다(G4) |

### 12.9 D4 사건 타임라인: 무슨 일이 어떤 순서로 있었나

변수: `거래소` 하나(`label_values(oms_up, venue)`). 사건 패널 둘은 VictoriaLogs에서 프로젝터가 저널 이벤트마다 넣은 줄(§9)을 읽는다:

```
_stream:{service="oms"} venue:="$venue" kind:in(<종류 목록>) | fields _time, seq, event_index, kind, order_id, wire_id, symbol, side, qty, px, phase, reason, unconfirmed | sort by (_time desc) | limit 1000
```

| 패널 | 종류 목록 |
|---|---|
| 주문·체결(19) | `order_accepted`, `request_rejected`, `order_acked`, `order_in_doubt`, `order_recheck`, `absence_noted`, `fill_booked`, `fill_parked`, `fill_unparked`, `external_fill_booked`, `missing_fills_flagged`, `fills_synced`, `cancel_requested`, `cancel_sent`, `cancel_outcome_noted`, `venue_terminal`, `order_closed`, `funding_booked`, `position_adjusted` |
| 정지·킬·불일치(23) | `config_activated`, `booted`, `link_changed`, `mismatch_raised`, `mismatch_acked`, `operator_halted`, `operator_resumed`, `storage_low_changed`, `reducing_entered`, `reducing_cleared`, `venue_setting_noted`, `account_mode_noted`, `venue_position_changed`, `unclassified_execution_noted`, `venue_change_settled`, `margin_report_rejected`, `hold_set`, `hold_cleared`, `kill_loop_ended`, `kill_rearmed`, `strategy_link_lost`, `strategy_link_restored`, `monitor_changed` |
| 뺀 것(9, 배치 검사에만) | `watcher_heartbeat`, `ref_price_updated`, `margin_reported`, `open_orders_swept`, `positions_verified`, `status_noted`, `venue_oid_learned`, `purged`, `day_base_set`: 자주 오거나 주기적이거나, 사람이 움직일 상태가 없는 장부 기록(판단(모델 아님)) |

- 프로젝터를 다시 시작하면 같은 줄이 다시 올 수 있다(적어도 한 번, 설계 §5.4.5). `seq`와 `event_index`가 같은 줄은 한 사건이다. `unconfirmed`가 `true`인 줄은 아직 내구화되지 않은 기록이다.
- 프로젝터 로그: `_stream:{service="oms-projector"} venue:="$venue" level:in(warn, error)`. 워처의 로그는 VictoriaLogs에 없다(`journalctl -u watcher`).
- 알림: `ALERTS{alertstate="firing"}`의 시간 순서(VictoriaMetrics).
- 확인(2026-11-26, 이 PC): loopback의 임시 VictoriaLogs v1.54.0에 프로젝터 모양의 줄을 넣고 두 질의를 돌리자 고른 거래소의 사건만, 같은 `seq` 줄 둘 다, 뺀 종류 없이 나왔다. 임시 Grafana 13.3.2가 D1·D4를 프로비저닝으로 읽었다. 플러그인을 깐 Grafana에서 패널이 그리는 모양은 X1에서 본다. 이때 D1의 한도와 거리 표가 종류·종목마다 한 줄(한도와 거리가 한 줄에)인지도 본다: 값이 든 Grafana에서 그려 본 적이 없다(추론, 측정 안 함).

### 12.10 D5 시세 데이터: 종목의 스프레드와 호가는 어떤가

종목의 시세를 본다. 수집이 건강한지는 D2(§12.4). 규모 규칙(G11, ADR-044): 표는 모든 종목에서 가장 나쁜 20개를 보이고(순간 질의), 선은 고른 종목만 그린다.

변수: `거래소`(D2와 같음), `시장`(`label_values(md_spread_bp{venue=~"$venue"}, market)`), `종목`(`label_values(md_spread_bp{venue=~"$venue", market=~"$market"}, symbol)`, 여럿 고름, **All 없음**, 기본 `BTCUSDT`). All이 없으므로 시계열 패널은 고른 종목만 그린다. 종목이 수백 개여도 한 번에 몇 개만 고른다.

| 패널 | 값 |
|---|---|
| 매수·매도 가격 차이가 큰 종목 20개 | 표: `topk(20, md_spread_bp)`. 1 bp = 0.01%. 멈추거나 교차한 책은 값이 없어 빠진다 |
| 평소보다 가격 차이가 벌어진 종목 20개 | 표: `topk(20, md_spread_bp / (md_spread_bp:median1d > 0))`(시장·거래소 조건은 둘 다에; 중앙값이 0이면 그 종목은 빠진다, 무한대 대신). 1이면 평소, 3이면 평소의 세 배. 중앙값은 기록 규칙(§9), 하루 창은 판단(모델 아님). 첫 줄의 표 넷은 너비가 6씩이다(ADR-046) |
| 주문이 얇은 종목 20개(USDT 환산) | 표: `bottomk(20, md_depth_qty{levels="10"} * on(venue, market, symbol, channel) group_left md_mid_px)`. 기준 코인 수량에 중간 가격을 곱해 호가 통화(USDT)로 바꾸므로 종목끼리 비교된다. 매수·매도가 따로 행. `md_mid_px`가 없는 종목은 빠진다 |
| 주문이 얇은 종목 20개(코인 수량) | 표: `bottomk(20, md_depth_qty{levels="10"})`. 가격이 다른 종목끼리는 비교되지 않는다(BTC 1개와 DOGE 1개) |
| 고른 종목의 매수·매도 가격 차이 | 고른 종목의 `md_spread_bp` |
| 고른 종목의 가격(중간값) | 고른 종목의 `md_mid_px`: (최우선 매수 + 최우선 매도) / 2 |
| 고른 종목 주문 쌓인 양: 가까운 10개 가격대, 가까운 50개 가격대 | 고른 종목의 `md_depth_qty{levels="10"}`, `{levels="50"}`, 매수·매도 따로(범례 `{{symbol}} 매수`, `{{symbol}} 매도`) |

- 호가 깊이가 무엇인가: 수집기는 종목마다 호가 스트림 하나(`orderbook.50`, 50단)를 받는다. `md_depth_qty`는 그 책에서 가장 좋은 10단, 그리고 50단(책 전체) 안의 수량 합이다(`crates/md-collector/src/telemetry.rs`). 10단 책을 따로 받는 것이 아니다. 단위는 거래소 수량: linear·spot은 기준 코인(BTCUSDT의 BTC). inverse 시장은 수량 단위가 달라 호가 통화 곱이 맞지 않는다(설치된 수집기는 linear만).
- 지표의 계열 수(판단(모델 아님), 측정 안 함): 종목 하나에 linear 채널 셋(`orderbook.50`, `publicTrade`, `tickers`)이면 `md_spread_bp` 1, `md_mid_px` 1, `md_depth_qty` 4, `md_recv_lag_ms` 6(채널마다 분위수 2), `md_gaps_total` 1, `md_reconnects_total` 3, `md_last_msg_age_s` 3, 합 19. 종목 300개면 약 5,700 계열이다. 2026-12-03 이 PC(종목 둘): 시세 지표 47 계열. 화면은 표 20행과 고른 종목의 선만 그리므로 화면의 크기는 종목 수와 함께 늘지 않는다. 저장되는 계열은 는다.
- 확인(2026-12-03, 이 PC의 VictoriaMetrics, 읽기 전용): D2·D5의 식과 변수가 모두 순간·범위 질의에서 `success`, 호가 통화 깊이 표가 매수·매도 4행을 돌려줌. Grafana에서 그려 본 것은 X1에서다.

### 12.11 D6 하루 데이터 파이프라인: 어제 데이터가 다 저장되고 검증됐나

시세 하루치가 수집 → 시간 봉인 → 날짜 봉인 → 정리본(L1) → 감사까지 갔는지, 일일 작업이 성공했는지, 메모리와 시간이 얼마나 들었는지, 하루 데이터가 얼마나 됐는지(ADR-045), 날짜마다의 내용이 보통의 날과 같은지 본다(ADR-046). 매일 볼 때 이 화면을 먼저 연다(§4). 시스템 자원과 서비스 생존은 D3(§12.5).

변수: `거래소`(D2와 같음). 일일 작업 패널의 선택자는 `venue=~"$venue|"`다: 빈 대안이 거래소 라벨이 없는 `oms-export`를 어느 거래소를 골라도 남긴다. 기본 시간 범위는 7일.

| 행 | 패널 | 값 | 관련 알림(§9) |
|---|---|---|---|
| 흐름 (계보) | 어제 데이터가 검증까지 가는 길 | 글: 단계(수집 `md-collector@` → 시간 봉인 `md-lake-seal@` 매시 5분 → 날짜 봉인(같은 단위, 보통 09:05 KST = 00:05 UTC) → 정리본 `md-archiver@` 10:10 KST → 감사 `crypto-lake-audit@` 11:30 KST, 따로 `oms-export` 12:30 KST)마다 단위, 시각, `/mnt/nvme/lake/crypto/` 아래 결과 경로(`l0/_open/…`, `l0/venue=…`, `l0/_seal/…`, `l0/_manifest/…`, `l1/<표>/…`, `l0/_verify/…`, `audit/…`, `trading/…`), 보는 패널 | — |
| 흐름 (계보) | 어제 데이터 완료 | `(time() - <L1 날짜> < bool 86400) * (<마지막 감사> > bool <L1 날짜>)`, `<L1 날짜>` = `max by (venue) (last_over_time(lake_l1_built_through_ts{venue=~"$venue"}[3d]))`, `<마지막 감사>` = 같은 꼴의 `lake_audit_last_run_ts`. 1 "완료"(초록): L1이 어제까지 있고 마지막 감사가 오늘 00:00 UTC 뒤에 끝남. L1이 만들어진 시각과는 비교하지 않으므로, 감사가 L1보다 먼저 돌고 그 뒤 L1을 다시 만든 날은 "완료"여도 어제 L1이 감사되지 않았다(그날 감사의 `not_audited`, `LakeNotAudited`). 0 "아직"(주황): 11:30 KST 감사 전에는 정상. 나이 항은 `LakeDailyIncomplete`의 것(G8) | `LakeDailyIncomplete`(L1 쪽), `LakeAuditStale`·`LakeAuditFailed`(감사 쪽) |
| 흐름 (계보) | 수집기 마지막 신호, 파일 마감이 밀린 시간, L1이 만들어진 마지막 날짜, 마지막 감사 뒤 | 단계마다 나이: `time() - max by (venue) (md_collector_heartbeat_ts)`(60초 빨강), `max by (venue) (lake_seal_lag_hours)`(2시간 빨강), `<L1 날짜> * 1000 - 1`을 날짜로(단위 `time:YYYY-MM-DD`; 값은 다음 날 00:00이라 1 ms를 뺌), `time() - <마지막 감사>`(26시간 주황, 36시간 빨강) | `MdCollectorDown`, `LakeSealLag`, `LakeDailyIncomplete`, `LakeAuditStale` |
| 하루 작업 | 일일 작업마다 마지막 결과 | 표, 작업·거래소마다 한 줄, 각 값은 `last_over_time(…[30d])`(30일 안의 마지막 실행): 마지막 결과(`daily_job_last_ok`, 성공 초록·실패 빨강), 마지막 성공 뒤(`time() - daily_job_last_success_ts`, 26시간 넘으면 빨강, 판단(모델 아님)), 걸린 시간(`daily_job_duration_seconds`), 메모리 최대치(`daily_job_memory_peak_bytes`), 상한(`daily_job_memory_max_bytes`), 최대치/상한(80% 주황, 100% 빨강, 판단(모델 아님)), CPU 시간(`daily_job_cpu_seconds`). 순간 질의 일곱을 `merge`로 합침 | `DailyJobFailed`(Alertmanager 직접) |
| 하루 작업 | 메모리 최대치가 상한에 얼마나 가까웠나 (작업별) | `last_over_time(peak[26h]) / last_over_time(max[26h])`, 실행마다 한 점, 80% 점선(판단(모델 아님)) | 없음(상한에 걸려 끝나면 `DailyJobFailed`) |
| 하루 작업 | 작업에 걸린 시간 (작업별) | `last_over_time(daily_job_duration_seconds[26h])` | 없음 |
| 하루치 양 | 하루치 원본 데이터 양 (UTC 날짜별) | `max by (venue) (increase(lake_l0_bytes_total{venue=~"$venue"}[1d] offset -1d))`, 간격 1일의 막대. 막대는 UTC 날짜가 시작하는 시각(KST 09:00)에 그 날짜(그 시각부터 24시간)의 양으로 서고, 오늘 막대는 지금까지의 양이다. 값은 수집기가 L0에 쓴 zstd 압축 전 바이트(디스크 크기가 아님). 수집기가 다시 시작해 카운터가 0부터 다시 세어져도 `increase`가 이어 붙인다 | 없음 |
| 감사 | 아직 검증 안 된 파일 수 | `max by (venue) (last_over_time(lake_audit_not_audited_files{venue=~"$venue"}[3d]))`: `LakeNotAudited`의 식에서 ` > 0`을 빼고 거래소 변수를 둔 값(G8이 같음을 확인) | `LakeNotAudited`(P3) |
| 감사 | L0 쓰기 오류 | `max by (venue) (lake_l0_write_errors_total{venue=~"$venue"})`(누적)와 `max by (venue) (increase(lake_l0_write_errors_total{venue=~"$venue"}[10m]))`(최근 10분): `LakeL0WriteError`의 두 항 | `LakeL0WriteError`(P1) |
| 내용 (날짜별) | L1 표마다 행 수 (UTC 날짜별)와 7일 중앙값 | 막대 `max by (venue, table) (last_over_time(lake_l1_rows{venue=~"$venue"}[1d] offset -1d))`(간격 1일: 날짜가 시작하는 시각에 그 날짜의 값), 점선 `max by (venue, table) (quantile_over_time(0.5, lake_l1_rows{venue=~"$venue"}[7d]))`(그 막대의 앞 7일), 로그 축(행이 0인 날은 막대 없음) | 없음 |
| 내용 (날짜별) | 행 수가 7일 중앙값의 몇 배인가 (표별, 빈 구간 표 빼고) | 위 막대 / (위 점선 > 0), 두 선택자 모두 `table!="gap"`, 150% 선. 중앙값이 0이면 막대 없음. gap 표를 빼는 까닭: 보통 0~수십 행이라 중앙값이 0이나 한 자리 수이고, 끊김 한 번이 연결의 (종목 × 채널)만큼 행을 만들어 비율이 몇 배씩 뛴다(2026-12-05: 34행 ÷ 중앙값 3 = 11.3배, 중앙값은 12-03·12-04 이틀). 끊김은 아래 "연결 끊김 횟수" | 없음 |
| 내용 (날짜별) | 날짜마다 L0 크기 (데이터 종류별) | `lake_l0_date_bytes`를 채널별로 쌓음(디스크 바이트, zstd 뒤; 세션 파일은 `_session`) | 없음 |
| 내용 (날짜별) | 중복으로 뺀 체결 행 (날짜별) | `lake_l1_dup_rows`(표별, `trade`만 0이 아님)와 `lake_l1_unattributed_trade_drops`(짝 없이 뺀 행) | 없음 |
| 내용 (날짜별) | 빈 구간 기록 (종류별, 날짜별) | `lake_l1_gap_rows`를 종류별로 쌓음, `parse_error`는 빨강: 갑자기 생기면 거래소가 메시지 형식을 바꿨다(그 메시지는 L1에 없음, 파서를 고친 뒤 `--rebuild`); `parse_error`는 아래 패널에 따로도 있음 | 없음 |
| 내용 (날짜별) | 호가가 뒤집힌 상태 (날짜별) | `lake_l1_crossed_book_rows`: 책에 적용한 뒤 최우선 매수 ≥ 최우선 매도인 호가 행 수 | 없음 |
| 내용 (날짜별) | 하루 가격 폭이 큰 종목 20개 (최근 날짜) | 표, 순간 질의 셋을 `merge`: `topk(20, max by (venue, market, symbol) (last_over_time(lake_l1_trade_px_range_bp{venue=~"$venue"}[2d])))`(폭, bp), 같은 20개의 폭 / 앞 7일 중앙값(`quantile_over_time(0.5, …[7d] offset 1d)`, 0보다 큰 것만), 같은 20개의 체결 수(`lake_l1_trades`). 규모 규칙(G11)에 따라 표만 종목별 | 없음 |
| 내용 (날짜별) | 연결 끊김 횟수 (UTC 날짜별) | `max by (venue, market) (increase(md_reconnects_total{venue=~"$venue"}[1d] offset -1d))`, 간격 1일의 막대(위 "하루치 원본 데이터 양"과 같은 자리). `md_reconnects_total`은 수집기가 활성 연결이 끊길 때 그 연결의 주제(종목 × 채널)마다 하나씩 센다(R8): 00:00 UTC 연결 교체(`SwitchDone`)와 수집기를 멈춘 것은 세지 않는다. 주제 중 최대라서 시장의 연결이 하나면 끊긴 횟수 그대로, 여럿이면 가장 많이 끊긴 연결의 횟수(아래쪽 값)다. 수집기가 바로 올리는 지표라 아카이버를 기다리지 않는다 | 없음(D2의 `MdReconnectsHigh`는 10분 동안 모든 주제의 끊김 합이 10을 넘을 때: 지금은 연결 하나에 주제 6개라 두 번) |
| 내용 (날짜별) | 읽지 못한 메시지 (형식 바뀜 의심, 날짜별) | `max by (venue) (last_over_time(lake_l1_gap_rows{venue=~"$venue",kind="parse_error"}[1d] offset -1d))`, 빨강. 위 "빈 구간 기록"의 `parse_error`만. 거래소가 필드를 더하기만 한 변경은 읽는 데 문제가 없어 0으로 남는다: 읽지 못하게 된 형식 바뀜만 잡는다 | 없음 |

- 작업 값은 처리기(`daily-job-alert`)가 작업이 끝날 때마다 `systemctl show`에서 읽어 올린다(§4, ADR-045). 처리기를 설치하기 전이나 그 작업이 한 번도 끝나지 않았으면 표에 그 줄이 없다. 처리기가 지표를 올리지 못하면(VictoriaMetrics가 죽음) 그 실행이 빠지고 처리기가 실패로 남는다(§4).
- 걸린 시간에는 일일 작업 잠금을 기다린 시간이 들어간다(아카이버·감사·내보내기의 `flock`). 실행 중의 메모리는 없다: 값은 끝날 때의 최대치다.
- 값 하나가 이번 실행에서 빠지면(systemd가 `[not set]`을 줌) 표는 30일 안의 앞 실행 값을 보인다. 결과(성공/실패)는 늘 이번 실행의 것이다.
- 내용 행의 값은 아카이버가 날짜를 확정할 때 그 날짜 끝 시각(날짜 + 1일 − 1 ms)으로 올린다(§4, ADR-046). 막대는 `offset -1d`로 그 날짜가 시작하는 시각에 서고(위 "하루치 원본 데이터 양"과 같음), 그래서 점선(앞 7일 중앙값)은 offset 없이 `[7d]`다. 순간 질의인 가격 폭 표만 `[7d] offset 1d`다(지금은 최근 날짜 + 1일 남짓). 7일 중앙값과 50%·150%는 판단(모델 아님)이고 규칙이 아니다. 알림은 `LakeDailyIncomplete` 하나다. `--rebuild`로 다시 보낸 날짜는 저장소에 표본이 하나 더 남아 다음 7일 중앙값에 두 번 들어간다(A-29, U-25).
- 확인(2026-12-06, 이 PC): 운영 VictoriaMetrics(읽기 전용)에서 "연결 끊김 횟수"의 식이 UTC 날짜 2026-12-03·04·05에 0·1·4를 돌려줌(L1 gap 표의 reconnect: 0·1·5번, 차이 1번은 12-05 15:29 UTC 설치 때 수집기를 멈춘 것).
- 확인(2026-12-05, 이 PC, ADR-046): 운영 VictoriaMetrics(읽기 전용)에서 D2·D5·D6의 새 식이 순간·범위 질의 모두 `success`, 수집기·봉인·감사 통계와 메시지 크기는 값이 있음(아카이버 지표와 기록 규칙은 설치 전이라 없음). 임시 VictoriaMetrics v1.157.0에 빌드한 아카이버를 골든 레이크 사본으로 돌려 내용 행이 날짜마다 막대(그 날짜가 시작하는 시각), 앞 7일 중앙값, "완료" 1, 마지막 날짜 2026-01-05를 돌려줌을 봤다.
- 확인(2026-12-05, 이 PC): 운영 VictoriaMetrics(읽기 전용)에서 D6와 D3의 새 식이 순간·범위 질의 모두 `success`, 하루치 양은 날짜마다 막대(2026-12-03 8.1 GB, zstd 전), 검증 안 된 파일 18, 쓰기 오류 0. 일일 작업 지표는 처리기 설치 전이라 운영 저장소에 없다: 임시 VictoriaMetrics에 처리기를 네 작업 단위로 돌려 표의 식이 작업마다 한 줄(내보내기 포함, 아카이버 최대치/상한 100%)을 돌려줌을 봤다. Grafana에서 그려 본 것은 X1에서다.

### 12.12 D7 레이크 DAG: 어느 작업이 멈췄나

작업과 순서는 `crates/lake-dag`에서 만든다(ADR-051). 봉인·아카이버·감사가 실행 끝에 작업마다 `lake_task_state`(0 OK, 1 SKIPPED, 3 FAIL), 끝난 시각, 걸린 시간, 양을 올리고, 규칙 그룹 `lake-dag`가 상태(`lake_task_status`, `lake_job_status`)를 정한다. 수집기의 두 작업은 이미 있는 게이지로 판정하고, `reference_ingest`는 아카이버가 만든 가장 새 날짜에 기준 데이터가 있는지만 본다(지금 멈춘 것은 다음 날 보인다).

빨간 상자를 먼저 본다: `journalctl -u <그 프로그램의 단위>`. 프로그램 이름 옆이 FAIL인데 빨간 작업이 없으면 작업 밖에서 멈춘 것이다(메모리 상한, 잠금, 시작 전 거절). 회색 SKIPPED는 그 때문에 못 끝낸 작업이다. `hour_seal`이 실패 기록 없이 FAIL이면 두 시간 넘게 봉인하지 못한 것이다(잡혀 있는 파일은 봉인 출력의 `waiting_on`). 날짜 봉인을 손으로 고칠 때는 `md-lake seal-days`에도 `--vm 127.0.0.1:8428`을 준다: 주지 않으면 다음 날짜 봉인까지 앞 결과가 남는다. 아래 표는 날짜(UTC)마다 가장 나쁜 결과이고 빈칸은 실행이 없었다는 뜻이다.

설치 순서: `md-lake`, `md-archiver`, 감사 스크립트, 봉인 단위, 규칙, 화면. 새 실행 파일 없이 봉인 단위부터 바꾸면 안 된다: 옛 `md-lake`는 `--vm`을 모른 채 무시하므로 봉인은 되지만 결과가 없어 D7이 FAIL로 보인다. 감사 스크립트를 먼저 바꾸면 `md-lake task`가 없어 결과를 남기지 못했다는 줄만 남고 감사는 그대로 돈다. 설치 뒤 작업이 한 번 돌 때까지 그 상자는 FAIL이다(결과가 없음): 아카이버와 감사는 다음 날 아침에 채워진다.

## 13. OMS·워처·프로젝터·내보내기 (ADR-036)

단위 파일만 있고 설치·활성화한 적이 없다. 배치 검사(U20~U24, §7)와 단위 사본의 `systemd-analyze verify`로만 확인했다. 왜 이렇게 정했는지는 ADR-036이다.

| 단위 | 사용자 | 부팅 때 | 다시 시작 |
|---|---|---|---|
| `oms-node.service` | `hloms` | 시작하지 않음(`[Install]` 없음) | 안 함(`Restart=no`): 충돌, 치명 종료, 워처 킬 뒤에도 사람이 띄운다 |
| `watcher.service` | `hloms`(OMS와 같은 uid: `admin.sock`·`monitor.sock`이 다른 uid를 받지 않는다) | 시작(`systemctl enable watcher`) | 실패 시 5초 뒤, 종료 코드 2(시작 거부)는 안 함 |
| `oms-projector.service` | `hlobs`, 보조 그룹 `hloms`(저널을 읽음) | 시작 | 실패 시 10초 뒤 |
| `oms-export.service` + `.timer` | root(일일 작업 잠금) | 타이머만 활성화 | 타이머(매일 03:30 UTC) |

네 단위 모두 저널 파일 시스템이 마운트돼 있지 않으면 시작하지 않고 실패한다(`AssertPathIsMountPoint=/mnt/nvme/hl-oms-journal`). 마운트가 없으면 그 경로는 레이크 쪽의 평범한 디렉터리이고, 거기서 뜬 OMS는 진짜 저널 옆에 빈 새 저널(킬 래치 없음)을 시작하기 때문이다.


### 13.1 사용자, 권한, 설치

1. 시스템 사용자·그룹 `hloms`를 만든다(로그인 없음). `hlobs`는 §8의 것 그대로이고, 프로젝터 단위가 `SupplementaryGroups=hloms`로 그룹을 얻는다.
2. 저널 파일 시스템을 붙이고(§2, X10) 데이터 디렉터리 `/mnt/nvme/hl-oms-journal/data`를 `hloms:hloms` 0750으로 만든다. 예전 실행의 저널 파일은 0600일 수 있다: 프로젝터를 처음 띄우기 전에 `chgrp -R hloms /mnt/nvme/hl-oms-journal/data`와 `chmod -R g+rX,o-rwx /mnt/nvme/hl-oms-journal/data`. 그 뒤의 새 파일은 OMS의 `UMask=0027`로 그룹이 읽는다.
3. 레이크의 `/mnt/nvme/lake/crypto/trading`을 내보내기의 첫 실행 전에 만든다(`ReadWritePaths=`에 없는 경로가 있으면 단위가 시작 단계에서 실패한다).
4. 실행 파일 `/usr/local/bin/{oms-node,watcher,oms-projector,oms-export,omsctl}`.
5. `/etc/hl-oms`(판단(모델 아님)):

   | 경로 | 소유자 | 모드 |
   |---|---|---|
   | `/etc/hl-oms/` | `root:hloms` | 0750(프로젝터는 보조 그룹으로 들어감) |
   | `oms-node.toml`, `watcher.toml`, `oms-projector.toml`, `oms-export.toml` | `root:hloms` | 0640 |
   | `oms-bybit.toml`, `watcher-bybit.toml`, `telegram.json`, `watcher-telegram.json` | `hloms:hloms` | 0600(실행 파일이 그 밖의 모드를 거부) |

6. 설치(저장소의 `deploy/observability`에서):

   ```sh
   install -D -m 0644 systemd/oms-node.service      /etc/systemd/system/oms-node.service
   install -D -m 0644 systemd/watcher.service       /etc/systemd/system/watcher.service
   install -D -m 0644 systemd/oms-projector.service /etc/systemd/system/oms-projector.service
   install -D -m 0644 systemd/oms-export.service    /etc/systemd/system/oms-export.service
   install -D -m 0644 systemd/oms-export.timer      /etc/systemd/system/oms-export.timer
   install -D -m 0644 polkit/50-hl-oms-watcher-stop.rules /etc/polkit-1/rules.d/50-hl-oms-watcher-stop.rules
   ```

   polkit 규칙은 `org.freedesktop.systemd1.manage-units`에서 사용자 `hloms`, 단위 `oms-node.service`, 동작 `stop`일 때만 허락한다. 시작, 재시작, kill, 다른 단위는 polkit의 기본(관리자가 아니면 거절)으로 남는다. systemd가 이 검사에 `unit`과 `verb`를 넘긴다는 것은 가정이다(A-22, §13.6에서 확인).
7. `trading.slice`(§3)는 수집기 512M, OMS 256M, 워처 50M의 합 818M을 예약한다. 단위를 더하면 슬라이스도 고친다(U4).

### 13.2 설정 파일에 들어갈 값

설정 파일은 계정(하위 계정 UID, 기호)에 따라 달라 저장소에 없다. 단위와 맞아야 하는 값만 적는다. 이 값은 아무것도 검사하지 않는다: 설치할 때 이 표와 대조한다.

| 파일 | 키 | 값 | 왜 |
|---|---|---|---|
| 넷 모두 | `data_dir` | `/mnt/nvme/hl-oms-journal/data` | 단위가 쓰기(OMS)나 읽기를 허락한 곳 |
| `oms-node.toml`, `watcher.toml` | `[kill] marker` | `/var/lib/hl-oms/kill.marker` | 두 단위의 `StateDirectory=hl-oms`. 같은 파일이어야 한다(다르면 워처가 시작을 거부) |
| `watcher.toml` | `[kill] oms_unit`, `systemd` | `oms-node.service`, `system` | polkit 규칙이 허락하는 단위 하나 |
| `watcher.toml` | `[kill] stop_wait_ms` | 10000(기본값) | `TimeoutStopSec=60`과 다르다: 워처는 10초 뒤 `OMS 정지 미확인`을 알리고 일괄 취소로 넘어가고, systemd는 늦어도 60초에 OMS를 SIGKILL로 끝낸다(§13.6) |
| 프로젝터·워처·내보내기 | `status_url` | `http://127.0.0.1:<OMS [http] listen의 포트>/api/status` | 셋이 같은 OMS를 본다 |
| `oms-projector.toml` | `cursor_file` | `/var/lib/oms-projector/projector.cursor` | `StateDirectory=oms-projector`. `/var/lib/hl-oms`는 `hloms`의 0700이라 `hlobs`가 쓰지 못한다 |
| 프로젝터·워처 | `[telemetry] vm_url`(프로젝터는 `vl_url`도) | `http://127.0.0.1:8428`, `http://127.0.0.1:9428` | §3의 저장소 |
| `oms-projector.toml` | `poll_ms` | ≤ 10000(기본 1000) | OMS 생존 규칙의 30초 창에 표본이 셋 이상(판단(모델 아님)). 코드에는 상한이 없다 |
| `oms-projector.toml` | `disk_every_ms` | ≤ 60000(기본 10000) | 5분 창의 저널 디스크 계열 규칙이 깜박이지 않게(판단(모델 아님)). 코드에는 상한이 없다 |
| `watcher.toml` | `[intervals] export_ms` | ≤ 20000(기본 1000) | 워처 생존 규칙의 1분 창에 표본이 셋 이상(판단(모델 아님)). 코드는 60000까지 받는다 |
| `watcher.toml` | `[intervals] w3_ms`, `w4_ms` | ≤ 15000(기본 2000, 5000) | `WatcherCheckStale`(30초 넘음, 1분)이 라운드 둘을 놓친 뒤에만 울리게(판단(모델 아님)). 코드는 `w3_ms` 30000, `w4_ms` 60000까지 받고, 60000이면 매 분 절반은 30초를 넘어 한 번만 놓쳐도 울린다 |
| `oms-node.toml` | `[api] socket`, `admin_socket`, `monitor_socket` | 기본값(데이터 디렉터리 아래 상대 경로) | 단위가 OMS에게 쓰기를 허락한 곳은 데이터 디렉터리와 `/var/lib/hl-oms`뿐이다. 다른 곳이면 시작이 종료 코드 3으로 실패한다 |

### 13.3 시작 순서

1. `findmnt /mnt/nvme/hl-oms-journal`: 저널 파일 시스템이 붙어 있다.
2. `systemctl start oms-node`.
3. OMS의 상태 API가 답하는지 본다: `curl -s http://127.0.0.1:<OMS [http] listen의 포트>/api/status`.
4. `systemctl start watcher`(부팅 뒤에는 이미 떠 있다, §13.4). OMS가 답한 뒤 2분 안에 워처의 첫 하트비트가 없으면 `OmsUnmonitored`(P1)가 온다. 정상 시작에서 `unmonitored`는 몇 초만 켜진다.
5. 프로젝터는 언제든 띄워도 된다(부팅 때 뜬다). OMS보다 먼저 뜨면 `oms_up` = 0을 넣는다: `OmsDown`이 온다.

### 13.4 재부팅 뒤

1. 첫 단계: `findmnt /mnt/nvme/hl-oms-journal`과 `systemctl is-active watcher`. 저널이 마운트되지 않았으면 워처는 뜨지 않았고(마운트 확인) 킬도 일괄 취소도 없었다. 저널을 마운트하고 워처를 띄운 뒤, 워처의 킬이 끝날 때까지 Bybit의 열린 주문을 손으로 확인한다.
2. 마운트돼 있으면 워처가 먼저 떠 꺼진 OMS를 킬한다: 킬 마커를 쓰고, 자기 키로 걸린 주문을 일괄 취소한다. OMS는 다음 시작에 래치된 채 뜬다.
3. 사람이 OMS를 띄울 때까지 `OmsDown`(P1)이 30분마다 되풀이되는 것이 정상이다. 워처의 정지 빚(`watcher_kill_halt_owed` = 1)도 남는다: OMS가 이 워처 프로세스에서 답한 적이 없어 마커 경로를 확인하지 못했기 때문이다(ADR-036).
4. `systemctl start oms-node`(§13.3의 2~3). 워처가 OMS의 첫 답에 `watcher_kill`을 보내고 `늦은 정지: OMS가 다시 답해 watcher_kill로 래치함`을 알린다. 그때 정지 빚이 끝난다. `늦은 정지 실패`가 오면 해제하지 말고 런북 7.18을 따른다.
5. 그 줄을 본 뒤에만 `sudo -u hloms omsctl --socket /mnt/nvme/hl-oms-journal/data/admin.sock clear-hold --reason kill --note …`(§13.6). `admin.sock`은 `hloms`의 uid만 받는다.

### 13.5 계획된 정지

1. `systemctl stop watcher`(워처를 먼저: 돌고 있는 워처에게 OMS의 정지는 W5 킬이다).
2. `sudo -u hloms omsctl --socket /mnt/nvme/hl-oms-journal/data/admin.sock halt --note …`, 같은 소켓으로 `cancel-all --note …`, `status`에서 열린 주문이 0이 될 때까지 본다(런북 5장).
3. `systemctl stop oms-node`.

멈춘 동안 `OmsDown`(P1)이 오는 것이 정상이다. 미리 `amtool silence add alertname=OmsDown venue=bybit --duration=<정지 시간> --comment=planned-stop`으로 막을 수 있다. 저널의 마지막 상태에 남은 `unmonitored` 같은 지나가는 보류는 30초 동안 `oms_up`이 모두 0이면(`OmsDown`이 울리는 동안) 알리지 않는다(§9). 래치된 보류와 운영자 중지(`OmsOperatorHalt`, P3)는 계속 보인다.

### 13.6 킬 뒤 다시 띄우기와 해제, 설치 확인

OMS 단위는 스스로 돌아오지 않는다. 다시 띄우는 것은 늘 사람이다(`systemctl start oms-node`, 관리자 권한). `admin.sock`은 `hloms`의 uid만 받으므로 운영 명령은 `sudo -u hloms omsctl --socket /mnt/nvme/hl-oms-journal/data/admin.sock …`이다. 보류마다의 해제(TN 표 7-7, 런북 7.2, 7.11~7.18):

| 사유 | 해제 |
|---|---|
| `kill_latched`, 워처 킬 | 사람이 `systemctl start oms-node` → 워처의 킬이 `정리 완료`로 끝났고 `watcher_kill_active` = 0인지 본 뒤(런북 7.18) `clear-hold --reason kill --note …`(마커는 OMS가 지운다) |
| `watcher_mismatch` | `clear-hold --reason watcher_mismatch --note …`(런북 7.13) |
| `venue_change` | `ack` 뒤 `clear-hold --reason venue_change --note …`(런북 7.14) |
| `unmonitored`, `strategy_link` | 자동(워처의 하트비트, 전략의 연결이 돌아오면) |
| `reducing` | `clear-reduce`(런북 7.8) |
| `mismatch` | 불일치마다 원인을 확인하고 `ack --id N`. 확인하지 않은 불일치가 없으면 풀린다(런북 7.2) |
| `storage_low` | 해제 명령이 없다. 저널 파일 시스템(`/mnt/nvme/hl-oms-journal`)에 공간을 만든다(저널 파일은 지우지 않는다). 다음 측정(5초)에 스스로 풀린다(런북 7.11) |
| 운영자 중지 | `resume` |
| 워처 알림 `OMS 정지 미확인` | 60초 기다린 뒤 `systemctl is-active oms-node`: `inactive`·`failed`면 멈췄다(그다음 킬처럼 해제). `active`·`deactivating`이면 관리자 권한으로 `systemctl kill -s SIGKILL oms-node` |

설치 확인(X1, A-22). OMS를 처음 띄우기 전, 단위가 inactive일 때 한다: inactive 단위의 `stop`도 polkit에 묻고, 돌고 있는 OMS를 멈추면 돌고 있는 워처에게는 W5 킬이 된다.

1. `pkaction --version`이 0.106 이상이다(JavaScript 규칙은 그 뒤 판만 읽는다).
2. `sudo -u hloms systemctl --no-ask-password stop oms-node.service`는 된다.
3. `sudo -u hloms systemctl --no-ask-password stop grafana.service`와 `sudo -u hloms systemctl --no-ask-password start oms-node.service`는 거절된다.

2가 거절되면 규칙이 맞지 않는 것이다(A-22가 틀림): 워처의 K3가 늘 실패하고 알림이 `OMS 정지 실패`라고 말한다. 3이 되면 규칙이 너무 넓다. 둘 다 워처를 켜기 전에 고친다.

### 13.7 내보내기 타이머

- 매일 03:30 UTC(감사의 02:30 뒤, 판단(모델 아님)), 일일 작업 잠금 아래(아카이버·감사와 함께 돌지 않는다), 최대 6시간, `MemoryMax=4G`, 슬라이스 밖.
- 종료 코드 3은 OMS가 답하지 않은 날이다(아무것도 쓰지 않음). 단위는 실패로 남고 `DailyJobFailed`(P2)가 온다(OMS가 꺼져 있으면 `OmsDown`과 함께, §9). OMS는 부팅 때 뜨지 않으므로, 03:30을 놓친 재부팅마다 `Persistent=true`로 부팅 때 돌아 실패가 하나 남는다. 다음 성공한 실행이 밀린 날짜를 모두 쓰고 알림을 푼다.
- 종료 코드 1(레이크 쓰기·스키마 오류)은 OMS가 살아 있을 때 나고 지표가 없다. 단위의 실패가 `DailyJobFailed`(P2)를 보낸다(§4). 문자가 없거나(Alertmanager가 죽음) 늦을 때(`tg-relay`가 죽음, §4)는 D3의 명령 `systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*'`(§12.5)가 그것을 보여 준다. 저널은 남으므로 고친 뒤 다음 실행이 밀린 날짜를 쓴다.
- 저널이 마운트되지 않아 `AssertPathIsMountPoint=`가 실패한 날은 내보내기가 시작되지 않고 `DailyJobFailed`도 없다: systemd는 단언 실패에 `OnFailure=`를 시작하지 않고 단위를 `failed`로 두지 않는다(리뷰 1의 systemd `job.c` 읽기, 이 PC에서 돌려 보지 않음). 그래서 `list-units --failed`에도 없다. 그날은 OMS와 워처도 뜨지 않으므로 `OmsDown`·`WatcherDown`(P1)이 보인다(§13 첫머리). `RequiresMountsFor=`의 마운트 자체가 실패하면 의존 실패로 처리기가 시작되고 문자는 "작업이 돌지 못함"이라 적는다(§4).
- 잠금 파일 `/run/lock/hl-oms-daily.lock`은 부팅마다 없어진다. 단위가 `ProtectSystem=strict`라서 `/run/lock`을 쓰기 허락에 넣었다: 없으면 부팅 뒤 첫 일일 작업이 내보내기일 때 flock이 종료 코드 73으로 실패한다(이 PC에서 bwrap으로 재현).
