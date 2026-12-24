# ADR-051 레이크 DAG를 코드에서 만들고 작업마다 결과를 남긴다

상태: 채택 (2026-12-24).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §11, §12.12. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일), [ADR-045](ADR-045-daily-job-metrics-and-pipeline-dashboard.md)(작업 단위의 결과), [ADR-046](ADR-046-archiver-content-metrics-and-daily-goal-alert.md)(아카이버의 지표). 소유자 지시(2026-12-24): DAG 그림을 코드에서 자동으로 만들고, 기준, CI, DAG 순서로 개발한다.

## 1. 문제

- `daily_job_*`는 프로그램이 실패했다는 것만 말한다. 봉인의 시간·날짜 작업, 아카이버의 다섯 작업, 감사의 두 작업 가운데 어디서 멈췄는지는 로그를 읽어야 안다.
- 행 수로 짐작하면(최근 3일 안에 행이 있으면 정상) 오늘 실패해도 3일 동안 정상으로 보인다.
- 손으로 그린 DAG는 코드가 바뀌면 틀린다.
- 규칙 시험(`vmalert-tool unittest`)은 사람이 손으로만 돌렸다.

## 2. 대안

- 가. 작업 표를 Rust 코드에 두고, 프로그램은 그 열거형으로 결과를 남기며, 규칙·화면·문서를 거기서 만든다.
- 나. Airflow나 Dagster로 작업을 옮긴다.
- 다. 화면을 손으로 그리고 행 수로 상태를 짐작한다(지금까지).

## 3. 선택과 이유

가. 표에 없는 작업은 컴파일되지 않고, 표에 있는 작업은 반드시 그려진다. 나는 서버 한 대의 배치 셋에 스케줄러와 DB와 워커를 더하고, 아카이버의 작업들은 한 번 읽는 동안 메모리를 나눠 쓰므로 프로세스로 쪼개면 다시 읽어야 한다. 다는 §1의 문제를 남긴다.

- 작업 표와 기록: `crates/lake-dag/src/lib.rs`(`Task`, `Job`, `Recorder`). 보내기(`push`)는 아카이버의 것을 옮겨 봉인과 함께 쓴다.
- 결과는 실행 끝에 한 번 보낸다. 표본 시각은 실행이 끝난 시각이다. 걸린 시간은 steady clock이고, 아카이버에서는 스레드 시간의 합이다. OK가 아니면 시간과 양을 보내지 않는다.
- 여러 날짜를 만든 실행은 마지막 날짜의 결과를 남긴다. 만들 것이 없으면 앞 결과를 그대로 둔다. 봉인은 할 일이 없던 작업을 `lake_task_idle_ts`로 알린다: 이것이 없으면 같은 실행의 다른 실패가 그 작업의 중단으로 읽힌다. 잡힌 파일 때문에 아무 시간도 봉인하지 못한 실행은 OK를 남기지 않는다.
- 보내지 못하면: 아카이버는 다른 지표처럼 종료 코드 1이고 결과는 대기 파일에서 다음 실행을 기다린다. 봉인과 감사는 로그만 남기고 종료 코드는 그대로다.
- 판정은 규칙이 한다(생성된 `lake-dag.rules.json`). 기준은 [docs/generated/lake-dag.md](../generated/lake-dag.md).
- 수집기의 메시지 경로에는 아무것도 더하지 않는다. `stream_ingest`는 이미 있는 하트비트로 판정한다.
- CI: `xtask docs`의 결과가 커밋과 다르면 실패하고, `rules` 작업이 규칙 파일마다 시험을 돌린다(고정한 판과 SHA-256).

## 4. 남은 위험

- `reference_ingest`는 아카이버가 만든 가장 새 날짜에 기준 데이터가 있는지로 판정한다. 지금 멈춘 것은 다음 날 보인다. 바로 보려면 수집기에 게이지 하나가 필요하다.
- 메모리 상한으로 죽은 실행은 작업별 결과를 남기지 못한다. 프로그램은 FAIL, 작업은 SKIPPED가 된다.
- 첫 읽기(모든 작업이 나눠 쓰는 단계)에서 난 오류는 어느 작업의 것도 아니다: 프로그램은 FAIL, 다섯 작업은 SKIPPED다.
- 봉인과 감사의 결과는 VictoriaMetrics가 멈춘 동안 사라진다. 봉인은 다음 시간에, 감사는 다음 날 다시 남긴다.
- WARN의 3배와 60초는 판단(모델 아님)이다. 새 알림은 없다: `DailyJobFailed`가 그대로 알린다.
- vmalert-metrics가 멈추면 새 상태가 나오지 않아 D7이 FAIL로 보인다. 알림은 오지 않는다(`Watchdog`의 몫).

## 5. 근거

- 규칙: `vmalert/tests/lake-dag.test.json`(정상, 실패, 건너뜀, 죽은 실행, 안 돎, 만들 것 없음, 적은·많은 행, 느림, 60초 아래의 느림).
- 기록: `crates/lake-dag`의 시험, `md-archiver/tests/metrics.rs`의 `a_built_date_records_its_five_tasks_with_their_rows`(그린 순서가 실제 시작 순서), `a_failed_build_names_one_task_and_skips_the_rest`(디스크 검사를 한 번씩 뒤로 미루며 멈춤), `md-collector/tests/seal_alert.rs`의 `a_seal_records_its_tasks_and_a_dead_vm_does_not_fail_it`.
- 배치 검사: U12(감사 스크립트), U26(봉인의 `--vm`), G8(D7), R2b(같은 작업의 규칙 둘).
- 행 수 3배: 2026-12-04~12-24의 체결 행 수에서 가장 조용한 온전한 날이 7일 중앙값의 약 0.4배였다.

## 6. 재검토 조건

- 서버가 여럿이 되거나, 작업을 화면에서 다시 돌려야 하거나, 배치가 열 개를 넘을 때(대안 나).
- `data_mart` 작업이 생길 때: 표에 더하면 화면에 나온다.
