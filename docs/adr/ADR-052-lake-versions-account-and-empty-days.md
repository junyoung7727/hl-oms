# ADR-052 레이크의 버전은 숫자, 계정은 `hllake`, 빈 날은 `no_data`

상태: 채택 (2026-12-24).

운영 절차: [docs/operations/observability.md](../operations/observability.md) §8, §8.1. 앞선 결정: [ADR-035](ADR-035-observability-deployment-files.md)(배치 파일, 일일 작업 잠금). 소유자 지시(2026-12-24): 빈 날을 `gap`과 감사에 남긴다, 지난 `lake_house`를 모두 다시 만든다, 날짜마다 만든 빌드를 적는다, root를 전용 계정으로 바꾼다, 버전은 모두 숫자로 관리한다.

## 1. 문제

- 2026-12-22는 서버가 온종일 꺼져 있었다. `gap`은 0행이고 감사 결과는 `clean`이었다.
- `bybit-1`, `oms-export-2`, `0.1.0`처럼 버전의 모양이 제각각이다. `0.1.0`은 한 번도 바뀌지 않아 어느 빌드인지 말하지 못한다.
- 수집기, 봉인, 아카이버, 감사가 root로 돈다.

## 2. 결정

| 무엇 | 결정 | 고르지 않은 것과 이유 |
|---|---|---|
| `parser_ver` | int32. 거래소마다 1씩 오른다 | 숫자를 글자로 저장: 10이 9보다 앞에 정렬된다 |
| `collector_ver`, `verifier_ver`, `builder_ver` | 빌드한 커밋까지의 커밋 수. 커밋하지 않은 변경이 있으면 0 (`crates/build-ver`) | 손으로 올리는 번호: 잊으면 틀린 기록이 남는다 |
| `builder_ver`의 자리 | 날짜마다 하나인 `gap` 파일의 메타데이터 | 모든 파일: 같은 원본에서 같은 바이트가 나오지 않는다 |
| 빈 날의 `gap` | 데이터가 있는 가장 가까운 앞 날짜의 토픽마다 `collector_down` | 설정의 토픽 목록: 아카이버는 수집기 설정을 읽지 않는다 |
| 빈 날의 감사 | 새 상태 `no_data` | `fail`: 파일은 온전하다 |
| 계정 | 네 프로그램이 `hllake` 하나를 쓴다 | 프로그램마다 하나: 서로의 파일을 바꿔야 해서 그룹 권한이 더 필요하다 |

계약은 3판이다(quant-data-platform). L0 형식은 바뀌지 않는다.

## 3. 남은 위험

- 잠금 파일 `/run/lock/hl-oms-daily.lock`을 `hllake`가 처음 만들면 root인 `oms-export`가 열지 못한다(`fs.protected_regular`). 단위가 `ExecStartPre=+/usr/bin/touch`로 root 소유로 만든다.
- 커밋 수는 같은 브랜치 안에서만 커밋 하나를 가리킨다. 설치는 main에서만 빌드한다.
- `hllake`로의 전환은 이 PC에서 아직 돌려 보지 않았다. 첫 설치에서 §8.1의 확인을 모두 본다.
