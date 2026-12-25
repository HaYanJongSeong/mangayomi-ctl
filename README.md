# mangayomi-ctl (`mgctl`)

Mangayomi Glitch(Linux AppImage)의 Isar 데이터베이스(`mangayomiDb.isar`)를 UI 클릭 없이 직접 제어하는 CLI 도구입니다.
Rust 구현이 본체이며, Anthropic의 [Rattle](https://github.com/anthropics/rattle) 리서치 프리뷰 컴파일러로
빌드·최적화한 변형(`rattle/`)도 함께 검증했습니다.

## 기능

| 명령 | 설명 |
|---|---|
| `mgctl status` | 소스 개수(total/added), `settings.showNSFW`, 저장소 개수 출력 |
| `mgctl nsfw on\|off` | `Settings.showNSFW` 변경 |
| `mgctl repos` | 등록된 확장 저장소(manga/anime/novel) 목록 |
| `mgctl install <backup.json>` | 백업/병합 JSON의 `extensions` + `extension_repositories` 병합 |
| `mgctl search <text> [LIMIT]` | 소스 이름 부분검색(대소문자 무시) |
| `mgctl verify` | Isar 자체 무결성 검사(`isar_instance_verify`) |
| `mgctl backup [DEST]` | DB 파일을 백업 복사 |

공통 옵션:

- `--dir <DBDIR>` (env `MGCTL_DIR`): DB 디렉터리. 기본값은 XDG 문서 폴더의 `Mangayomi/databases`
  (예: `~/문서/Mangayomi/databases`).
- `--backup-dir <DIR>`: 쓰기 전 자동 백업 위치. 기본값 `<DBDIR>/backups`.
- `--libisar <PATH>` (env `MGCTL_LIBISAR`): 사용할 `libisar.so` 경로.

### install 동작

- `extensions` 배열의 각 항목은 `id`(숫자)와 `name`(문자열)이 필수입니다. 항목 검증 실패 시 즉시 중단합니다.
- 이미 `isAdded == true` 인 소스 id는 건너뜁니다(멱등).
- 같은 파일 안의 중복 id는 첫 항목만 반영합니다.
- `extension_repositories`의 세 목록(`mangaExtensionsRepo`, `animeExtensionsRepo`,
  `novelExtensionsRepo`)은 `jsonUrl` 기준으로 중복을 제거하고 추가합니다.
- 소스는 64개씩 청크로 `isar_json_import`합니다. 설정은 내보낸 JSON을 문자열 수준에서 수정해 되돌려 넣습니다.
- 전체가 하나의 쓰기 트랜잭션입니다. 실패하면 롤백되며, 실패 메시지에 백업 파일 경로가 표시됩니다.

### 안전장치

- **쓰기 전 자동 백업**: `mangayomiDb-<millis>.isar` 파일을 백업 디렉터리에 복사합니다.
- **실행 중 앱 감지**: `/proc/<pid>/fd`에서 대상 `mangayomiDb.isar`를 열고 있는 프로세스를 찾아
  `database ... is open by <pid>(<comm>) — close Mangayomi first`로 거부합니다.
  (libmdbx가 DB를 열고 있는 동안 락을 잡으므로 실제 락 보유 여부를 그대로 확인합니다.)
- **단일 트랜잭션**: `isar_txn_begin(sync)` → 작업 → `isar_txn_finish(commit)`.
  중간 오류 시 트랜잭션 가드의 `Drop`이 abort를 호출합니다.
- **`mgctl verify`**: Isar 코어의 `isar_instance_verify`로 무결성 확인.

## 빌드

```sh
cargo build --release     # LTO fat, codegen-units=1, strip, panic=abort
cargo test                # 단위 테스트 11개
cargo clippy --all-targets -- -D warnings
```

- Rust 의존성: `clap`(derive), `serde_json`, `libloading`, `anyhow` (Cargo.lock 고정).
- `vendor/libisar.so` 는 isar_community 3.4.1 의 코어 바이너리(Apache-2.0)입니다.
  Rust 바이너리에는 이 파일이 내장되며, 실행 시 다음 순서로 `libisar.so`를 찾습니다.
  1. `--libisar` / `MGCTL_LIBISAR`
  2. 실행 파일 옆의 `libisar.so`
  3. 내장 사본을 `$XDG_CACHE_HOME/mgctl`(또는 `~/.cache/mgctl`)에 추출한 파일
- `schema.json` 은 Mangayomi Glitch 모델에서 생성한 Isar 스키마입니다(`isar_instance_create`에 그대로 전달).

### Isar 접근 방식

Isar 코어(`libisar.so`)의 C ABI를 직접 FFI로 호출합니다. Dart 런타임이나 앱 코드는 필요 없습니다.

- 열기: `isar_instance_create` + `isar_instance_get_collection`(컬렉션 id는 앱 생성 코드와 동일한 상수)
- 컬렉션 오프셋: `isar_get_offsets` → 정적 영역의 속성 오프셋 배열
- 읽기: `isar_qb_*` + `isar_q_find`로 전체 소스 조회 후, Isar 오브젝트 바이너리(정적 헤더 + 동적 꼬리)를 직접 디코드
- 설정 읽기/쓰기: `isar_q_export_json` / `isar_json_import` (Isar 자체 JSON 형식)
- 트랜잭션: `isar_txn_begin(sync1=true)` / `isar_txn_finish`

## Rattle 빌드

`rattle/` 디렉터리에 같은 기능을 Rattle의 Rust 다이얼렉트(`.rs`)로 옮긴 구현이 있습니다.
`rattle/README.md`에 빌드 절차와 제약을 정리했습니다. 요약:

```sh
# rattle 컴파일러(https://github.com/anthropics/rattle)를 소스에서 빌드한 뒤
./rattle/build.sh o3 mgctl_o3     # -O3
./rattle/build.sh wp mgctl_wp     # -O3 --whole-program
./rattle/build.sh dev mgctl_dev   # --baseline (비최적화)
```

Rattle 바이너리는 `libisar.so`를 동적으로 링크하므로(`rpath $ORIGIN`) 같은 디렉터리에 `libisar.so`가 있어야 합니다.

### 실측 결과 (같은 DB, 같은 머신, median CPU ms)

| 빌드 | 크기 | status | search | install |
|---|---:|---:|---:|---:|
| Rust release (LTO) | 2,190,952 B | 51.1 | 50.4 | 83.2 |
| Rattle baseline (dev) | 1,034,432 B | 261.9 | 271.2 | 1245.7 |
| Rattle `-O3` | 418,032 B | 49.8 | 50.7 | 102.2 |
| Rattle `-O3 --whole-program` | 402,544 B | 50.2 | 50.4 | 104.8 |

- 읽기 명령은 Isar 인스턴스 열기 비용(~40ms)이 지배적이라 Rust release와 Rattle O3가 사실상 동일합니다.
- Rattle O3/whole-program은 Rust release보다 바이너리가 ~5.4배 작고, `install`은 약 20% 느립니다.
- Rattle baseline은 JSON 문자열 스캔 루프가 최적화되지 않아 3~15배 느립니다.
- 전체 표와 재현 스크립트는 `docs/verification.md` 참고.

## 릴리스 자산 (v0.1.0)

- `mgctl-v0.1.0-x86_64-linux` — Rust release 빌드 (`libisar.so` 내장, 단독 실행)
- `mgctl-v0.1.0-x86_64-linux-rattle-o3` / `...-rattle-wp` — Rattle 최적화 빌드 (`libisar.so`를 같은 디렉터리에 두고 실행)
- `libisar.so` — isar community 3.4.1 코어 (Rattle 빌드용, Apache-2.0)
- `SHA256SUMS` — 체크섬

## 검증 요약

자세한 로그는 [`docs/verification.md`](docs/verification.md).

- 47개 소스 스냅샷 사본: `status` → `total=47 added=40, showNSFW=true, repos 2/1/2`
- `nsfw off` → `false`, `nsfw on` → `true` 왕복 확인
- `install mangayomi_forked_merge.json` → `installed 342 extensions`, `sources 47→389`, `added 40→382`,
  `repos 2/1/2→3/2/3`; 재실행 시 `installed 0`(멱등); `verify: ok`
- Dart `isar_community` 모델로 결과 DB를 역직렬화해 값 보존 확인(Anikiga 소스, repo 3/2/3)
- Rattle `dev`/`o3`/`wp` 빌드가 Rust release와 동일한 결과를 출력함(패리티)
- 실제 DB에도 적용 완료(앱이 닫힌 틈): `install` → `installed 341 extensions (requested 342, already added 1)`,
  `repos added manga=1 anime=1 novel=1`, 이후 `total=3282 added=382, showNSFW=true, repos 6/2/3`,
  `verify: ok`, Dart 모델 읽기 정상. 적용 전 백업은 ShareDrive `.hermes/backups/mangayomi-db/` 보관.
  (14:52 적용 후 외부 복원으로 되돌아가 14:56 다시 적용·검증함 — `docs/verification.md` §4)

## 사용 예

```sh
# 현재 상태
mgctl --dir "$HOME/문서/Mangayomi/databases" status

# NSFW 켜기
mgctl --dir "$HOME/문서/Mangayomi/databases" nsfw on

# 확장 342개 + 저장소 3개 병합 (앱 종료 후)
mgctl --dir "$HOME/문서/Mangayomi/databases" install mangayomi_forked_merge.json

# 검색
mgctl --dir "$HOME/문서/Mangayomi/databases" search naver
```

## 한계

- `schema.json` 은 현재 Mangayomi Glitch 모델 기준입니다. 앱이 모델(스키마)을 바꾸면 재생성이 필요합니다.
- `libisar.so` 는 x86-64 Linux 전용입니다.
- Rattle 빌드는 `--unproved`(증명 없음) 리서치 프리뷰 기반이며 공식 배포용이 아닙니다.

## English

`mgctl` is a direct-Isar CLI for the Mangayomi Glitch Linux app. It opens `mangayomiDb.isar`
through the isar-community core C ABI (`libisar.so`) without Dart or UI automation.

Commands: `status`, `nsfw on|off`, `repos`, `install <backup.json>`, `search <text>`,
`verify`, `backup [dest]`; global options `--dir`, `--backup-dir`, `--libisar`.

Writes are guarded by an automatic DB backup, an open-file lock check
(`/proc/<pid>/fd`), and a single Isar write transaction. `install` merges `extensions` and
`extension_repositories` idempotently (skipping `isAdded=true` ids and duplicate repo URLs).

A Rattle port lives in `rattle/`; build it with `./rattle/build.sh o3` (see `rattle/README.md`).
Benchmarks: Rust release 51ms/50ms/83ms (status/search/install CPU median) vs Rattle `-O3`
50ms/51ms/102ms, with a 418 KB vs 2.19 MB binary.

## License

Apache-2.0. See `LICENSE` and `NOTICE` (bundled `libisar.so` from isar_community 3.4.1,
schema derived from Mangayomi Glitch).
