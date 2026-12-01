# ADR-041 읽는 쪽은 봉인의 첫 시간을 봉인 기록에서 안다

상태: 채택 (2026-12-01).

설계 문서: `.scratch/md-first-hour/spec.md`. 앞선 결정: [ADR-020](ADR-020-md-archiver-input-rules.md)(아카이버의 입력 규칙).

## 1. 문제와 발생 가능한 실패

- 봉인(`md-lake seal --first-hour`)은 첫 시간(F7) 앞의 시간을 봉인하지 않는다. 수집기가 정시가 아닌 때 처음 시작하면 그 시간의 열린 파일은 `crypto/l0/_open/`에 영원히 남는다. 일별 봉인은 그 파일을 건너뛰고 날짜를 봉인한다(`crates/md-lake/src/dayseal.rs`의 조건 1).
- 첫 시간을 모르는 읽는 쪽이 둘 있었다. `md-archiver`의 `date_state`는 `_open/…/date=D` 아래의 파일 하나로 D를 "봉인 전"으로 두었고, D+1은 "전날이 봉인 전"으로 기다렸다. 그래서 어떤 날짜의 L1도 만들어지지 않았다. `lake_seal_lag_hours`(`unsealed_hours`)는 같은 시간을 봉인되지 않은 시간으로 세어, 모든 시간이 봉인됐는데도 약 58시간을 보고하고 `LakeSealLag`을 7일(되돌아보기) 동안 냈다.
- 발견: 소유자 PC의 24시간 시범(2026-11-29 ~ 12-01, main `654a2b8`). 수집기 시작 02:22:51 UTC, `--first-hour 2026-11-29T03`. 12-01 12:06 UTC 아카이버 실행 `{"built":0,"waiting":3}`.

## 2. 일반적으로 만족해야 하는 성질

- 봉인되지 않을 시간이 날짜의 L1이나 봉인 지연을 막지 않는다.
- 봉인될 시간(첫 시간부터)이 끝나지 않았으면 그 날짜는 지금처럼 기다리고 지연으로 센다.
- 읽는 쪽과 봉인이 첫 시간에 대해 서로 다른 값을 가질 수 없다.
- L0 바이트는 지우지 않는다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| 봉인은 첫 시간부터 닫힌 시간마다, 빈 시간도, 시간 순서로 봉인 기록을 쓴다. 첫 시간 앞의 시간에는 쓰지 않는다 | `crates/md-lake/src/seal.rs` `seal_hours`(첫 시간에서 시작), `.scratch/md-lake/spec.md` F7, 골든 `contracts/lake/golden/xrepo/seal_log/date=2026-01-01/hour=20.json`(`sources: []`) |
| 봉인은 한 시간을 건너뛰고 다음 시간으로 가지 않는다: 잠긴 파일이면 그 시간에서 멈추고(`Waiting`), 오류면 돌아간다. 분류할 수 없는 레코드가 많으면 기록 없이 오류다 | `seal.rs` `seal_hours`, `seal_hour`, `SealError::Unroutable` |
| 봉인 기록을 지우는 코드는 없다 | `crates/`, `deploy/`, `tools/`에서 `_seal` 검색(이 결정의 커밋 기준) |
| 레이크 계약은 qdp의 바이트 사본이고 `_`로 시작하는 이름을 계약에 예약한다. 봉인 기록과 목록 줄의 스키마는 `additionalProperties: false`다 | `contracts/lake/VENDOR.toml`, `contracts/lake/l0/paths.json`, `contracts/lake/l0/seal_log_entry.schema.json`, `contracts/lake/xrepo/manifest_line.schema.json` |

## 4. 필수 조건과 선택 조건

필수: 읽는 쪽이 봉인의 `--first-hour`와 다를 수 있는 설정을 따로 받지 않는다. 저장 형식과 레이크 계약을 바꾸지 않거나, 바꾸면 qdp와 맞춘다. 첫 시간부터의 봉인되지 않은 시간은 그대로 기다리고 센다. 선택: 읽기 비용이 날짜 수에 비례해 커지지 않는다.

## 5. 대안

- A. 봉인 기록에서 안다: 거래소의 가장 이른 봉인 기록 시간이 첫 시간이다(`md_lake::seal::first_logged_hour`). 그 앞 시간의 열린 파일은 날짜에 속하지 않고 지연으로 세지 않는다. 봉인 기록이 하나도 없으면(봉인이 아직 한 번도 돌지 않음) 모든 열린 파일이 지금처럼 센다.
- B. 봉인이 새 파일(예: `_seal/venue=V/first_hour.json`)이나 목록 줄의 새 필드에 첫 시간을 쓴다.
- C. 읽는 쪽(아카이버, 수집기)에 `--first-hour` 설정을 더한다.
- D. 첫 시간 앞의 열린 파일을 다른 곳으로 옮긴다.
- E. 부분 첫 시간도 봉인한다(F7을 바꿈).

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| A | 저장 형식·계약 변경 없음; 봉인이 이미 쓰는 것만 읽음; 두 읽는 쪽이 같은 함수 | 운영자가 `--first-hour`를 이미 봉인한 시간보다 앞으로 옮기면, 그 사이 시간은 봉인이 처리할 때까지 첫 시간 앞으로 보인다(아래 8) | 함수 하나, 두 호출처 |
| B | 첫 시간이 명시적 | `_` 이름과 스키마는 qdp 계약이다: 계약 변경과 qdp 쪽 갱신이 필요(ADR-020이 같은 이유로 "완료" 파일을 버림) | 계약, 두 저장소 |
| C | 단순 | 두 설정이 어긋날 수 있다(명세가 금지) | 설정 둘, 배치 파일 |
| D | 읽는 쪽 변경 없음 | 모든 읽는 쪽과 감사가 새 위치를 알아야 함; 옮기는 동안의 중단 상태 | 계약, 봉인 |
| E | 37분의 데이터도 봉인 | 범위 밖(소유자 결정), 첫 시간 앞 시간의 일부만 있는 날 파일 | 봉인, 일별 봉인 |

