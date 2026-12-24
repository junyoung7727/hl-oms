# L1 아카이버 운영 (md-archiver)

주인: 준영
검토일: 2026-12-05

`md-archiver`는 일별 봉인이 끝난 L0 날짜에서 L1 Parquet 표(`book_msg`, `trade`, `ticker`, `gap`, `instrument`)를 만든다. 계약은 quant-data-platform `docs/crypto/lake-contract.md` §3, 설계는 `.scratch/md-archiver/spec.md`(U7, 검토 R1–R11), 계약에 없는 곳의 결정은 [ADR-020](../adr/ADR-020-md-archiver-input-rules.md)이다.

이 저장소는 서비스를 설치하거나 켜지 않는다. `deploy/observability/systemd/md-archiver@.service`와 `.timer`는 틀이다([observability.md](observability.md) §4). 단위는 매일 01:10 UTC에 `--threads 1 --vm 127.0.0.1:8428`로 돌고(네트워크는 루프백뿐), `MemoryMax=4G`(5절: 2026-12-03 실데이터의 최대 RSS 1.77 GB, 대부분이 체결 ID 표), 시작 제한 6시간이며, 일일 작업 잠금(`/usr/bin/flock /run/lock/hl-oms-daily.lock`) 아래서 다른 일일 작업과 한 번에 하나만 돈다.

## 1. 명령

```text
md-archiver run --lake DIR --venue V [--small-channels publicTrade,tickers]
    [--rebuild YYYY-MM-DD..YYYY-MM-DD] [--retain-l1-days N]
    [--disk-floor-bytes B] [--threads N] [--now-ns N]
    [--vm 127.0.0.1:<port>]
md-archiver version     # 빌드 번호(커밋 수)와 parser_ver
```

| 인자 | 기본값 | 뜻 |
|---|---|---|
| `--small-channels` | `publicTrade,tickers` | 날짜마다 `day.parquet` 하나로 쓰는 채널. 나머지(`orderbook.*`)는 `hour=HH.parquet` |
| `--rebuild FROM..TO` | 없음 | 그 범위의 L0가 있는 날짜를, L1이 있어도 다시 만든다(`parser_ver`를 올린 뒤). 범위에 L0가 하나도 없으면 거절 |
| `--retain-l1-days N` | 없음(영구 보관) | 오늘(UTC) − N일보다 오래된 날짜의 `book_msg`·`trade`·`ticker`를 지운다(5절) |
| `--disk-floor-bytes` | 20,000,000,000 | 디스크 하한(설계 9.4). 날짜를 시작하기 전 여유 ≥ 하한 + 그 날짜의 L0 바이트, 새 파일마다 여유 ≥ 하한 |
| `--threads` | 4 | 동시에 재생하는 토픽 수. 결과 바이트는 같다(시험 `threads_do_not_change_the_bytes`, `streamed_hours_give_the_bytes_of_the_whole_day_build`). 메모리는 토픽 재생 하나의 몫(5절) × 이 수. 1보다 크면 같은 채널의 뒤 토픽이 앞 토픽을 기다릴 수 있다(ADR-048) |
| `--now-ns` | 벽시계 | 보존 정리의 "오늘"과 실행 끝 지표의 시각. 미래 값은 거절(`MD_ARCHIVER_TEST_ALLOW_FUTURE_NOW=1`은 시험 전용) |
| `--vm` | 없음(보내지 않음) | 내용 지표를 보낼 VictoriaMetrics(`POST /api/v1/import/prometheus`). 루프백 주소와 포트만, 다른 주소는 거절(종료 코드 2). 6절 |

| 종료 코드 | 뜻 | systemd |
|---|---|---|
| 0 | 끝남(만들 날짜가 없어도). 봉인 전이라 기다리는 날짜는 로그에만 남긴다 | — |
| 1 | 나중 실행이 고칠 수 있는 실패: 입출력, 읽기 무결성(프레이밍 오류, 레코드 수 불일치), 디스크 하한, 다른 실행이 잠금을 쥠, `--rebuild` 안의 날짜가 봉인 전, VictoriaMetrics가 지표를 받지 않음(날짜는 모두 확정한 뒤, 6절) | 다음 타이머가 다시 한다(받지 못한 날짜의 지표는 다음 `--vm` 실행이 대기 파일에서 먼저 보냄, 6절) |
| 2 | 거절(아무것도 쓰지 않음): 모르는 거래소, 잘못된 인자(루프백이 아닌 `--vm` 포함), 더 새 계약(`contract_ver` > 2), `by_connection` 배치, 미래 `--now-ns` | 사람이 고친다 |

