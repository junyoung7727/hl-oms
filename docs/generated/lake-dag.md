# 레이크 DAG

> 자동 생성 문서다. 고치려면 `crates/lake-dag/src/lib.rs`를 고치고 `cargo run -p xtask -- docs`를 실행한다.

```mermaid
flowchart LR
  subgraph Collector["md-collector · always on"]
    stream_ingest
    reference_ingest
  end
  subgraph Seal["md-lake seal · hourly"]
    hour_seal
    day_seal
  end
  subgraph Archiver["md-archiver · daily"]
    scale_units
    checkpoint_state
    dedup_events
    sparse_update
    commit_gaps
  end
  subgraph Audit["lake audit · daily"]
    verify_raw
    audit_tables
  end
  stream_ingest --> hour_seal
  reference_ingest --> hour_seal
  hour_seal --> day_seal
  day_seal --> scale_units
  scale_units --> checkpoint_state
  scale_units --> dedup_events
  scale_units --> sparse_update
  checkpoint_state --> commit_gaps
  dedup_events --> commit_gaps
  sparse_update --> commit_gaps
  commit_gaps --> verify_raw
  verify_raw --> audit_tables
```

| 작업 | 프로그램 | FAIL: 이 시간 넘게 결과 없음 | WARN: 값이 7일 중앙값의 1/3보다 작거나 3배보다 큼 |
|---|---|---|---|
| `stream_ingest` | md-collector | 60초(WARN 30초) | 보지 않음 |
| `reference_ingest` | md-collector | 마지막으로 만든 날짜에 없음 | 보지 않음 |
| `hour_seal` | md-lake seal | 2시간 | 보지 않음 |
| `day_seal` | md-lake seal | 28시간 | 보지 않음 |
| `scale_units` | md-archiver | 28시간 | 봄 |
| `checkpoint_state` | md-archiver | 28시간 | 봄 |
| `dedup_events` | md-archiver | 28시간 | 봄 |
| `sparse_update` | md-archiver | 28시간 | 봄 |
| `commit_gaps` | md-archiver | 28시간 | 보지 않음 |
| `verify_raw` | lake audit | 28시간 | 보지 않음 |
| `audit_tables` | lake audit | 28시간 | 보지 않음 |

## 작업마다의 약속

| 작업 | 입력 | 출력 | 지켜야 하는 조건 | 실패하면 |
|---|---|---|---|---|
| `stream_ingest` | 거래소 WebSocket의 호가, 체결, 시세 메시지 | landing: 연결마다 시간별 파일 | 메시지 원문을 바꾸지 않고, 받은 시각과 연결 번호와 순번을 붙인다 | 다시 시작하면 새 연결로 이어 받고, 비운 구간은 commit_gaps가 남긴다 |
| `reference_ingest` | 거래소 REST의 종목 정보(시작할 때와 매시간) | landing: 응답 원문 | 응답 원문을 바꾸지 않는다 | 앞 응답을 계속 쓰고 다음 시간에 다시 조회한다 |
| `hour_seal` | 끝난 한 시간의 landing 파일 | raw_data: 종목·채널별 날짜 파일에 덧붙임 | 기록 수와 SHA-256이 원본과 같을 때만 landing 파일을 지운다 | landing 파일이 남는다. 다음 실행이 덧붙이던 부분을 잘라 내고 다시 한다 |
| `day_seal` | 스물네 시간이 모두 봉인된 날짜 | raw_data: 확정된 파일, 체크섬, 목록 | 확정한 파일은 다시 바꾸지 않는다. 목록에는 파일마다 한 줄만 있다 | 확정되지 않은 날짜로 남고, 다음 실행이 빠진 단계만 한다 |
| `scale_units` | raw_data의 종목 정보와 가격·수량 문자열 | lake_house: instrument 표, 나머지 표의 정수 가격 | 정수와 지수로 정확히 바꾼다. 정확하지 않으면 반올림하지 않고 gap 표에 남긴다 | 그 날짜를 확정하지 않는다. 다음 실행이 처음부터 다시 만든다 |
| `checkpoint_state` | 그날과 전날의 호가 메시지 | lake_house: book_msg 표 | 메시지는 하나도 지우지 않는다. 정시마다 전체 호가를 넣되, 끊긴 구간에는 넣지 않는다 | 그 날짜를 확정하지 않는다. 다음 실행이 처음부터 다시 만든다 |
| `dedup_events` | 그날과 전날의 체결 메시지 | lake_house: trade 표 | 같은 체결 ID는 한 행만, 먼저 받은 것을 남긴다 | 그 날짜를 확정하지 않는다. 다음 실행이 처음부터 다시 만든다 |
| `sparse_update` | 그날의 시세 메시지 | lake_house: ticker 표 | 메시지마다 한 행. 오지 않은 항목은 0이 아니라 NULL(바뀌지 않음)이다 | 그 날짜를 확정하지 않는다. 다음 실행이 처음부터 다시 만든다 |
| `commit_gaps` | 끊김, 순번 누락, 해석 실패, 수집기 중단 기록 | lake_house: gap 표 | 다른 표를 모두 쓴 뒤 맨 마지막에 놓는다. gap 파일이 있으면 완성된 날짜다 | 그 날짜를 확정하지 않는다. 다음 실행이 처음부터 다시 만든다 |
| `verify_raw` | 최근 9일의 확정된 raw_data 중 새로 생기거나 바뀐 날짜 | 파일별 기록 수, 체크섬, 해석 오류 | 모든 파일이 끝까지 풀리고 오류가 0이다 | 파일을 고치지 않는다. 사람이 원인을 확인한다 |
| `audit_tables` | raw_data, verify_raw의 결과, lake_house의 표 | 날짜별 감사 결과(clean, fail, not_audited) | 목록과 체크섬이 맞고, 표의 열이 약속과 같고, 행의 출처가 실제로 있다. 근거가 없으면 clean이 아니다 | 파일을 고치지 않는다. 사람이 원인을 확인한 뒤 표를 다시 만든다 |

## 상태

- FAIL: 작업이 실패를 기록했거나 위 시간 안에 결과가 없다.
- WARN: 성공했지만 값이 위 범위를 벗어났거나, 60초를 넘고 7일 중앙값의 3배보다 오래 걸렸다.
- SKIPPED: 같은 실행의 다른 작업이나 프로그램 자체가 실패해서 끝내지 못했다. 할 일이 없던 작업은 앞 결과를 그대로 둔다.
- OK: 나머지.
