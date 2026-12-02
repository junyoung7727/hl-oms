# ADR-044 시세 대시보드 둘: 수집 감시(D2)와 시세 데이터(D5), 종목 수에 맞춘 규칙

상태: 채택 (2026-12-03).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §1, §7, §12, §12.4, §12.7, §12.10. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일과 검사 G1~G9, D2·D3), [ADR-038](ADR-038-watcher-alerts-trading-dashboards.md)(D1·D4, G10). 소유자 지시: "앞으로 종목이 수백개가 될건데 시세 수집 대시보드는 이런 데이터 인사이트 부분하고 시스템 감시 대시보드를 명확히 나누셈"(2026-12-03 01:16 KST, DM; 스펙 `.scratch/obs-md-dashboards/spec.md`).

## 1. 문제와 발생 가능한 실패

- D2(`d2-market-data.json`, "D2 시세 수집: 어느 거래소·종목이 비거나 늦나")가 두 질문을 섞었다: 수집이 건강한가(메시지, 공백, 재연결, 지연, 멈춘 주제, 큐)와 시장이 어떤가(종목별 스프레드, 호가 깊이). 소유자는 호가 깊이 패널(`md_depth_qty`, `levels` 10과 50)을 "10단 책도 따로 받는다"로 읽었다. 섞여 있어 패널마다 무엇을 위한 것인지가 보이지 않았다.
- 설치된 수집기는 지금 종목 둘(BTCUSDT, ETHUSDT, linear)이다. 소유자는 수백 개를 계획한다. 종목마다 선 하나를 그리는 패널(`md_spread_bp{symbol=~"$symbol"}`에 `$symbol` = All)은 수백 개에서 읽을 수 없고 느리다. 감시 화면이 종목 수와 함께 커지면 장애 때 가장 필요한 화면이 가장 느리다.

## 2. 일반적으로 만족해야 하는 성질

- 감시 화면은 "어디가 비거나 늦나"에만 답하고, 그 크기(선·행의 수)는 종목 수와 함께 늘지 않는다. 종목은 가장 나쁜 몇 개로만 보인다.
- 알림을 받친 패널은 남는다. 알림이 시장 단위로 울려도 원인 종목을 화면에서 찾을 수 있다.
- 시세 데이터 화면은 모든 종목을 비교하는 표와, 고른 종목만 그리는 선을 나눈다.
- 호가 깊이가 무엇인지(한 스트림의 상위 N단 합, 단위) 화면이 말한다.
- 배치 검사가 이 규칙을 고정해, 종목별 패널이 감시 화면에 돌아오면 CI가 실패한다.

## 3. 제약

| 사실 | 출처 |
|---|---|
| 시세 지표 가운데 `md_spread_bp`, `md_mid_px`, `md_depth_qty`, `md_recv_lag_ms`, `md_gaps_total`, `md_reconnects_total`, `md_last_msg_age_s`에 `symbol` 라벨이 있고 `md_msgs`, `md_bytes`, `md_queue_bytes`, `md_collector_heartbeat_ts`에는 없다 | `deploy/observability/metrics.toml` |
| `md_depth_qty`는 `orderbook.50` 한 책에서 매수·매도마다 상위 10단과 50단의 수량 합(`levels` 10, 50)이다. 수량은 거래소의 수량 지수로 바꾼 값이다 | `crates/md-collector/src/telemetry.rs` `summary`; 이 PC의 VictoriaMetrics(2026-12-03): `md_depth_qty`의 `channel`은 모두 `orderbook.50` |
| 재연결은 끊긴 연결의 주제마다 하나씩 센다. 그래서 `sum by (venue, market) (increase(md_reconnects_total[10m]))`는 한 번 끊겨도 그 연결의 주제 수만큼 오른다 | `crates/md-collector/src/telemetry.rs` `event`(`Disconnected`), `deploy/observability/vmalert/metrics/market-data.rules.json` `MdReconnectsHigh` |
| 배치 검사의 식 검사기는 MetricsQL의 부분 집합이다(파서 아님). `on(…) group_left`를 읽고 `topk`를 허락했다. `bottomk`는 이 결정에서 더했다 | `crates/xtask/tests/deploy/expr.rs` |
| Grafana의 질의 변수는 `includeAll`이 켜져 있으면 "All"을 고를 수 있고, 그때 `=~"$symbol"`은 모든 종목이다 | Grafana 변수 설정, 기존 D2의 `symbol` 변수 |
| 범위 질의의 `topk(N, …)`는 단계마다 상위 N이라 시간 범위 전체로는 N보다 많은 계열을 그릴 수 있다. 순간 질의(`instant`)의 표는 N행이다 | MetricsQL `topk` 정의(단계별 평가) (추론, 측정 안 함) |
| 이 PC의 VictoriaMetrics에서 D2·D5의 모든 식과 변수가 `success`로 돌았다(종목 둘) | 2026-12-03 읽기 전용 질의, 구현 보고 |

## 4. 필수 조건과 선택 조건