## 2. 무엇을 만드나

- **어느 날짜.** 일별 봉인이 끝났고(매니페스트, `.partial`·열린 파일 없음, 봉인 파일마다 매니페스트 줄·사이드카·크기 일치) gap 파일이 없는 날짜를 오래된 순으로. 전날이 L0는 있는데 봉인 전이면 그 날짜는 기다린다. 이틀을 놓쳐도 한 번에 둘 다 만든다.
- **어떻게.** 전날을 다시 재생해 00:00 호가 상태를 얻고(행은 안 씀) 그날을 재생한다. 파서는 수집기와 같은 md-bybit다.
- **어디에.** `crypto/l1/<table>/venue=V/market=M/channel=C/date=D/hour=HH.parquet`(작은 채널은 `day.parquet`), `crypto/l1/gap/venue=V/date=D/day.parquet`, `crypto/l1/instrument/venue=V/market=M/date=D/day.parquet`. zstd 9, 메타데이터 `contract_ver`, `parser_ver`, `table`(`book_msg`는 `first_update_id`·`last_update_id`도).
- **원자적 교체.** 모두 `.tmp`로 쓰고 fsync → 그 날짜의 옛 파일 중 새로 안 만든 것 삭제, 나머지 이름 바꾸기, 폴더 fsync → gap 파일 이름 바꾸기, fsync. `--rebuild`는 먼저 gap 파일을 지운다. 어디서 멈추든 gap 파일이 없으니 다음 실행이 그 날짜를 처음부터 다시 만든다.
- **호가의 두 거래소 시각.** `book_msg`의 `venue_ts_ns`는 Bybit `ts`(메시지를 만든 시각), `venue_cts_ns`는 `cts`(매칭 엔진의 시각, 체결의 `T`와 견줄 수 있음)다. `cts`가 없는 메시지와 체크포인트 행은 null이고, 0 이상의 정수가 아닌 `cts`는 `parse_error`다. `contract_ver` 2(`parser_ver` 2)부터 있는 열이라 그 전에 만든 파일에는 없다. 그런 파일은 그대로 유효하고, 채우려면 그 날짜를 `--rebuild`한다(3절).
- **결정성.** 같은 L0와 같은 `parser_ver`면 같은 바이트다(시험 `second_run_and_rebuild_are_identical`). `gap` 파일만 예외로, 그 날짜를 만든 빌드 번호 `builder_ver`가 메타데이터에 있다(ADR-052).
- **하루 종일 수집이 없던 날.** 그 날짜와 전날에 데이터가 없으면 데이터가 있는 가장 가까운 앞 날짜의 토픽마다 `collector_down` 행을 쓴다. L0는 읽기만 한다.

로그는 표준 오류에 날짜마다 JSON 한 줄이다: 파일 수, 표별 행 수, 종류별 gap 행 수, 걸린 초, 짝 핸드오버가 없는데 버린 체결 행 수. `--vm`이면 같은 사실과 그 밖의 내용 지표를 VictoriaMetrics에도 보낸다(6절). 지표를 보내지 못하면 `{"date": …, "metrics_not_pushed": …}` 줄이, 마지막 줄 `"run": "done"`에 `metrics_not_pushed` 수가 있다.

## 3. 대처

