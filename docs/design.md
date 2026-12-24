# 퀀트 데이터 파이프라인 디자인 문서

## 1. 개요와 목표

코인 호가, 한국주식 일봉, 거시 지표를 한 저장소에 모아 전략을 연구하고 실전에서 돌린다.

[![전체 구조](design/overview.svg)](design/overview.svg)

실선은 운영 중, 점선은 아직 없음.

1. **데이터:** 연간 가용성을 **99.99%로** 유지한다. 1년에 끊겨도 되는 시간은 53분이다.
2. **전략:** 백테스트한 전략 코드를 고치지 않고 실전에서 돌린다.
3. **관측:** 수집 중단, 서버 장애, 전략 오류를 **100%** 자동으로 찾아 1분 안에 텔레그램으로 알린다.

| 하지 않는 것 | 대신 |
|---|---|
| 초저지연 매매(HFT) | 시세 수신부터 주문 전송까지 수십 ms |
| 당일 데이터를 표로 조회 | 다음 날 오전에 조회. 실전 전략은 거래소 시세를 직접 받는다 |
| 원본 백업 | 없음. 디스크가 고장 나면 원본을 잃는다 |

2장부터는 운영 중인 코인 시세(Bybit BTC, ETH)를 다룬다. 측정일은 2026-12-24다.

## 2. 시스템 아키텍처 및 상세 설계

### 2.1 전체 구조도

[![시스템](design/system.svg)](design/system.svg)

| 컴포넌트 | 실행 시각 | 입력 | 출력 |
|---|---|---|---|
| md-collector | 항상 | 거래소 WebSocket, REST | `landing` |
| md-lake seal | 매시 5분 | `landing` | `raw_data` |
| md-archiver | 매일 01:10 UTC | `raw_data` | `lake_house` |
| lake audit | 매일 02:30 UTC | `raw_data`, `lake_house` | 감사 결과(JSON) |
| mart builder (계획) | 매일 | `lake_house` | `data_mart` |

### 2.2 데이터 모델과 스키마

[![ERD](generated/lake-erd.svg)](generated/lake-erd.html)

**[눌러 보는 ERD](generated/lake-erd.html)** (브라우저에서 연다). `trading`의 주문, 체결, 사건 표는 아직 비어 있다.

**네 층**

| 층 | 담는 것 | 형식 | 파티션 | 수정과 삭제 |
|---|---|---|---|---|
| `landing` | 받은 순서 그대로 | QRAW1 + zstd 3 | 거래소 / 날짜 / 시간 / 연결 | `raw_data`로 옮기고 체크섬이 맞으면 삭제 |
| `raw_data` | 종목별 원문 | QRAW1 + zstd 9 | 거래소 / 시장 / 채널 / 날짜 / 종목 | 날짜 확정 뒤 수정 금지 |
| `lake_house` | `trade`, `book_msg`, `ticker`, `instrument`, `gap` | Parquet + zstd 9 | 거래소 / 시장 / 채널 / 날짜 | `raw_data`에서 다시 생성 |
| `data_mart` (계획) | 봉, 지표 시계열 | Parquet | 미정 | `lake_house`에서 다시 생성 |

**파티셔닝**

| 규칙 | 이유 |
|---|---|
| 날짜와 시간은 받은 시각(UTC)으로 나눈다 | 거래소 시각으로 나누면 늦게 온 메시지가 확정한 날짜를 바꾼다 |
| 종목은 나누지 않고 파일 안에서 종목, 받은 시각 순으로 정렬한다 | 종목이 늘어도 파일 수가 그대로다 |
| 큰 채널은 `hour=HH.parquet`, 작은 채널은 `day.parquet` | 작은 파일이 쌓이지 않는다 |

**원문 메시지 형식 (QRAW1)**

거래소 JSON 앞에 25바이트를 붙인다. 정수는 little-endian이다. 파일 맨 앞의 JSON 헤더에 거래소, 날짜, 수집기 버전을 적는다.

