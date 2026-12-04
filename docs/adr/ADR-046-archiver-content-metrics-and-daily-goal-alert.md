# ADR-046 아카이버가 날짜마다 내용 지표를 올린다; 하루 목표 알림 LakeDailyIncomplete

상태: 채택 (2026-12-05).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §3, §4, §7, §9, §12.4, §12.10, §12.11; [docs/operations/md-archiver.md](../operations/md-archiver.md) §1, §2, §3. 앞선 결정: [ADR-020](ADR-020-md-archiver-input-rules.md)(아카이버의 입력 규칙), [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사, 지표 목록), [ADR-044](ADR-044-market-data-dashboards-health-and-data.md)(D2·D5와 규모 규칙 G11), [ADR-045](ADR-045-daily-job-metrics-and-pipeline-dashboard.md)(일일 작업 지표와 D6). 소유자 지시: "빈곳 다 채워주셈"(2026-12-05 00:24 KST, DM; 스펙 `.scratch/obs-lake-content/spec.md`).

## 1. 문제와 발생 가능한 실패

- 어제 데이터가 정리본(L1)까지 갔는지 알려 주는 것이 없었다. 2026-12-05에 L1은 2026-12-02까지만 있었고 어느 패널도 그것을 보이지 않았다(스펙의 측정). 최상위 목표 "어제(UTC 날짜) 데이터가 11:30 KST까지 L1에 있고 감사됨"에 패널도 알림도 없었다.
- 한 날짜의 내용이 보통의 날과 같은지 볼 수 없었다. 아카이버는 날짜를 확정할 때 표별 행 수, 종류별 gap 행 수, 짝 없이 버린 체결 행을 알지만(`crates/md-archiver/src/run.rs`) 로그에만 남겼다. 중복으로 뺀 체결 행과 `parse_error` 행(거래소가 형식을 바꾼 신호)은 어디에도 수로 남지 않았다.
- qdp 감사의 `lake_audit_*`(계약 `contracts/lake/xrepo/metrics.json`)는 파일이 온전한지를 말하지 하루가 보통인지를 말하지 않는다.
- 수집 중의 형식 변화(메시지 크기)와 종목의 평소 스프레드도 기준선이 없었다.

## 2. 일반적으로 만족해야 하는 성질

- 날짜마다 내용의 사실(행 수, 빈 구간 종류, 중복, 원본 크기, 가격 폭, 뒤집힌 호가)이 그 날짜의 시각에 한 줄씩 남아 앞 날들과 견줄 수 있다.
- 지표를 보내지 못해도 이미 확정한 날짜는 그대로이고, 실행은 실패로 끝나 `DailyJobFailed`가 울린다. 보내지 못한 날짜의 지표는 다음 실행이 같은 시각으로 다시 보낸다. 플래그가 없으면 아무 데도 보내지 않는다.
- 루프백에만 보낸다. 아카이버 단위의 네트워크는 루프백뿐이다.
- 어제 날짜가 12:00 KST까지 L1에 없으면 알림이 온다(거래소마다).
- 화면은 종목 수와 함께 커지지 않는다(ADR-044 G11).

## 3. 제약

| 사실 | 출처 |
|---|---|
| 빌드는 날짜를 확정할 때 파일별 행 수, 종류별 gap 행 수(`gap_rows_by_kind`, 있는 종류만), 짝 없는 버림을 안다. 체결의 중복 제거는 `replay_trades`의 `drop_rows`에서 한다. 호가는 `OrderBook`으로 다시 맞추므로 최우선 매수·매도를 안다 | `crates/md-archiver/src/build.rs` |
| gap의 종류는 계약의 열거 11개다 | `contracts/lake/l1/gap.table.json` |
| VictoriaMetrics v1.157.0은 `POST /api/v1/import/prometheus`로 밀리초 시각이 붙은 지난 날짜(2026-01)의 표본을 받는다(보관 기간 안). 같은 시각의 표본을 다시 보내면 중복을 지우지 않고 둘 다 둔다(`-dedup.minScrapeInterval` 없음); `last_over_time`은 나중에 넣은 값을 돌려줬다 | 이 PC의 임시 VictoriaMetrics v1.157.0(2026-12-05, 가정 A-29) |
| 운영 VictoriaMetrics의 `md_spread_bp`는 10초마다 한 점(종목 둘, 하루 8 640점) | 운영 VictoriaMetrics 읽기 전용 질의(2026-12-05, `count_over_time(md_spread_bp{symbol="BTCUSDT"}[1h])` = 360) |
| 아카이버 단위에는 네트워크 규칙이 없었다 | `deploy/observability/systemd/md-archiver@.service` |