| 보이는 것 | 뜻 | 할 일 |
|---|---|---|
| 로그 `"waiting": "... not day-sealed"` | 봉인이 그 날짜(또는 전날)를 아직 끝내지 않음 | 봉인 로그를 본다([md-collector.md](md-collector.md) 4절). 봉인되면 다음 실행이 만든다 |
| 종료 1, `below the floor` | 디스크 여유 부족. 새 날짜를 시작하지 않았거나, 쓰던 `.tmp`를 지웠다 | 공간을 늘리거나 `--retain-l1-days`. 수집기가 같은 디스크를 쓰므로 미루지 않는다 |
| 종료 1, `holds the lock` | 같은 거래소의 다른 실행 중 | 기다린다 |
| 종료 1, `ends inside a record` / `records, the manifest says` | 봉인 파일 읽기 무결성 실패 | `md-lake verify --json`과 감사 결과(qdp)를 본다. L0를 고치지 않는다 |
| 종료 2, `by_connection` | 그 날짜가 연결별 배치로 봉인됨 | U7은 읽지 않는다. 그 날짜는 L1 없이 둔다 |
| 종료 2, `contract_ver` | 더 새 계약의 파일 | 계약을 다시 반입하고 아카이버를 올린다 |
| 파서를 고쳤다 | `parser_ver`를 올렸다 | `--rebuild FROM..TO`. 그 날짜의 표 다섯을 모두 제자리에서 바꾼다(표나 출력 폴더를 고르는 인자는 없다). 운영 L1은 root 것이라 `sudo`로, 일일 작업 잠금 아래서, `--vm` 없이(있으면 그 날짜의 지표가 한 번 더 남는다, A-29) |
| 종료 1, `VictoriaMetrics did not take their metrics` | 날짜는 모두 확정했고 지표만 빠졌다(문장에 날짜) | 할 일은 VictoriaMetrics를 살리는 것뿐이다. 다음 실행(타이머나 손)이 `crypto/l1/.md-archiver-<거래소>.metrics-pending`의 묶음을 먼저 같은 시각·같은 값으로 보내고 받은 것을 지운다(6절). 문장에 "not kept"나 "could not write"가 있으면 그 날짜만 `--rebuild D..D --vm 127.0.0.1:8428` |
| `unattributed_trade_drops` > 0 | 같은 체결 ID가 핸드오버가 아닌 곳(같은 연결, 재연결)에서 또 왔다 | 행은 한 번만 남았다. 잦으면 수집기 쪽을 본다 |

## 4. 보존 정리 (`--retain-l1-days N`)

날짜 D < (UTC 오늘) − N이고 L1이 있으면, 아래가 모두 맞을 때만 그 날짜의 `book_msg`·`trade`·`ticker` 폴더를 지운다.

- D의 L0가 일별 봉인 상태다.
- `crypto/audit/venue=V/date=D.json`이 온전한 JSON이고, `contract_ver` ≤ 2, `venue`·`date`가 맞고, `status = "clean"`이다(`not_audited`, `fail`, 없음은 남김).

`gap`과 `instrument` 일 파일은 남는다. gap 파일이 남아 있어야 다음 실행이 그 날짜를 다시 만들지 않는다. 되살리려면 `--rebuild`. `crypto/l0/`과 `crypto/audit/`은 건드리지 않는다.

## 5. 한계와 메모리 (U7, ADR-048)

- **메모리 모형.** 토픽 하나를 재생하는 동안 행을 그 `recv_ns`의 시간별로 들고 있다가, 남은 레코드와 아직 적용하지 않은 시간 시작이 그 시간에 행을 더할 수 없게 되는 즉시 정렬해 쓰고 버린다(완성된 시간, [ADR-048](../adr/ADR-048-archiver-writes-each-hour-when-complete.md)). 보통 읽는 시간과 그 앞 시간치다(시험 `a_replay_holds_about_two_hours_of_rows`). 체결 ID 표는 최근 1시간 치만 든다(ADR-053). 30분 넘게 늦은 체결이 있는 날만 D−1과 D의 모든 체결 ID를 끝까지 든다(UUID 하나에 표의 칸 57 B, 비어 있는 칸까지 대략 그 1.2~2배, 판단(모델 아님)). 그 밖에 늘 있는 것: `(market, channel)`마다 열린 시간 파일 24개의 행 그룹 버퍼(파일마다 바이트 추정 16 MiB 아래; 같은 문자열은 앞 행과 나눠 씀), 읽는 L0의 한 시간 프레임, 1차 읽기의 연결·노트. `--threads N`이면 토픽 N개의 몫이다. 이미 쓴 시간에 행이 오면 빌드는 결함으로 멈추고 아무것도 확정하지 않는다.
- **실측, 실데이터** (이 PC, 2026-12-05, 릴리스, `--threads 1`, `systemd-run --user --scope -p MemoryMax=4G -p MemorySwapMax=0`, 운영 레이크의 L0를 읽기만 해 복사한 것에 `--rebuild D..D`, `/usr/bin/time -v`의 최대 RSS):

