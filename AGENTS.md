# hl-oms: 어디에 무엇이 있고 어떤 규칙으로 일하나

코드가 보여 주지 않는 것만 적는다.

| 경로 | 내용 |
|---|---|
| `README.md` | 무엇인가, 빌드·실행, 수용 시험 |
| `quant-data-platform`의 `docs/crypto/design.md` | 데이터 파이프라인 디자인 문서(다른 저장소). `docs/generated/lake-*`가 바뀌면 그쪽에서 `python -m tests.crypto.copy_design_figures <이 저장소>`로 복사한다 |
| `docs/explanation.md` | 상황별 동작 설명(응답이 안 오는 주문, 프로세스가 죽음, …)과 시험 ID |
| `docs/runbook.md` | 설치, 시작·정지, 장애별 절차. 설정 값의 뜻은 `config/*.example.toml` |
| `docs/verification.md` | 무엇을 어떻게 시험했고 무엇을 확인하지 않았나, 성능 측정 |
| `docs/generated/requirements.md` | 요구 R01~R15별 확인 현황(로직 / 실제 Bybit), 생성됨 |
| `docs/generated/lake-*` | 레이크 DAG와 표의 ERD, 생성됨 |
| `docs/research/hyperliquid-protocol.md` | Hyperliquid 규약 조사 |
| `GLOSSARY.md` | 용어. 코드·티켓은 영어 용어, 한국어 문서는 한국어 용어를 적힌 대로 쓴다 |
| `registry/requirements.toml` | 요구 R01~R15와 연결된 주장, 시험 없는 규칙. 정본 |
| `registry/claims.toml` | 검증 주장: 무엇을, 어떤 조건에서, 어떤 시험으로 |
| `registry/decisions.toml` | 설계 결정(ADR-0xx). 옛 본문을 읽는 명령은 파일 머리에 있다 |
| `registry/assumptions.toml` | 외부(거래소, OS)에 기대는 가정과 확인 여부 |
| `registry/user-decisions.toml` | 소유자가 정한 것과 정해야 하는 것 |
| `registry/contracts.toml` | 저널 이벤트 → 계약 → 결정 → 코드 → 주장 색인 |
| `registry/considerations-*.toml`, `coverage.toml`, `sources.toml` | 검토 항목과 출처 |
| `contracts/journal/events.toml` | 저널 이벤트의 필드와 저널을 밖에서 읽는 규칙(C-TAIL) |
| `contracts/lake/` | quant-data-platform에서 반입한 레이크 표의 모양 |
| `crates/oms-core` | 결정적 코어(I/O·시계·스레드 없음) |
| `crates/oms-node` | 실행 계층과 게이트웨이(가상, Hyperliquid, Bybit), `omsctl`, `simvenue` |
| `crates/oms-sim` | 결정적 시뮬레이션(장애 주입) |
| `crates/oms-testkit` | 코어 시험 도구를 다른 저장소의 시험에 내준다(`quant-data-platform`의 `oms-export`) |
| `crates/http-fake` | loopback 가짜 HTTP/WS 서버(시험용) |
| `crates/watcher` | 독립 워처(OMS 코드에 의존하지 않음) |
| `crates/xtask` | 수용 시험, 변이 점검, 성능, 문서 생성기(레이크 DAG와 ERD 포함), 배치 파일 검사(`tests/deploy/`) |
| `deploy/observability/` | systemd 단위, 알림 규칙, Grafana 화면, 설치 지도(`install.toml`) |
| `tools/ci/` | CI 검사 스크립트와 그 자체 시험(`selftest.sh`). 소유자 확인이 필요한 경로: `owner_review_paths.txt`, 층 규칙: `layers.toml` |

## 저장소