## 4. 필수 조건과 선택 조건

필수: 날짜별 내용 지표와 그 시각, 실행 끝의 "어디까지 만들었나"와 봉인됐지만 L1이 없는 날짜 수, 보내기 실패의 의미와 다시 보내기, 루프백만, 하루 목표 알림과 그 시험, D6의 단계별 신선도와 날짜별 내용, D2의 메시지 크기 기준선, D5의 스프레드 기준선, 지표 목록과 배치 검사. 선택: 날짜 라벨(쓰지 않음), 체결가 외의 분포(호가 깊이 등).

## 5. 대안

- 가. 아카이버가 날짜를 확정한 뒤 그 날짜의 사실을 루프백 VictoriaMetrics에 직접 올린다(표본 시각 = 그 UTC 날짜의 끝).
- 나. 아카이버가 날짜마다 사실을 JSON 파일로 레이크에 남기고, 다른 작업(감사 스크립트나 새 단위)이 읽어 올린다.
- 다. qdp 감사기가 L1을 읽어 내용 지표를 낸다.
- 라. 날짜를 라벨(`date="…"`)로 달아 지금 시각으로 올린다.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 빌드가 이미 센 값(중복, 뒤집힌 호가는 L1에서 다시 셀 수 없음); 부품이 늘지 않음; 날짜마다 한 점이라 `offset`·`*_over_time`으로 앞 날과 견줌 | 보내지 못한 날짜는 다음 `--vm` 실행이 대기 파일에서 다시 보낼 때까지 빔; 같은 시각을 다시 보내면 중복 표본(A-29) | 모듈 하나, 단위 세 줄 |
| 나 | 보내기 실패와 확정이 완전히 떨어짐; 다시 보내기 쉬움 | 레이크의 새 저장 모양(계약 밖); 읽어 올릴 부품이 하나 더 | 파일 모양, 읽는 쪽, 검사 |
| 다 | L1을 바깥에서 봄 | 다른 저장소(범위 밖); 중복·뒤집힌 호가를 모름 | qdp 변경 |
| 라 | 날짜가 라벨로 분명 | 날짜마다 새 계열(1년에 365배); `offset` 비교가 안 됨 | 같음 |

## 7. 선택과 이유

가. 중복과 뒤집힌 호가는 빌드 안에서만 셀 수 있고, 날짜마다 한 점(날짜 끝 시각)이면 계열 수가 늘지 않으면서 막대와 7일 중앙값을 그릴 수 있다. 나는 날짜마다 계약 밖의 사실 파일과 그것을 읽어 올리는 부품을 더하고(가의 대기 파일은 보내지 못한 묶음만, 잠금 파일 옆에 둔다), 다는 범위 밖이며, 라는 계열이 날짜마다 는다.

- 구현 위치: `crates/md-archiver/src/metrics.rs`(줄 만들기, 보내기, `Vm::parse`), `src/build.rs`(`Built`의 `l0_bytes_by_channel`, `trade_dup_rows`, `crossed_book_rows`, `trade_px`; `Facts`; `BookReplay::count_crossed`), `src/run.rs`(먼저 대기 파일, 날짜마다, 실행 끝에 보내기, 실패의 종료 코드와 문장), `src/bin/md-archiver.rs`(`--vm`), `deploy/observability/systemd/md-archiver@.service`, `vmalert/metrics/lake.rules.json`(`LakeDailyIncomplete`), `vmalert/metrics/market-data.rules.json`(그룹 `market-data-baseline`), 대시보드 D2·D5·D6, `metrics.toml`, 배치 검사(`units.rs` U26, `rules.rs` R6, `grafana.rs` G8·G11, `expr.rs` R4의 `quantile_over_time`, `tree.rs`).
- 명령 줄: `md-archiver run … --vm 127.0.0.1:<port>`. 루프백 주소와 포트만(아니면 종료 코드 2, 아무것도 쓰지 않음). 없으면 아무 데도 보내지 않는다(시험과 손 실행). 단위는 `--vm 127.0.0.1:8428`이고 `IPAddressDeny=any`, `IPAddressAllow=localhost`(U26이 고정).
- 날짜마다(확정 뒤, 표본 시각 = 날짜 + 1일 − 1 ms, 날짜 라벨 없음, 라벨 `venue`와 아래):
  - `lake_l1_rows{table}`: 표 다섯 모두(없으면 0).
  - `lake_l1_gap_rows{kind}`: 계약의 종류 열한 개 모두(없으면 0: 사라진 종류가 0으로 보임). `parse_error`가 형식 변화의 신호다.
  - `lake_l1_dup_rows{table}`: 표 다섯 모두. 중복을 빼는 표는 `trade`뿐이고 그 날짜에서 뺀 행 수, 나머지는 0.
  - `lake_l1_unattributed_trade_drops`.
  - `lake_l0_date_bytes{channel}`: 그 날짜에 읽은 L0 파일의 디스크 바이트(매니페스트의 크기)를 채널별로; 세션 파일은 `channel="_session"`.
  - `lake_l1_trades{market,symbol}`과 `lake_l1_trade_px_range_bp{market,symbol}`: 체결 채널의 토픽마다 그 날짜의 행 수와 (최고 − 최저) / 중앙값 × 10 000(가격 = `px × 10^px_exp`, 짝수 개면 가운데 둘의 평균). 행이 없으면 행 수 0, 폭은 보내지 않음.
  - `lake_l1_crossed_book_rows`: 그 날짜의 호가 행 중, 따르는 연결의 책에 적용한 뒤 최우선 매수 ≥ 최우선 매도인 행 수(같은 지수의 정수 가격 비교, R9). 다른 연결의 행처럼 책을 바꾸지 않은 행은 세지 않는다.