| 날짜 · 채널 (Bybit linear, BTCUSDT·ETHUSDT) | 행 | 옛 코드(12bcdfa) | 이 코드 | 이 코드의 시간 |
|---|---|---|---|---|
| 2026-12-03 전체 | 호가 8,230,310, 체결 15,659,870, 시세 1,652,662 | 돌리지 않음(체결만으로 4G를 넘음) | 1.77 GB | 5분 4초 |
| 2026-12-03 `orderbook.50`만 | 8,230,310 | 3.59 GB, 3분 23초 | 0.54 GB | 3분 15초 |
| 2026-12-03 `publicTrade`만 | 15,659,870 | 38초에 4.19 GB에서 강제 종료 | 1.70 GB | 1분 43초 |
| 2026-12-03 `tickers`만 | 1,652,662 | 0.67 GB | 0.18 GB | 12초 |
| 2026-12-02 전체 | 호가 7,424,720, 체결 3,239,362, 시세 1,478,817 | — | 1.04 GB | 3분 3초 |

- **바이트.** 2026-12-02의 L1 28파일은 운영 레이크의 L1(옛 코드가 2026-12-03 10:17 KST에 만듦, 핸드오버 4·재연결 12 포함)과 sha256까지 같다. 2026-12-03은 채널 하나만 남긴 복사본에서 호가 26파일과 시세 3파일이 옛 코드의 것과 같다. 2026-12-03 전체의 옛 코드 기준은 없다: 옛 코드는 4G에서 체결로 죽고, 9G로 돌릴 만큼 이 PC의 쓸 수 있는 메모리(12 GB 초과)가 없었다.
- **합성** (`tests/memory.rs`, 손으로, 릴리스, 한 종목 호가, 변경분마다 4단계, 같은 레이크를 두 번): 320만 행이면 시간마다 쓸 때 245 MB, 하루를 다 들 때(`MD_ARCHIVER_TEST_HOLD_DATE=1`) 1,614 MB(옛 코드 1,661 MB), 410만 행이면 409 MB와 2,060 MB. 시험의 기준 1/6(판단(모델 아님))은 320만 행에서 맞고(1/6.6) 410만 행에서는 못 맞는다(1/5.0): 시간마다 행 수가 행 그룹에 거의 차게 남아 24개 파일의 버퍼가 몫의 대부분이다. 2026-11-19에 적은 2.57 GB는 그때 코드의 값이다.
- **단위의 상한.** `MemoryMax=4G`는 그대로다: 실측 최대 1.77 GB × 1.5 = 2.7 GB. 체결이 그날의 두 배면 체결 ID 표가 대략 1.2 GB 더 든다(판단(모델 아님)).
- **임시 드롭인.** 운영 PC에는 임시 드롭인 `/etc/systemd/system/md-archiver@bybit.service.d/memory-8g.conf`(2026-12-05)가 있다. 이 변경을 설치한 뒤 지운다(`systemctl daemon-reload`).
- D−1에 스냅샷 없이 D−2부터 살아 있던 호가 상태는 이어받지 못한다(ADR-020 2번).
- `by_connection` 배치, Binance·OKX·Hyperliquid는 읽지 않는다(U10, U11).
- `--rebuild` 도중 멈춘 경우(gap 파일을 먼저 지우는 순서)는 코드만 있고 시험이 없다. 보통 실행의 커밋 도중 실패는 시험한다(`crash_mid_write_rebuilds`).

## 6. 내용 지표 (`--vm`, ADR-046)

`--vm 127.0.0.1:<port>`이면 날짜를 확정할 때마다 그 날짜의 지표를, 실행이 끝날 때 실행의 지표를 그 VictoriaMetrics에 Prometheus 글 형식으로 보낸다(`POST /api/v1/import/prometheus`, 묶음마다 요청 하나). 없으면 아무 데도 보내지 않는다. 구현은 `crates/md-archiver/src/metrics.rs`.