- 이 저장소는 공개다. 키, 지갑 주소, 저널, 스냅숏, 로그를 커밋하지 않는다. `tools/ci/secret_scan.sh`가 통과해야 한다.
- 주문은 소유자의 서면 허가 범위 안에서만 보낸다. Bybit 테스트넷 최소 금액 주문은 허가됐다(U-01, 2026-11-24). mainnet과 Hyperliquid(testnet 포함)의 주문은 허가되지 않았다(U-09). 테스트넷 키는 저장소 밖 파일에서만 읽는다.
- 테스트넷 묶음은 계좌의 모든 주문을 취소하므로 먼저 계좌 잠금을 잡는다(`flock /mnt/nvme/gitproject/.gh-runner/locks/bybit-testnet.lock`, CI 작업과 같은 잠금). CI에서는 소유자 PC의 실행기가 main의 코드만 돌린다(`.github/workflows/bybit-testnet.yml`).
- 트리는 rustfmt로 정리돼 있지 않다. 기존 파일에 `cargo fmt`를 돌리지 않는다. 변경이 **추가한** 파일만 `rustfmt --check`를 통과해야 한다(`tools/ci/rustfmt_added.sh`).
- 검사를 바꾸는 변경(`tools/ci/owner_review_paths.txt`의 경로, 린트 설정, 시험 삭제)은 소유자 확인을 받은 뒤에만 머지한다(`tools/ci/owner_review.sh`, ADR-033).
- `crates/`나 `registry/`를 고치면 `cargo run -p xtask -- docs`를 돌리고 `docs/generated/`를 함께 커밋한다. CI는 이 문서를 보지 않고, `registry/`가 가리키는 시험·이벤트·항목이 있는지만 본다(`cargo run -p xtask -- registry`). CI가 보는 생성물은 레이크의 규칙과 코인 화면의 DAG 패널뿐이다(`cargo run -p xtask -- dag`).

## 정본은 registry다