필수: D2에서 종목 변수와 종목별 선을 없앰, 알림을 받친 패널과 G8의 `MdTopicsStale` 식 유지, 종목은 `topk` 표(N ≤ 20)로만, 새 D5(종목 변수에 All 없음, 모든 종목의 표, 고른 종목의 선), 설치 지도, 배치 검사(G8 목록, 새 규칙), 운영 문서. 선택: 호가 통화로 바꾼 깊이(종목끼리 비교), 수집 중인 주제 수.

## 5. 대안

- 가. D2를 감시만으로 줄이고 새 D5에 시세 데이터를 둔다. D2의 uid는 그대로.
- 나. D2 하나에 둘 다 두고 행(row)으로 나눈다.
- 다. 종목별 집계를 기록 규칙(recording rule)으로 미리 만든다.
- 라. 지금처럼 두고 종목 변수의 기본값만 한 종목으로 바꾼다.

## 6. 비교

| | 장점 | 실패 모드 | 비용 |
|---|---|---|---|
| 가 | 화면마다 질문 하나(D1~D4의 꼴); 감시 화면이 종목 수와 함께 커지지 않음; uid가 같아 링크와 G8이 그대로 | 대시보드가 하나 늚; 시세를 보려면 화면을 옮김 | 대시보드 하나, 설치 줄 하나, 검사 규칙 하나 |
| 나 | 파일 하나 | 같은 화면이 두 질문에 답함(소유자가 지적한 혼동이 그대로); 접힌 행도 변수는 화면 전체에 걸림 | 작음 |
| 다 | 질의가 빠름 | 스펙이 범위 밖으로 정함(새 지표·기록 규칙 없음); 종목 수만큼 기록 계열이 늚 | 규칙, 지표 목록, 시험 |
| 라 | 바꿀 것이 거의 없음 | 사람이 All을 고르면 수백 개 선; 섞임은 그대로 | 작음 |

## 7. 선택과 이유

가. 소유자 지시가 둘을 나누라는 것이고, 나와 라는 섞임을 남긴다. 다는 스펙의 범위 밖이다. D2의 uid `d2-market-data`는 그대로 두어 링크와 G8의 `MdTopicsStale` 고정이 바뀌지 않는다.

- 규모 규칙(배치 검사 G11): D2에는 종목 위의 변수(이름이 `symbol`이거나 `label_values(…, symbol)`)가 없다. D2의 VictoriaMetrics 식마다, 지표 목록에서 `symbol` 라벨을 가진 지표의 선택자는 그것을 버리는 집계(`by (…)`에 `symbol`이 없음, `without (…)`에 있음, 목록 없음) 안에 있거나, 식 전체가 `topk(N, …)`·`bottomk(N, …)`이고 N ≤ 20, 표 패널, 순간 질의다(범위 질의를 함께 켜지 않음: Grafana는 둘 다 돌린다). D5의 `symbol` 변수는 하나이고 `includeAll`이 `false`다. D5의 식마다 `symbol` 라벨이 남는 선택자는 `symbol=~"$symbol"`로 거르거나, 식 전체가 같은 조건의 표다. 목록에 없는 지표는 `symbol`을 가진 것으로 센다(그것은 G7도 실패).
- D2(감시): 거래소 변수 하나. 시장별 초당 메시지·바이트, 시장·채널별 수집 중인 주제 수, 시장별 10분 공백(`MdGapsHigh`의 값, G8 고정), 10분 재연결(시장별 주제 합 = `MdReconnectsHigh`의 값, G8 고정, 그리고 채널마다 주제 중 최댓값 = 가장 많이 끊긴 연결의 실제 횟수), 시장별 수신 지연 p99, 멈춘 호가 주제 비율(G8 고정), 연결별 큐 바이트. 공백과 재연결의 합은 알림처럼 시장의 모든 채널에 걸친다: 채널별로 나누면 선마다 알림 값의 일부라 알림이 울려도 선은 문턱값에 못 미친다(리뷰 1, 이 PC의 VictoriaMetrics에서 7일 동안 알림 값 최대 6, 채널별 선 최대 2). 종목 표(순간 질의, 20행): 호가 채널(`MdTopicsStale`의 채널, G8 고정)의 마지막 메시지 경과, 수신 지연 p99, 10분 공백(0보다 큰 것만). 경과 표를 모든 채널로 매기면 조용한 종목의 거래 채널(늘 60초를 넘김)이 20행을 채워 알림의 원인인 멈춘 호가가 보이지 않을 수 있다(리뷰 2, 종목이 수백 개일 때, 판단(모델 아님)).
- D5(시세 데이터): 변수 거래소, 시장(`label_values(md_spread_bp{venue=~"$venue"}, market)`), 종목(여럿 고름, All 없음, 기본 BTCUSDT). 표(모든 종목, 순간 질의, 20행): 스프레드가 넓은 종목, 10단 깊이가 얇은 종목을 호가 통화(`md_depth_qty * on(venue, market, symbol, channel) group_left md_mid_px`)와 기준 코인으로. 선(고른 종목만): 스프레드, 중간 가격, 10단·50단 깊이(매수·매도 따로, 범례 `{{market}} {{symbol}} 매수 상위 10단 합`). 패널 설명은 깊이가 `orderbook.50` 한 스트림의 상위 10·50단 합이고 두 번째 스트림이 아니라고 말한다.
- 구현 위치: `deploy/observability/grafana/dashboards/d2-market-data.json`, `d5-market-data.json`, `install.toml`의 `[[file]]` 하나, 배치 검사 `crates/xtask/tests/deploy/grafana.rs`(`BOARDS`, `g11_scale`), `crates/xtask/tests/deploy/expr.rs`(`keeping`, `outer_call`, `FUNCTIONS`의 `bottomk`).

