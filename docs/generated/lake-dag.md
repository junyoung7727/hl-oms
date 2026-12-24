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

- FAIL: 작업이 실패를 기록했거나 위 시간 안에 결과가 없다.
- WARN: 성공했지만 값이 위 범위를 벗어났거나, 60초를 넘고 7일 중앙값의 3배보다 오래 걸렸다.
- SKIPPED: 같은 실행의 다른 작업이나 프로그램 자체가 실패해서 끝내지 못했다. 할 일이 없던 작업은 앞 결과를 그대로 둔다.
- OK: 나머지.