- 요구마다 그것을 확인하는 주장의 ID를 `logic`(코어+가짜)과 `bybit`(실제 테스트넷) 두 칸에 적는다. `bybit` 칸에는 시험이 모두 `bybit-testnet` 묶음에 있는 주장만 들어간다. 어떤 가짜(가상 거래소, `oms-sim`, `simnet`, `http-fake`)도 "Bybit가 이렇게 동작한다"의 증거로 세지 않는다.
- 주장은 있는 시험만 적는다. 저널 이벤트는 `registry/contracts.toml`의 어느 계약에 속해야 한다. 시험·이벤트를 추가하는 변경에서 주장과 계약도 함께 추가한다. 이벤트나 필드를 더하면 `contracts/journal/events.toml`도 고친다.
- 규칙은 시험과 주장에 둔다. 문서에 규칙 표를 따로 두지 않는다. 시험이 아직 없는 규칙은 그 요구의 `untested`에 적는다.
- 설계 결정은 `registry/decisions.toml`의 한 항목이다. 받아들인 결정의 문장은 고치지 않는다. 뒤집으면 새 항목을 쓰고 옛 항목에 `replaced_by`를 더한다. 하려는 일이 있는 결정과 어긋나면 조용히 덮지 말고 어느 결정과 왜 어긋나는지 말한다. 새 항목은 아래 [ADR을 쓰는 기준](#adr을-쓰는-기준)을 통과할 때만 쓴다.
- 라이브러리·시스템·거래소가 주는 보장에 기대면 `registry/assumptions.toml`에 가정으로 적는다. 정하지 못한 것은 `registry/user-decisions.toml`에 기본 동작과 함께 적는다.
- 검토 항목의 `검증`은 연결된 주장의 시험이 그 조건 안에서 통과했다는 뜻이지 표준 준수가 아니다. 목록이 완전하다고 주장하지 않는다.

### ADR을 쓰는 기준

기본은 쓰지 않는 것이다. 세 질문의 답이 **모두 예**일 때만 쓴다.

1. **되돌리기 비싼가?** 저장된 데이터, 거래소와의 약속, 공개된 API, 여러 crate의 구조를 다시 고쳐야 한다.
2. **이유를 모르면 잘못 고치게 되는가?** 코드와 시험만 읽은 사람이 "왜 이렇게 했지?" 하고 되돌릴 만하다.
3. **실제로 쓸 수 있던 다른 방법을 버렸는가?** 비교하려고 지어낸 대안은 세지 않는다.

하나라도 아니면 아래에 적는다.

| 바꾼 것 | 적는 곳 |
|---|---|
| 기준값, 시간, 크기 | 그 상수 옆의 주석에 이유 한 줄 |
| 알림, 대시보드, 배치 파일, 설치 순서 | `docs/runbook.md` |
| 목록에 항목 추가(작업, 종목, 지표), 있는 결정을 그대로 넓힘 | PR의 "왜" |
| 구현 방법, 리팩터링, 버그 수정 | PR의 "왜"와 시험 |
| 사용법, 동작 설명 | `docs/explanation.md` |

- **쓰기 전에 소유자의 승인을 받는다.** 결정 한 문장과 세 질문의 답을 보내고, 승인받기 전에는 항목을 만들지 않는다. 승인 없이 들어온 ADR은 PR에서 뺀다. `registry/decisions.toml`은 소유자 확인 경로라 `tools/ci/owner_review.sh`가 찾아낸다.
- 문제, 결정, 버린 대안과 이유, 언제 다시 볼지를 모두 20줄 안에 쓴다. PR 하나에 ADR은 많아야 하나다.

예: "저널을 디스크에 쓴 뒤에만 주문을 보낸다"(ADR-004)는 ADR이다. "일일 작업 처리기가 작업 이름을 하나 더 받는다"는 아니다.

## 문서

- Markdown 문서를 새로 만들지 않는다. 동작은 `docs/explanation.md`, 사람이 하는 절차는 `docs/runbook.md`, 검증 방법과 한계는 `docs/verification.md`, 결정·가정은 registry, 설정 값은 예제 설정의 주석, 명령의 인자는 그 프로그램의 사용법 출력에 적는다.
- `docs/explanation.md`는 상황마다 단계, 시험 ID, 가정과 그 상태를 적는다. 동작을 바꾸는 변경은 해당 상황을 고치고 첫 줄의 기준 커밋을 올린다. 그 뒤에 `crates/`가 바뀌면 `xtask docs`가 경고한다.
- 설명은 중요한 지점마다 답한다: 중단되면 무엇이 남는가, 같은 입력이 두 번 오거나 순서가 바뀌면 어떻게 되는가, 누가 언제 변경을 보는가, 외부 결과를 실제로 아는가, 복구 뒤 무엇을 다시 실행하고 무엇을 반복하면 안 되는가. 약어와 전문용어는 처음 나올 때 뜻을 적는다.
- `docs/runbook.md`는 첫 줄들에 `주인:`과 `검토일: YYYY-MM-DD`를 둔다. CI는 확인하지 않는다. 알림 문구가 7장의 번호를 적으므로 번호를 바꾸지 않는다.
- CI가 문서에 대해 보는 것은 상대 링크가 가리키는 파일이 있는지 하나다(`tools/ci/doc_links.sh`).
- 구현 진행 상황과 단계 기록은 커밋과 PR에만 쓴다. 문서와 코드 주석에 쓰지 않는다.

## 진행 중인 기능의 스펙과 티켓 (`.scratch/`)

GitHub Issues를 쓰지 않는다(소유자 지시, 2026-11-16). "이슈 트래커에 올린다"는 아래 파일을 만든다는 뜻이다.

- 기능마다 `.scratch/<기능>/` 하나. 스펙은 `spec.md`(큰 기능에만), 티켓은 `issues/<NN>-<slug>.md` 하나씩, 01부터.
- 티켓 위쪽에 `Status:` 한 줄: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. 머지된 티켓은 `done`이고 `## Comments`에 머지 커밋을 적는다. 대화는 `## Comments` 아래에 붙인다.
- 기능이 끝나는 PR에서 디렉터리를 지운다(소유자 지시, 2026-12-24). 남길 결정은 `registry/decisions.toml`에, 남은 일은 `registry/user-decisions.toml`이나 런북에 먼저 옮긴다. 지운 파일은 `git log --diff-filter=D --name-only -- .scratch`로 찾는다.
- `/wayfinder`: 지도는 `.scratch/<일>/map.md`, 질문은 `issues/NN-<slug>.md`이고 `Type:`(`research`/`prototype`/`grilling`/`task`), `Status:`(`claimed`/`resolved`), `Blocked by: NN, NN`을 위쪽에 둔다. 막히지 않고 아무도 잡지 않은 것 중 번호가 가장 작은 것을 `claimed`로 바꾼 뒤 시작한다. 끝나면 `## Answer`에 답을 쓰고 `resolved`로 바꾼 뒤 지도의 Decisions-so-far에 요지와 링크를 더한다.

## 설계, 검증, 보고

- 동작 규칙은 입력과 전제, 읽는 상태, 상태 소유자, 변경, 확정 시점, 외부 효과, 자원 상한과 함께 중복 입력·순서 변경·시간 초과·task 취소·프로세스 중단·재실행에서의 동작을 정한다. 중단 위치에 따라 남는 상태가 다르면 경계를 더 나눈다. 결과·실패 의미·자원 상한을 바꾸지 않는 내부 구현은 규칙으로 적지 않는다.
- 대안 비교에 비현실적인 대안을 만들지 않는다. 측정값·예상값·판단을 구분하고 근거 없는 점수표를 쓰지 않는다. 근거가 부족한 결정은 작은 실험으로 불확실성을 줄인다.
- 정합성·안전 조건을 성능과 바꾸지 않는다. 내구성·정합성·관측을 약화한 설정의 성능을 같은 조건의 개선으로 보고하지 않는다.
- 주장마다 성립 범위를 적는다. 안전 주장과 따로, 허용 요청이 수용된다는 진행성 주장을 둔다(모든 요청을 거절해도 안전 조건은 통과한다). 외부 지원과 증거 없이 끝에서 끝까지 exactly-once를 주장하지 않는다.
- 시험 종류(예제, property, 참조 모델 비교, 동시성, 통합, 장애 주입, 실제 거래소)는 위험에 맞게 고른다.
- 변경마다 실행 코드, 고친 주장·가정, 실제 검증 결과, 남은 항목을 함께 낸다. 결과는 처리한 것, 명시한 조건에서 검증한 보장, 외부에 기대는 가정, 남은 미해결 사항으로 나누어 보고한다.

## 코드 검토 기준 (검토자가 적용한다)

고정된 패턴으로 잡히는 실수는 여기에 적지 않고 검사로 만든다. 근거의 수는 2026-11-24까지 검토 29번의 MUST/SHOULD 지적 70건 가운데 몇 건인지다.

1. **변경이 말하는 규칙마다, 그 규칙을 지우면 실패하는 시험이 있다.** 주장, 결정, 주석이 "코드가 X를 한다"고 하면 X를 지웠을 때 실패하는 시험을 검토에 적는다. 없으면 SHOULD다. 지워도 시험이 통과하는 가드(`if`, 상한, 거절)도 같다. 근거: 34건.
2. **문서와 주장의 수는 이 커밋의 코드나 시험이 재는 값과 같다.** 구현한 에이전트의 보고를 믿지 말고 다시 계산한다. 근거: 13건.
3. **시간을 읽는 코드는 어느 시계인지, 벽시계가 뒤로 가면 어떻게 되는지 말한다.** 순수 crate는 시간을 입력으로 받는다(ADR-002, `disallowed_methods` 린트). 근거: 7건.

매주, 그리고 소유자가 바로잡은 뒤에는 되풀이된 지적을 검사나 규칙으로 바꾼다. 볼 것은 저장소 밖 실행기의 검토 기록, 소유자의 지적, 그 주의 CI 실패(`gh run list --status failure`)다. 두 번 이상 나온 것부터 한다.

- 기계적인 것(금지 API, import, 파일 위치, 의존 방향)은 린트, `tools/ci/layers.toml`의 행, `tools/ci/`의 스크립트로 만들고, 같은 변경에 그것 없이는 실패하는 심은 사례를 넣는다(`selftest.sh`, `crates/xtask/src/layers.rs`의 시험).
- 판단이 필요한 것은 위 목록에 근거와 함께 더하거나 다듬는다. 검사가 대신하게 된 규칙은 지운다.
- 이미 검사나 규칙이 있는 종류가 그 주에 몇 번 다시 나왔는지 세어 변경 설명에 적는다.