| 이름 | 라벨(`venue` 말고) | 값 | 표본 시각 |
|---|---|---|---|
| `lake_l1_rows` | `table` | 표 다섯 모두의 행 수(없으면 0) | 날짜 + 1일 − 1 ms |
| `lake_l1_gap_rows` | `kind` | 계약의 gap 종류 열한 개 모두의 행 수(없으면 0). `parse_error`가 형식 변화의 신호 | 같음 |
| `lake_l1_dup_rows` | `table` | 중복 제거로 뺀 행 수. `trade`만 중복을 빼고 나머지는 0 | 같음 |
| `lake_l1_unattributed_trade_drops` | — | 짝 핸드오버 없이 뺀 체결 행(로그의 값) | 같음 |
| `lake_l0_date_bytes` | `channel` | 그 날짜에 읽은 L0 파일의 디스크 바이트, 채널별(세션 파일은 `_session`) | 같음 |
| `lake_l1_trades` | `market`, `symbol` | 체결 채널 토픽의 그 날짜 행 수(중복 뺀 뒤) | 같음 |
| `lake_l1_trade_px_range_bp` | `market`, `symbol` | (최고 − 최저) / 중앙값 × 10 000, 가격 = `px × 10^px_exp`; 행이 없으면 보내지 않음 | 같음 |
| `lake_l1_crossed_book_rows` | — | 그 날짜 호가 행 중 따르는 책에 적용한 뒤 최우선 매수 ≥ 최우선 매도인 행 수 | 같음 |
| `lake_l1_built_through_ts` | — | L1(gap 파일)이 있는 가장 최근 날짜의 다음 날 00:00 UTC(유닉스 초). L1이 없으면 보내지 않음 | 실행 끝(`--now-ns`) |
| `lake_archiver_waiting_dates` | — | 일별 봉인이 끝났는데 L1(gap 파일)이 없는 날짜 수. 자기 봉인을 기다리는 날짜(오늘)는 세지 않아 보통 0 | 실행 끝 |

- 날짜 라벨은 없다: 계열마다 하루 한 점이라 `offset`과 `*_over_time`으로 앞 날과 견준다(D6 "내용 (날짜별)", [observability.md](observability.md) §12.11). 종목 지표는 시장마다 같은 종목 이름이 있을 수 있어 `market`을 단다.
- 실행 끝의 두 값은 만든 날짜가 없어도 보낸다. `LakeDailyIncomplete`(P2)가 `lake_l1_built_through_ts`로 어제가 12:00 KST까지 L1에 있는지 본다(observability.md §9).
- 보내기는 2xx만 성공, 2초 간격으로 네 번, 시도마다 5초, 모두 30초(판단(모델 아님)). 받지 않으면 그 날짜의 확정은 그대로이고, 그 날짜의 묶음을 `crypto/l1/.md-archiver-<거래소>.metrics-pending`(잠금 파일 옆, 계약 밖)에 두고 다음 날짜로 간다. 모든 날짜와 보존 정리 뒤 종료 코드 1(`DailyJobFailed`). 그 전에 다른 오류로 끝나면 그 문장 뒤에 받지 않은 날짜가 붙는다.
- 다시 보내기: `--vm`이 있는 모든 실행은 잠금을 잡은 뒤 가장 먼저 대기 파일의 묶음을 오래된 날짜부터 같은 바이트(같은 시각·같은 값)로 보내고, 받은 것은 지우고 남은 것은 둔다(하나를 받지 않으면 나머지는 이번에 시도하지 않음). 남은 것이 있으면 종료 코드 1. 받은 날짜가 다음 날 `OnSuccess`로 알림이 풀려도 빠지는 날짜가 없다(시험 `a_push_not_taken_keeps_the_commits_and_fails_the_run`, `an_early_error_names_the_dates_not_pushed`). 대기 파일이 이 모양이 아니면 그대로 두고 종료 코드 1: 내용을 보고 지운다(빠진 날짜는 `--rebuild D..D --vm`). VictoriaMetrics가 저장하고 답만 잃은 묶음은 다시 보내져 같은 시각의 표본이 하나 더 남는다(가정 A-29, 사용자 결정 U-25).
- 메모리: 체결 토픽마다 그 날짜 행 수만큼의 가격(행당 8바이트)을 잠깐 더 쓴다. 나머지는 합계뿐이다.
- 시험: `crates/md-archiver/tests/metrics.rs`(loopback 가짜 VictoriaMetrics).