## 8. 포기한 장점, 남은 위험, 소유자가 정할 것

- 포기: D2 한 화면에서 시세와 수집 상태를 함께 보던 것. 종목 하나의 지연·공백 시계열은 D2에 없다(표의 지금 값만).
- 위험: `MdReconnectsHigh`(시장마다 10분에 주제 합 > 10)와 `MdGapsHigh`(시장마다 합 > 20)는 합이라 종목 수와 함께 커진다. 한 연결의 주제가 10개를 넘으면 그 연결이 한 번 끊겨도 `MdReconnectsHigh`가 울린다(종목이 수백 개면 그렇게 된다, 연결마다 주제 수는 수집기의 계획이 정함). 알림 규칙을 바꾸는 것은 이 결정의 범위 밖이다(스펙). D2는 실제 끊김 횟수(주제 중 최댓값)를 함께 그린다.
- 위험: 호가 통화 깊이는 `md_mid_px`가 있는 종목만 나온다(멈추거나 교차한 책은 빠짐). inverse 시장은 수량 단위가 달라 그 곱이 호가 통화가 아니다(설치된 수집기는 linear만).
- 위험: `topk`의 순간 표는 지금 값만 보인다. 몇 분 전에 나빴던 종목은 표에서 사라질 수 있다.
- 위험: G11은 식의 모양을 본다(파서 아님). `topk`가 아닌 함수로 종목 수를 줄이는 식(예: 쓰지 않는 `limitk`)은 허락된 함수가 아니어서 G7이 먼저 막는다.
- 지표의 계열 수(판단(모델 아님), 측정 안 함): 종목 하나에 linear 채널 셋(`orderbook.50`, `publicTrade`, `tickers`)이면 `md_spread_bp` 1, `md_mid_px` 1, `md_depth_qty` 4(호가 채널), `md_recv_lag_ms` 6(채널마다 분위수 2), `md_gaps_total` 1, `md_reconnects_total` 3, `md_last_msg_age_s` 3, 합 19. 종목 300개면 약 5,700 계열이다. 이 PC의 지금 값(종목 둘): 시세 지표 47 계열.
- 소유자가 정할 것: 종목이 늘 때 `MdReconnectsHigh`·`MdGapsHigh`를 종목 수에 맞게 바꿀지(새 스펙). D5의 종목 기본값(BTCUSDT).

## 9. 근거

- 배치 검사 시험: `grafana::the_collection_dashboard_does_not_grow_with_the_symbols`(D2에 종목 변수, 다른 이름의 종목 변수, 종목별 패널, `symbol`을 남기는 집계, 집계 없는 식, N 50, `topk` 옆의 둘째 선택자, 시계열의 `topk`, 범위 질의의 표, 순간과 범위를 함께 켠 표를 넣으면 G11), `grafana::the_market_data_dashboard_draws_only_chosen_symbols`(D5의 `includeAll` 켬·빠짐·변수 없음, 종목 거름 없는 선, `symbol=~".*"`, 범위 질의의 표, 순간과 범위를 함께 켠 표, 시계열이 된 `bottomk`이면 G11), `grafana::the_market_data_dashboard_exists`(D5가 없거나 uid·제목이 다르면 G8, G6·G7이 D5를 읽음), `grafana::the_market_data_and_system_dashboards_exist`(공백·재연결 패널을 채널별로 나누거나 창을 바꾸면, 또는 `MdReconnectsHigh`·`MdGapsHigh`를 패널 없이 바꾸면 G8. 경과 표가 모든 채널이나 다른 채널을 매기거나 `MdTopicsStale`의 채널이 표 없이 바뀌어도 G8), `expr::the_selectors_that_keep_a_label_are_those_outside_an_aggregation_dropping_it`, `the_deploy_tree_passes`.
- 이 PC의 VictoriaMetrics(읽기 전용, 2026-12-03): D2·D5의 식 21개와 변수 넷이 순간·범위 질의 모두 `success`. 멈춘 호가 비율과 공백 표는 빈 결과(멈춘 주제·공백 없음).

## 10. 재검토 조건

- 시세 지표에 새 라벨이나 종목 집계 지표(기록 규칙)를 더할 때.
- 시장 단위 알림을 종목 수에 맞게 바꿀 때(D2의 알림 패널도 함께).
- 거래소를 더할 때(D5의 표가 거래소마다 20행이 아니라 모두에서 20행이다).
- 종목 수가 계열 수 판단(§8)을 측정으로 바꿀 만큼 늘었을 때.