| 칸 | 타입 | 뜻 |
|---|---|---|
| `recv_ns` | u64 | 받은 시각(UTC, 나노초) |
| `src` | u8 | 0 WebSocket, 1 REST, 2 수집기가 남긴 기록 |
| `conn_id` | u32 | 연결 번호 |
| `frame_no` | u64 | 연결 안의 순번 |
| `len` | u32 | 원문의 길이. 최대 16 MiB |
| 원문 | bytes | 거래소 JSON |

**표의 공통 칸**

| 칸 | 뜻 |
|---|---|
| `venue`, `market`, `symbol`, `channel` | 거래소, 시장, 종목, 채널. `instrument`에는 `channel`이 없다 |
| `recv_ns` | 받은 시각. `gap`은 대신 시작과 끝 시각을 쓴다 |
| `px`, `px_exp` | 정수와 지수. 593152와 −1이면 59,315.2 |
| `l0_file_id`, `rec_no` | 원본 파일과 그 안의 번호 |
| `conn_id`, `frame_no` | 연결 번호와 순번 |
| `parser_ver` | `raw_data`를 표로 바꾼 규칙의 버전. 지금 쌓인 것은 모두 `bybit-1`, 다음 배포부터 `bybit-2` |

<details>
<summary><b>표마다의 칸 설명</b></summary>