- 실행 끝에(표본 시각 = 실행의 `now_ns`, 보통 벽시계): `lake_l1_built_through_ts` = L1(gap 파일)이 있는 가장 최근 날짜의 끝(다음 날 00:00 UTC, 유닉스 초; L1이 하나도 없으면 보내지 않음), `lake_archiver_waiting_dates` = 일별 봉인이 끝났는데 L1(gap 파일)이 없는 날짜 수(실행 끝에 L0가 있는 날짜마다 다시 봄). 자기 봉인을 기다리는 날짜(실행 시각의 오늘 등)는 세지 않으므로 보통 0이고, 앞 날짜의 봉인을 기다리는 봉인된 날짜나 실패로 남은 날짜가 있으면 1 이상이다. 만든 날짜가 없어도 보내므로 값이 늘 새롭다.
- 보내기: 묶음마다 POST 한 번(`Content-Type: text/plain`), 2xx만 성공, 시도 넷·2초 간격·시도마다 5초·모두 30초(판단(모델 아님), ADR-045와 같음). 실패해도 확정은 그대로이고 다음 날짜로 간다. 모든 날짜(와 보존 정리) 뒤 하나라도 실패했으면 종료 코드 1, 문장에 날짜와 "the next run with --vm pushes the date batches waiting in <대기 파일>". 그 전에 다른 오류(디스크 하한, 빌드, 확정, 보존 정리)로 끝나면 그 오류의 문장 뒤에 받지 않은 날짜를 덧붙인다("also, VictoriaMetrics did not take metrics …"). 최악의 추가 시간은 대기 파일에 30초, 날짜마다 30초(단위 시간 한도 6시간 안).
- 다시 보내기(스펙 1의 "a re-run pushes again"): 받지 않은 날짜의 묶음(이미 시각이 박힌 글)을 `crypto/l1/.md-archiver-<venue>.metrics-pending`에 둔다. 잠금 파일 `.md-archiver-<venue>.lock` 옆의 계약 밖 파일이고, 묶음마다 `# md-archiver date <날짜>` 줄 뒤에 그 묶음 그대로다. 쓰기는 확정처럼 `.tmp`에 쓰고 fsync, 이름 바꾸기, 폴더 fsync이고 남은 묶음이 없으면 지운다. `--vm`이 있는 모든 실행(보통 실행과 `--rebuild`)은 잠금을 잡은 뒤 가장 먼저 대기 묶음을 오래된 날짜부터 같은 바이트로 보내고, 받은 것은 지우고 남은 것은 둔다. 하나를 받지 않으면 나머지는 시도하지 않고 둔다(VictoriaMetrics가 죽었으면 대기 날짜가 많아도 실행마다 30초). 남은 것이 있으면 실행은 종료 코드 1이다. `--rebuild`가 대기 날짜를 다시 보내 받으면 그 날짜를 대기에서 지운다. 대기 파일이 이 모양이 아니면 그대로 두고 종료 코드 1(사람이 보고 지움). 시험: `a_push_not_taken_keeps_the_commits_and_fails_the_run`(500 다음 죽은 주소: 종료 코드 1, 대기 파일 있음; 다음 보통 실행이 깨끗한 실행과 같은 묶음을 같은 순서로 보내고 종료 코드 0, 대기 파일 없음; 셋째 실행은 실행 끝 묶음만), `an_early_error_names_the_dates_not_pushed`, `a_pending_file_that_cannot_be_read_is_left_and_fails_the_run`, `the_pending_file_holds_the_batches_as_written`.
- 메모리: 체결 토픽마다 그 날짜 행 수만큼의 `f64`(행당 8바이트)를 잠깐 더 쓴다. 체결 행 자체가 이미 메모리에 있다(행당 수백 바이트). 다른 지표는 합계뿐이다.
- 시계: 날짜의 표본 시각은 날짜에서 나오고 시계를 읽지 않는다. 실행 끝의 시각은 `now_ns`(시계가 뒤로 가면 그만큼 앞선 시각으로 저장). 재시도 한도는 단조 시계.
- obs-push의 `vm_line`은 `/api/v1/import`의 JSON 줄이고 tokio 송신 스레드를 쓴다. 한 번 도는 일괄 작업이라 `daily-job-alert`처럼 막히는 요청 하나로 Prometheus 글 형식을 보낸다. 라벨 값의 `\`, `"`, 줄바꿈은 이스케이프한다(종목과 채널은 L0 경로에서 옴).
- 계열 수(판단(모델 아님), 측정 안 함): 거래소마다 표 5 + gap 11 + 중복 5 + 1 + 채널 수(이 PC 4~5) + 뒤집힌 호가 1 + 실행 2, 그리고 (시장, 종목)마다 2. 종목 500개면 약 1 030 계열.
- 하루 목표 알림 `LakeDailyIncomplete`(P2, `lake.rules.json` 그룹 `lake-audit`, 거래소마다 하나, R6): `time() - max by (venue) (last_over_time(lake_l1_built_through_ts{venue="<v>"}[3d])) > 97200 or absent_over_time(lake_l1_built_through_ts{venue="<v>"}[3d])`. 어제가 L1에 있으면 값은 오늘 00:00 UTC라 나이가 24시간 안이고, 어제가 없으면 03:00 UTC(12:00 KST)에 27시간(97 200초)을 넘는다. 3일 동안 값이 없어도 울린다(설치 전에는 울린다: §8). 목표의 감사 쪽은 `LakeAuditStale`·`LakeAuditFailed`가 맡는다. 경로는 `telegram-p2`, 새 억제 규칙 없음.
- 기록 규칙(그룹 `market-data-baseline`, 5분, 판단(모델 아님)): `md_bytes_per_msg` = `sum by (venue, market, channel) (sum_over_time(md_bytes[5m])) / sum by (venue, market, channel) (sum_over_time(md_msgs[5m]))`(`md_msgs`·`md_bytes`는 카운터가 아니라 내보낼 때마다 0으로 되돌리는 주기별 값이라 `rate()`가 아니라 `sum_over_time`, D2의 다른 패널과 같다), `md_bytes_per_msg:median7d` = `quantile_over_time(0.5, md_bytes_per_msg[7d])`, `md_spread_bp:median1d` = `quantile_over_time(0.5, md_spread_bp[1d])`. 알림은 없다. 스프레드 중앙값은 종목마다 하루 8 640점을 5분마다 읽는다(종목 500개면 평가마다 약 430만 점, 판단(모델 아님)).
- D6: **흐름** 행에 글 아래 통계 다섯: "어제 데이터 완료"(`(time() - <built through> < bool 86400) * (<마지막 감사> > bool <built through>)`, 1 = 완료 초록, 0 = 아직 주황), 수집기 마지막 신호, 파일 마감이 밀린 시간, L1이 만들어진 마지막 날짜(`<built through> * 1000 - 1`, 단위 `time:YYYY-MM-DD`), 마지막 감사 뒤. 새 행 **내용 (날짜별)**: 표별 행 수 막대와 7일 중앙값 점선(로그 축), 행 수 / 7일 중앙값(0보다 큰 중앙값만), 날짜별 L0 크기(채널별 쌓음), 중복으로 뺀 체결 행과 짝 없는 버림, 빈 구간 기록(종류별 쌓음, `parse_error` 빨강), 뒤집힌 호가, 가격 폭이 큰 종목 20개 표(`topk(20, …)` 순간 질의 셋: 폭, 7일 중앙값의 몇 배, 체결 수; `merge`). 막대는 `last_over_time(x[1d] offset -1d)`로 날짜가 시작하는 시각에 그 날짜의 값이 서고(ADR-045의 하루치 양과 같음), 그래서 그 막대의 앞 7일 중앙값은 `quantile_over_time(0.5, x[7d])`(offset 없음)이다. 순간 질의인 표만 스펙의 `[7d] offset 1d`를 쓴다(지금 = 최근 날짜 + 1일 남짓).
- D2: "메시지 하나의 평균 크기 (시장·채널별)"(지금 값과 `md_bytes_per_msg:median7d` 점선). D5: "평소보다 가격 차이가 벌어진 종목 20개"(`topk(20, md_spread_bp{…} / (md_spread_bp:median1d{…} > 0))`, 표, 순간 질의; 중앙값 0은 무한대 대신 빠짐); 첫 줄의 표 넷은 너비 6씩.
- 배치 검사: U26(아카이버의 `--vm`이 정확히 `127.0.0.1:8428` 한 번, `IPAddressDeny=any`, `IPAddressAllow=localhost`), R6(`LakeDailyIncomplete`가 거래소마다 정해진 식·그룹·등급), R4(`quantile_over_time` 허용), G11(D6에도 규모 규칙), G8(D6의 "어제 데이터 완료"가 알림의 나이 항을, "L1이 만들어진 마지막 날짜"가 그 계열과 창을 읽음), R2(지표 열 줄의 출처 `crates/md-archiver/src/metrics.rs`).

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: 실행 중의 진행 지표. 레이크에 계약 밖 파일 하나가 더 생긴다(대기 파일, 보내지 못한 동안만).
- 위험: 대기 묶음을 VictoriaMetrics가 저장했는데 답이 오지 않으면(시간 초과) 다음 실행이 또 보내 같은 시각의 표본이 둘이 된다(A-29). 대기 파일을 쓰지 못하면 문장이 그렇게 말하고, 그 날짜는 `--rebuild D..D --vm`이 다시 보낸다.
- 위험: 같은 날짜를 다시 보내면(`--rebuild`) VictoriaMetrics가 같은 시각의 표본을 둘 다 둔다(A-29). 값이 같으면 막대·최근 값은 그대로이고 그 날짜가 다음 7일의 중앙값에 두 번 들어간다. 파서를 고쳐 값이 바뀌면 막대는 나중 값을 보였다(A-29의 관찰, 보장 아님). 바꾸려면 VictoriaMetrics의 `-dedup.minScrapeInterval`(모든 지표에 적용, 소유자 결정)이다.
- 위험: 아카이버 설치 전이나 `--vm` 없이 돌면 `LakeDailyIncomplete`가 3일 뒤부터 울린다(값 없음). 설치(X1)에서 아카이버를 한 번 돌리면 풀린다.
- 위험: 7일 중앙값과 50%·150% 선, 하루 스프레드 창은 판단(모델 아님)이다. 처음 7일은 비교할 날이 모자라다. 알림은 `LakeDailyIncomplete` 하나다.
- 위험: 메시지 크기 기준선은 수집기의 `md_bytes`·`md_msgs`(연결별 카운터)의 비율이라 거래소의 압축·묶음 방식이 바뀌어도 뛴다(형식 변화와 구분하지 못함).
- 위험: qdp 계약의 `reserved` 목록에 새 `lake_l1_*`·`lake_l0_date_bytes`·`lake_archiver_waiting_dates`가 없다. qdp가 같은 이름을 쓰면 R2b가 잡는다(이름 하나에 쓰는 쪽 하나).
- 소유자가 정할 것: 기본값으로 정한 것 — 종목 지표에 `market` 라벨을 더함(같은 종목 이름이 시장마다 있으면 같은 시각에 표본 둘이 겹쳐 하나를 잃으므로), 세션 파일의 채널 이름 `_session`, 대기 파일의 자리와 모양(위 §7). 설치(X1) 뒤 아카이버 실행 한 번으로 D6 흐름·내용 행이 차는지 본다.