## 7. 선택과 이유

A. 봉인은 첫 시간부터 한 시간도 건너뛰지 않고 순서대로 기록을 쓰므로, 첫 시간부터의 시간이 기록 없이 열린 파일을 가지면 그 뒤 시간에도 기록이 없다. 그래서 "가장 이른 봉인 기록보다 앞"은 "봉인이 결코 봉인하지 않을 시간"과 같다(운영자가 첫 시간을 앞으로 옮긴 경우 말고, 8). 가장 이른 기록은 봉인 자신이 레이크에 쓴 것이므로 두 번째 설정 값이 없다.

- `crates/md-lake/src/seal.rs` `first_logged_hour`: `_seal/venue=V`의 `date=` 폴더를 날짜 순으로 보고, 봉인 기록 이름(`hour=HH.json`, `L0Path::parse`)이 있는 첫 폴더의 가장 이른 시간. 없으면 `None`.
- `unsealed_hours`(`lake_seal_lag_hours`): 그 앞 시간을 빼고 센다. `None`이면 모든 시간을 센다: 한 번도 돌지 않은 봉인은 지연이다.
- `crates/md-archiver/src/input.rs` `date_state`: 그 앞 시간(`hour=HH` 폴더)의 열린 파일은 날짜에 속하지 않는다. 이름이 계약과 다른 폴더의 파일은 센다. 첫 시간 앞 시간만 있는 날짜는 L0 없음(`NoL0`)이 되어 다음 날짜의 전날 상태 없이 만들어진다(ADR-020 2번의 "D−1에 L0가 없으면"). 파일은 읽지도 지우지도 않는다(아카이버는 읽기 전용 Fs).
- 시험: `md-archiver/first_hour`의 여섯(`open_files_before_the_first_hour_do_not_block_l1`, `the_files_before_the_first_hour_stay`, `an_open_file_from_the_first_hour_on_still_waits`, `a_date_wholly_before_the_first_hour_does_not_block`, `without_a_seal_log_every_open_file_waits`, `an_open_file_in_a_misnamed_hour_folder_still_waits`), `md-lake/seal_lag_first_hour`의 넷(실제 봉인으로 만든 레이크: `an_hour_before_the_first_hour_is_no_lag`, `an_unsealed_hour_from_the_first_hour_on_still_counts`, `before_the_seals_first_run_every_open_hour_counts`, `the_first_logged_hour_is_the_earliest_seal_log`), 기존 `md-lake/unsealed`.

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 운영자가 `--first-hour`를 이미 봉인된 시간보다 앞으로 옮기면, 새 첫 시간과 옛 첫 시간 사이의 열린 시간은 봉인이 처리해 기록을 쓸 때까지 지연으로 세지 않는다. 봉인이 그 시간에서 멈추면 그 뒤에 닫히는 시간은 기록이 없어 지연으로 세므로 지연 경보는 늦게라도 난다. 그 사이 날짜가 이미 일별 봉인됐다면 아카이버는 그 시간 없이 L1을 만들 수 있다. 첫 시간을 앞으로 옮기는 운영은 이 결정이 다루지 않는다(F7은 첫 시간을 고정된 설정으로 둔다).
- 봉인 기록이 손으로 지워지거나 레이크가 일부만 복원되면 가장 이른 기록이 뒤로 갈 수 있다. 봉인된 시간의 열린 파일은 이미 지워졌으므로 그 앞의 남은 열린 파일만 빠진다.
- 첫 설치에서 봉인이 처음 돌기 전(첫 시간이 닫히고 다음 봉인 실행까지, 매시 5분 타이머면 1시간 남짓, 판단(모델 아님))에는 첫 시간 앞 시간이 지연으로 센다. `LakeSealLag` 문턱은 2시간이다(`deploy/observability/vmalert/metrics/lake.rules.json`).
- 소유자가 정할 것: 부분 첫 시간도 봉인할지(대안 E; 기본값: F7 유지). 바꾼다면 봉인의 첫 시간을 수집기의 첫 세션 시작이 든 시간으로 두면 되고, 이 결정의 읽는 쪽 규칙은 그대로 맞다(그 시간에도 봉인 기록이 생기므로).

## 9. 근거

- 발견: 위 1의 시범 실행.
- 빨간 시험: 첫 시험 커밋에서 `md-archiver/first_hour`의 셋과 `md-lake/seal_lag_first_hour`의 둘이 `654a2b8`의 읽는 쪽 코드로 실패했다(2026-01-01·01-02가 `hour=02` 열린 파일을 기다림; 시간 13을 봉인되지 않은 시간으로 셈).
- 변이: 비교 `>=`·`<`의 경계, `None`일 때의 동작, 폴더 이름 검사(두 자리, 0~23), `date=` 거르기, 첫 폴더에서 멈춤을 하나씩 바꾸면 위 시험 중 하나가 실패한다(구현 보고서).

## 10. 재검토 조건

- 봉인이 시간을 건너뛰거나 순서 없이 봉인하게 될 때(위 7의 전제가 깨짐).
- 봉인 기록을 지우는 보존 정리를 더할 때.
- qdp 계약이 첫 시간을 명시적으로 기록하게 될 때(대안 B).
- 부분 첫 시간을 봉인하기로 할 때(대안 E).