**[`trade`](generated/lake-erd.html#trade)**: 체결 한 건이 한 행. 키는 거래소, 시장, 종목, `trade_id`

| 칸 | 타입 | NULL | 뜻 |
|---|---|---|---|
| `trade_id` | string |  | 체결 ID. 중복을 지우는 기준 |
| `venue_ts_ns` | int64 |  | 거래소가 적은 체결 시각 |
| `side` | int8 |  | 먼저 주문을 넣어 체결시킨 쪽. +1 매수, −1 매도 |
| `px`, `qty` | int64 |  | 가격과 수량. 정수 |
| `venue_seq` | int64 | 가능 | 거래소 순번 |
| `flags` | int32 |  | 비트 0 블록 체결, 비트 1 RPI 체결 |
| `msg_idx` | int16 |  | 메시지 안의 몇 번째 체결인지 |

**[`book_msg`](generated/lake-erd.html#book_msg)**: 호가 메시지 한 건이 한 행. 키는 원본 파일과 번호, `kind`, `recv_ns`

| 칸 | 타입 | NULL | 뜻 |
|---|---|---|---|
| `kind` | int8 |  | 0 전체 호가, 1 변경, 2 정시에 만든 전체 호가 |
| `depth` | int16 |  | 구독한 호가 단계 수 |
| `venue_ts_ns` | int64 |  | 거래소가 메시지를 만든 시각 |
| `venue_cts_ns` | int64 | 가능 | 거래소 매칭 엔진이 호가를 바꾼 시각. `parser_ver`가 `bybit-2`인 파일부터 있다 |
| `update_id`, `prev_update_id`, `first_update_id`, `venue_seq` | int64 | 가능 | 거래소 순번. 빠진 메시지를 찾는 데 쓴다 |
| `bid_px`, `bid_qty`, `ask_px`, `ask_qty` | `list<int64>` |  | 단계별 가격과 수량. 수량 0은 그 가격이 사라졌다는 뜻 |

**[`ticker`](generated/lake-erd.html#ticker)**: 시세 메시지 한 건이 한 행. 변경 행의 NULL은 0이 아니라 **바뀌지 않았다**는 뜻이다

| 칸 | 타입 | NULL | 뜻 |
|---|---|---|---|
| `kind` | int8 |  | 0 전체, 1 변경 |
| `venue_ts_ns` | int64 |  | 거래소가 적은 시각 |
| `last_px`, `best_bid_px`, `best_bid_qty`, `best_ask_px`, `best_ask_qty` | int64 | 가능 | 최근 체결가와 최우선 호가 |
| `mark_px`, `index_px` | int64 | 가능 | 마크 가격과 지수 가격. 지수는 `ref_px_exp`를 쓴다 |
| `ref_px_exp` | int8 |  | 위 두 가격의 지수 |
| `funding_rate` | int64 | 가능 | 펀딩비. 1은 10⁻⁸ |
| `next_funding_ns` | int64 | 가능 | 다음 펀딩 시각 |
| `open_interest` | int64 | 가능 | 미결제약정 |

**[`instrument`](generated/lake-erd.html#instrument)**: 종목 정보를 조회할 때마다 종목당 한 행

| 칸 | 타입 | NULL | 뜻 |
|---|---|---|---|
| `status`, `tick_size`, `lot_size` | string |  | 거래 상태, 호가 단위, 수량 단위 |
| `contract_type`, `settle_coin` | string | 가능 | 계약 종류, 결제 코인 |
| `venue_ts_ns` | int64 | 가능 | 응답에 적힌 시각 |

**[`gap`](generated/lake-erd.html#gap)**: 데이터가 비었거나 연결이 바뀐 구간 하나가 한 행

| 칸 | 타입 | NULL | 뜻 |
|---|---|---|---|
| `kind`, `detail` | string |  | 종류와 세부 값(JSON) |
| `start_recv_ns` | int64 |  | 빈 구간의 시작 |
| `end_recv_ns` | int64 | 가능 | 빈 구간의 끝 |
| `last_good_update_id`, `next_update_id` | int64 | 가능 | 끊기기 전과 다시 이어진 순번 |

</details>

`gap.kind`의 값: `seq_gap`, `reconnect`, `resnapshot`, `stale`, `parse_error`, `crash_truncate`, `handover`, `overflow`, `disk_floor`, `clock_step`, `collector_down`

스키마 원본은 `contracts/lake/`의 JSON이다. 칸을 더하면 `contract_ver`를 1 올린다.

### 2.3 인터페이스와 API

| 보내는 쪽 → 받는 쪽 | 프로토콜 | 내용 |
|---|---|---|
| 거래소 → md-collector | WebSocket(TLS), JSON | 50단계 호가, 체결, 시세 |
| 거래소 → md-collector | HTTPS REST, JSON | 종목 정보. 시작할 때와 매시간 |
| md-collector → seal | 파일 + `flock` | 잠금이 풀린 파일만 읽는다 |
| seal → md-archiver | 파일 + 매니페스트(JSONL) | 매니페스트가 있는 날짜만 읽는다 |
| md-archiver → audit, 연구 | Parquet | `gap` 파일이 있는 날짜만 읽는다 |
| audit → 연구 | JSON | 날짜별 `clean`, `fail`, `not_audited` |
| 모든 프로그램 → VictoriaMetrics | 로컬 HTTP | 지표. 전송에 실패해도 처리는 계속한다 |
| md-collector → VictoriaLogs | 로컬 HTTP | 로그. 전송에 실패해도 수집은 계속한다 |
| Alertmanager → Telegram | HTTPS | P1과 P2 알림 |

매니페스트 한 줄의 예(일부 칸):

```json
{"l0_file_id": "venue=bybit/market=linear/channel=publicTrade/date=2026-12-20/BTCUSDT",
 "records": 619475, "bytes": 67821322,
 "first_recv_ns": 1797724800115542999, "last_recv_ns": 1797787580268645253,
 "sha256": "d5d343213d90fdbd…", "sealed_at": 1798026426323357236, "contract_ver": 1}
```

종료 코드:

| 코드 | md-collector | md-lake seal | md-archiver |
|---|---|---|---|
| 0 | 정상 종료 | 끝남 | 끝남 |
| 1 | 실패. 다시 시작한다 | 봉인 오류 | 실패. 다음 실행이 다시 한다 |
| 2 | 설정 오류. 다시 시작하지 않는다 | 사용법 오류 | 거절. 아무것도 쓰지 않는다 |
| 3 | | 다른 봉인이 실행 중 | |

### 2.4 핵심 처리 로직

**처리 방식:** 수집은 스트리밍, 나머지는 배치. 작업마다의 입력, 출력, 조건은 [작업의 약속](generated/lake-dag.md#작업마다의-약속)에 있다.

[![DAG](generated/lake-dag.svg)](generated/lake-dag.svg)

**상태 관리:** 상태를 파일로 남기고, 다시 시작하면 그 파일부터 읽는다.

[![상태](design/states.svg)](design/states.svg)

- **호가 순번이 비면** 그 종목을 다시 구독해 전체 호가를 새로 받는다.
- **매 정시의 전체 호가**를 `kind=2` 행으로 남긴다. 특정 시각의 호가를 만들 때 최대 한 시간만 재생한다.

**중복 제거:** 자정에 연결을 바꾸는 동안 두 연결이 겹쳐 같은 메시지가 두 번 올 수 있다.

| 표 | 처리 | 이유 |
|---|---|---|
| `trade` | 체결 ID가 같으면 먼저 받은 것만 남긴다 | 체결마다 ID가 다르다 |
| `book_msg` | 지우지 않는다. 읽을 때 연결 하나만 고른다 | 연결 안의 순번이 이어져야 호가를 만든다 |
| `ticker` | 지우지 않는다 | 변경 행은 같은 연결의 앞 행이 있어야 읽는다 |

**중단 뒤 재실행**

| 단계 | 완료 표시 | 도중에 멈추면 |
|---|---|---|
| 시간 봉인 | 봉인 기록의 완료 줄 | 덧붙이던 부분을 잘라 내고 다시 한다 |
| 날짜 확정 | 매니페스트 | 남은 단계만 한다 |
| `lake_house` 표 다섯 개 생성 | `gap` 파일 | 그 날짜의 다섯 개를 처음부터 다시 만든다 |

**실행 순서:** `landing` 삭제(15번)는 체크섬 확인(13번)과 완료 기록(14번) 뒤에만 한다.

[![시퀀스](design/sequence.svg)](design/sequence.svg)

## 3. 대안 검토 및 트레이드오프

[![대안 비교](design/alternatives.svg)](design/alternatives.svg)

**파일 + 타이머를 골랐다.** 최대 초당 965건을 CPU 코어 2%로 받는다. 대신 당일 데이터는 조회하지 못한다.

| 선택 | 고르지 않은 것 | 이유 |
|---|---|---|
| systemd 타이머 | Airflow | 배치가 세 개다 |
| 날짜별 Parquet | Iceberg, DuckLake | 쓰는 프로그램이 하나다 |
| 받은 JSON 그대로 | SBE, Protobuf | 변환 규칙이 틀려도 원문에서 다시 만든다 |
| 빈 구간은 `gap`에 표시 | 앞의 값으로 채우기 | 채운 값과 받은 값을 구별할 수 없다 |

## 4. 비기능적 요구사항 및 예외 처리

### 4.1 장애 대응 및 복구

[![장애와 복구](design/failures.svg)](design/failures.svg)

**끊긴 동안의 시세는 거래소에서 다시 받을 수 없다.** 그 구간을 `gap`에 표시한다.

[![재시도와 백프레셔](design/overload.svg)](design/overload.svg)

| 규칙 | 값 |
|---|---|
| 재연결 대기 | 0.5초부터 두 배씩, 최대 30초 |
| 메시지가 없으면 연결을 끊는 때 | 10초 |
| 큐 상한 | 연결마다 16 MiB, 전체 512 MiB |
| 수집을 멈추는 디스크 여유 | 5 GB 미만 |

> **알려진 문제:** 하루 종일 수집하지 못한 날은 `gap`에 남지 않고 감사도 통과할 수 있다.

### 4.2 성능 및 확장성

[![상한 대비 사용량](design/capacity.svg)](design/capacity.svg)

**종목을 늘리면 아카이버와 감사의 메모리가 먼저 찬다.** 늘리기 전에 캐시를 뺀 사용량을 잰다.

| | 평균 | 최대 | 기간 |
|---|---|---|---|
| 처리량 | 초당 117건 | 초당 965건 (1분 평균) | 평균 24시간, 최대 7일 |
| 봉인 | 7초 | 22초 | 14일 |
| 아카이버 | 151초 | 215초 | 14일 |
| 감사 | 21초 | 55초 | 14일 |

**부하 테스트 계획** (아직 하지 않았다)

| 시험 | 통과 기준 |
|---|---|
| 가장 바쁜 1시간을 10배 속도로 수집 | 큐 넘침 0건 |
| 종목 10배로 `lake_house` 하루치 생성 | 1시간 안, 메모리 4 GiB 안 |
| 최대 부하로 24시간 | 메모리가 계속 늘지 않음 |

### 4.3 보안 및 권한

[![보안 경계](design/security.svg)](design/security.svg)

**공개 시세만 받으므로 거래소 API 키와 개인정보가 없다.** 고칠 것: 데이터 프로그램 네 개가 root로 돈다.

## 5. 운영 및 배포 계획

### 5.1 모니터링 및 알람

| 대상 | P1: 소리 나는 알림 | P2: 무음 알림 |
|---|---|---|
| 수집기 신호 | 60초 없음 | |
| 원본 쓰기 | 오류 1건 | |
| 디스크가 찰 때까지 | 2일 미만 | 7일 미만 |
| 수신 지연 p99 | | 1초 초과, 5분 지속 |
| 재연결 | | 10분에 10회 초과 |
| 쓰기 큐 | | 8 MiB 초과, 1분 지속 |
| 봉인 | | 2시간 밀림 |
| `lake_house` | | 27시간 동안 새 날짜 없음 |
| 감사, 배치 | | 실패 1건 |

지표와 로그는 1년 보관한다. 전체 규칙은 [운영 문서](operations/observability.md)에 있다.

**목표와 현재**

| 목표 | 현재 | 원인 |
|---|---|---|
| 가용성 99.99% | **86.2%** (최근 20일, 수집기 신호가 있던 분의 비율) | 서버가 한 대라 꺼지면 수집도 멈춘다 |
| 1분 안에 알림 | 약 90초 | 60초를 기다린 뒤 판정한다 |
| 장애 100% 자동 감지 | 미달 | 감시도 같은 서버에서 돌아, 서버가 꺼지면 알림이 오지 않는다 |

### 5.2 배포

[![배포 순서](design/rollout.svg)](design/rollout.svg)

**감사 프로그램을 가장 먼저 바꾼다.** 설치된 버전은 새 칸 `venue_cts_ns`를 모른다. 수집기는 바꾸지 않는다. 되돌리기는 아직 시험하지 않았다.

## 6. 남은 결정

| | 결정 | 추천 |
|---|---|---|
| 1 | 서버가 꺼져도 수집할 방법 | 다른 장소에 두 번째 수집기 |
| 2 | 서버가 꺼졌을 때 알릴 방법 | 신호가 끊기면 알려 주는 외부 서비스 |
| 3 | 하루 종일 수집하지 못한 날의 기록 | `gap`과 감사에 남긴다 |
| 4 | `book_msg`의 2026-11-29~12-23 23일치에 매칭 엔진 시각(`venue_cts_ns`)이 없다 | 그 23일을 `raw_data`에서 다시 만들어 채운다 |
| 5 | `lake_house`의 날짜마다 md-archiver 버전 기록 | 적는다 |
| 6 | 데이터 프로그램의 root 권한 | 전용 계정으로 바꾼다 |
| 7 | `data_mart`의 첫 표 | 1분 봉 |