## 9. 근거

- 시험(`crates/md-archiver/tests/metrics.rs`, loopback `http-fake`가 VictoriaMetrics): `a_built_date_is_pushed_at_its_end_with_its_content`(합성 날짜: 표별 행 수와 gap 종류별 수를 확정한 파일에서 다시 읽어 견줌, 중복 2, 뒤집힌 호가 3(같은 가격 하나, 새 스냅숏 하나 포함, 다른 연결의 행은 세지 않음), 폭 300/42 025 × 10 000 bp, 체결 6, 채널별 디스크 바이트, 날짜 끝 시각, 실행 끝의 두 값), `each_golden_date_then_the_run_and_a_rebuild_pushes_the_same`(골든 레이크 세 날짜의 시각, `--rebuild`가 같은 표본, 만들 것이 없는 실행도 실행 끝 값을 보냄), `a_push_not_taken_keeps_the_commits_and_fails_the_run`(500과 죽은 주소: 종료 코드 1, 세 날짜 모두 확정, 묶음마다 두 번 시도, 다음 보통 실행이 받아들여진 실행과 같은 묶음), `an_early_error_names_the_dates_not_pushed`(받지 않은 날짜 뒤 디스크 하한: 문장에 둘 다, 다음 실행이 그 날짜부터), `a_pending_file_that_cannot_be_read_is_left_and_fails_the_run`, `the_pending_file_holds_the_batches_as_written`, `the_waiting_dates_are_those_sealed_and_not_built`(오늘이 열려 있으면 0, 앞 날짜의 봉인을 기다리는 봉인된 날짜가 있으면 1), `without_vm_nothing_is_pushed`, `the_cli_pushes_to_a_loopback_vm_only`(루프백 아닌 주소 종료 코드 2·아무것도 쓰지 않음). 단위 시험 `metrics::tests::*`(루프백, 이스케이프, 날짜 끝, 계약의 종류 11, 중앙값과 폭).
- 배치 검사: `units::the_archiver_pushes_its_metrics_to_the_loopback_vm_only`, `rules::every_configured_venue_has_a_daily_incomplete_rule`, `grafana::the_pipeline_goal_reads_what_the_daily_alert_reads`, `grafana::the_pipeline_content_rows_do_not_grow_with_the_symbols`. vmalert-tool v1.157.0(`vmalert/tests/lake.test.json`): 어제가 없으면 02:59 UTC 안 울림·03:01 울림, 어제까지 있으면 다음 날 02:59까지 안 울림, 값이 없으면 울림; `market-data.test.json`: 두 중앙값 기록 규칙의 값.
- 손으로 한 변이(아카이버): 다른 연결 행의 뒤집힘 세기, `>=` → `>`, 중복 수 지움, 0인 종류 빼기, 보내기 실패 무시, 날짜 끝 1 ms 어긋남, 2xx 아닌 답 받아들임, 스냅숏 뒤 뒤집힘 세기 끔, 대기 묶음 보내기 끔, 받지 않은 날짜를 대기에 넣지 않음, 받은 대기 묶음을 지우지 않음, 이른 오류의 문장에서 날짜 뺌, 읽지 못한 대기 파일 무시, 기다리는 날짜 수를 건너뛴 날짜 수로 되돌림을 하나씩 넣으면 위 시험 중 하나가 실패한다. 스냅숏 쪽의 "책을 바꾸지 않은 행" 분기는 시험이 없다(다른 연결이 넘겨받지 않은 두 번째 스냅숏을 만드는 합성 시나리오가 없음). 알림의 문턱 97 200 → 100 800은 vmalert-tool 시험이 잡는다.
- 실제 값(이 PC, 2026-12-05): 빌드한 `md-archiver`를 골든 레이크 사본과 임시 VictoriaMetrics v1.157.0에 대고 돌려 열 이름이 저장되고, D6의 새 식이 날짜마다 막대(그 날짜가 시작하는 시각), 앞 7일 중앙값, "완료" 1, 마지막 날짜 2026-01-05를 돌려줌을 봤다. 운영 VictoriaMetrics(읽기 전용)에서 새 식이 모두 `success`이고, 수집기·봉인·감사 통계와 D2의 메시지 크기는 값이 있다(아카이버 지표와 기록 규칙은 설치 전이라 없음).

## 10. 재검토 조건

- 빌드가 만드는 표나 gap 종류가 바뀔 때(계약의 열거를 읽으므로 이름은 따라감, 패널 설명은 고침).
- 종목 수가 계열 수 판단을 측정으로 바꿀 만큼 늘었을 때, 거래소를 더할 때(R6이 알림을 요구).
- VictoriaMetrics의 중복 처리(`-dedup.minScrapeInterval`)를 정할 때(A-29).
- 기준선 창(7일, 하루)과 50%·150% 판단을 측정으로 바꿀 만큼 날짜가 쌓였을 때.
