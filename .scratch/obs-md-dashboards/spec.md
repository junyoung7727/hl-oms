# Split market-data dashboards: collection health (D2) and market data (D5)

Status: ready-for-agent

Owner instruction (junyoung, 2026-12-03 01:16 KST, DM): "앞으로 종목이 수백개가 될건데 시세 수집 대시보드는 이런 데이터 인사이트 부분하고 시스템 감시 대시보드를 명확히 나누셈". This branch is stacked on `obs-job-failed-alert`.

## Why

- D2 (`d2-market-data.json`, "D2 시세 수집: 어느 거래소·종목이 비거나 늦나") mixes two questions: is collection healthy (messages, gaps, reconnects, lag, stale topics, queues) and what does the market look like (spread, depth per symbol). The owner read the depth panel (`md_depth_qty`, levels 10 and 50) as "collecting a 10-level book too" — the mix hides what each panel is for.
- Today the installed collector covers 2 symbols (BTCUSDT, ETHUSDT, linear). The owner plans hundreds. A panel that draws one line per symbol (`md_spread_bp{symbol=~"$symbol"}` with `$symbol` = All) becomes unreadable and slow at hundreds of symbols; the health dashboard must not grow with the symbol count.

## Required behaviour

1. **D2 becomes collection health only.** Title in the D1–D4 pattern, e.g. `D2 시세 수집 감시: 수집이 비거나 늦는 곳이 있나` (keep uid `d2-market-data` so links and G8 stay stable, or change both and say why). Remove the `종목` variable and the per-symbol panels (spread, depth). Every panel is per venue / market / channel / connection, or a `topk(N, …)` table (N ≤ 20) naming the worst symbols. No panel's series count may grow with the number of symbols except through `topk`. Keep every panel that backs an alert (§12.4's "관련 알림" column) and the `MdTopicsStale` expression rule G8 pins. Add worst-symbol tables where an alert is per market but the cause is a symbol: e.g. `topk(20, …)` of p99 receive lag by symbol and of 10-minute gaps by symbol (if the metrics carry `symbol`; check `deploy/observability/metrics.toml`).
2. **New D5 for market data.** uid e.g. `d5-market-data`, title e.g. `D5 시세 데이터: 종목의 스프레드와 호가는 어떤가`. Variables: `거래소` (as D2), `시장` (`label_values(md_spread_bp{venue=~"$venue"}, market)`), `종목` (multi-select, **no All option**, default one symbol, so the time-series panels draw only chosen symbols). Panels:
   - Tables over all symbols (scale to hundreds): widest spread `topk(20, md_spread_bp{…})`; thinnest book near the price: `bottomk(20, …)` of `md_depth_qty{levels="10"}` per side. If the deploy check's MetricsQL subset accepts it, also the depth in quote currency (`md_depth_qty * on(venue, market, symbol, channel) group_left md_mid_px`) so symbols compare; if not, keep base-coin quantity and say so in §12.
   - Time series for the chosen symbols: spread (bp), mid price, depth 10 and 50 per side. Legends in plain Korean that say what the number is, e.g. `{{symbol}} 매수 상위 10단 합`, `… 50단 합`; panel descriptions say depth is the summed quantity in base coin within the best 10 / 50 levels of the one `orderbook.50` stream, not a second stream.
3. **D3 unchanged** except where the previous branch changed it.
4. **Deploy checks** (`crates/xtask/tests/deploy/grafana.rs`): G8's dashboard list becomes D1–D5 (uid, title). Add a check (G-rule, next free number) that D2 has no `symbol` variable and that every D2 expression is either aggregated without `symbol` in its `by (…)` or wrapped in `topk`/`bottomk`; D5's `종목` variable has `includeAll = false`. Planted-fault cases like the existing ones (a per-symbol panel put back into D2, `includeAll` on D5's symbol). G6/G7 cover D5 automatically; confirm.
5. **Install**: `install.toml` installs D5 (the file provider reads the whole directory; check whether the map lists dashboards one by one).
6. **Docs**: `docs/operations/observability.md` §12 header (D1~D5), §12.4 rewritten for D2, a new §12.x for D5 (variables, panels, what depth means, the scale rule: tables over all symbols, lines only for chosen symbols), §1 file table. Note the metric cardinality at hundreds of symbols as a judgment (series per symbol-topic: spread 1, mid 1, depth 4, lag quantiles 2, …; 판단(모델 아님) unless measured). An ADR (next free number after the previous branch's ADR) recording the split and the scale rule; `registry/decisions.toml`; regenerate `docs/generated`.

## Not in scope

- New collector metrics, recording rules for per-symbol aggregates, or changing alert rules.
- Installing on the owner's PC (Grafana reloads provisioned dashboards from the directory after the X1 script copies them; the script is outside this repo).
