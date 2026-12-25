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
| `mgctl add-ext <file.js> [옵션]` | JS 확장 파일의 `mangayomiSources`를 파싱해 로컬 확장 등록·갱신(멱등) |
| `mgctl rm-ext <name\|id>` | 소스 삭제(숫자 = 정확한 id, 그 외 = 이름 부분일치) |
| `mgctl cleanup-lang <json> [lang=ko]` | 그 JSON의 `extensions` id에 속하며 `isAdded`이고 `lang`이 keep이 아닌 소스 삭제 |
| `mgctl add-repo <manga\|anime\|novel> <name> <website> <jsonUrl>` | 저장소 추가(`jsonUrl` 중복이면 무시) |
| `mgctl rm-repo <jsonUrl>` | 세 저장소 목록 전체에서 해당 `jsonUrl` 제거 |
| `mgctl search <text> [LIMIT]` | 소스 이름 부분검색(대소문자 무시) |
| `mgctl verify` | Isar 자체 무결성 검사(`isar_instance_verify`) |
| `mgctl backup [DEST]` | DB 파일을 백업 복사 |
| `mgctl check-video <url> [--referer U] [--ua U] [--timeout N] [--no-decode] [--retries N] [--header 'K: V']` | 순수 Rust HTTP(ureq+rustls)로 (a) UA만 (b) UA+Referer 두 프로브 → 상태/코덱 magic/HLS 세그먼트 검사 + ffmpeg 디코드 rc=0 → JSON 출력 |
| `mgctl verify-all [--ext-dir DIR] [--results DIR ...] [--workers 24] [--json OUT] [--timeout N] [--no-decode] [--urls-per-ext N] [--filter TEXT]` | DB `added=true` 영상 확장 전체를 기존 harness 결과(`out_*.json`)의 URL로 병렬 검증 → 통과/실패 표 + 사유 분류 + JSON |

공통 옵션:

- `--dir <DBDIR>` (env `MGCTL_DIR`): DB 디렉터리. 기본값은 XDG 문서 폴더의 `Mangayomi/databases`
  (예: `~/문서/Mangayomi/databases`).
- `--backup-dir <DIR>`: 쓰기 전 자동 백업 위치. 기본값 `<DBDIR>/backups`.
- `--libisar <PATH>` (env `MGCTL_LIBISAR`): 사용할 `libisar.so` 경로.

### add-ext 동작

```
mgctl add-ext <extension.js> [--name N] [--lang L] [--type manga|anime|novel]
                             [--base-url U] [--icon-url U] [--nsfw] [--force]
```

- JS 파일 첫 `const mangayomiSources = [{...}]` 객체에서 `name`, `lang`, `baseUrl`, `apiUrl`,
  `iconUrl`, `typeSource`, `itemType`, `version`, `pkgPath`, `notes`를 관대하게 파싱합니다
  (작은따옴표/큰따옴표/백틱 문자열, `\n`·`\uXXXX` 이스케이프, 주석 허용, 완전한 JS 파서 아님).
- CLI 옵션은 파싱값을 덮어씁니다: `--name`, `--lang`(없으면 JS 값, 그래도 없으면 `ko`),
  `--type`(없으면 JS `itemType` 0/1/2, 그래도 없으면 manga), `--base-url`, `--icon-url`,
  `--nsfw`(`isNsfw=true`). `--name`도 JS에도 없으면 오류입니다.
- `id`는 기존 소스에 같은 `name`+`baseUrl`이 있으면 그 id를, 없으면 같은 `name`+`lang`이
  있으면 그 id를 재사용합니다. 새 id는 `name`+NUL+`baseUrl`의 FNV-1a 32bit 해시를
  양의 31bit(`& 0x7fffffff`, 0이면 1)로 자른 값이며, 이미 쓰는 id면 1씩 증가시켜 빈 id를 찾습니다.
- **덮어쓰기 가드**: 위 규칙으로 기존 행이 매칭됐는데 그 행이 `isLocal != true`(공식 저장소/공식 확장)이면
  `--force` 없이 **거부**합니다 (`refusing to overwrite non-local source <id> \`<name>\` (<lang>):
  isLocal=false; pass --force ...`, exit 1, DB 무변경). `--force`를 명시한 경우에만 그 행을 로컬 확장으로
  덮어씁니다. `isLocal=true`인 로컬 확장 갱신은 `--force` 없이 그대로 동작합니다.
- 기록 필드는 Dart `mgdb.dart`/백업 JSON과 동일합니다: `headers:""`, `supportLatest:true`,
  `isActive:true`, `isAdded:true`, `isManga:(type==manga)`, `itemType:0|1|2`,
  `sourceCodeLanguage:1`(javascript), `sourceCode:<파일 내용>`, `isLocal:true`,
  `updatedAt:<현재 ms>`, `appMinVerReq:"0.5.0"`, `isObsolete:false`, `versionLast:<version>`,
  `sourceCodeUrl:<baseUrl>`, `dateFormat/dateFormatLocale:""`, `apiUrl`, `iconUrl`, `typeSource`,
  `notes`, `hasCloudflare:false`, `isFullData:false`, `isPinned:false`, `lastUsed:false`,
  `isNsfw`(`--nsfw`), `additionalParams:""`.
- 같은 확장을 다시 실행하면 새 행을 만들지 않고 기존 행의 `sourceCode`·`version`·`versionLast`·
  `updatedAt` 등을 갱신합니다(`updated extension ...` 출력, 중복 0). 새로 넣을 때는
  `added extension ...`을 출력합니다.
- 다른 쓰기 명령과 같이 `<db_dir>/.mgctl.lock`에 `flock(LOCK_EX)`을 걸어 병렬 `mgctl` 쓰기를 직렬화하고,
  실행 전 자동 백업을 만들고, 앱이 DB를 열고 있으면 거부합니다. DB 열기가 실패하면 400ms 뒤 1회 재시도합니다.
  실패 시 트랜잭션은 롤백됩니다.

### SPA 확장 등록 워크플로 (`scripts/probe.py`)

SPA(React/Vite 등)는 정적 HTML에 목록이 없으므로 JS 번들에서 API를 찾습니다.
Rust CLI에 별도 `probe`/`ext-new` 명령은 없고, 저장소의 `scripts/probe.py`(표준 라이브러리만 사용)로
후보 사이트 HTML을 일괄 프로브한 뒤 번들에서 `/api/...`를 확인합니다.

```sh
DB="$HOME/문서/Mangayomi/databases"
SCRATCH="$HOME/ShareDrive/Hermes/.hermes/cache/scratch/mangayomi-probe"
mkdir -p "$SCRATCH"

# 1) 프로브: live.json(또는 URL들) → 사이트별 HTTP 상태/오류 기록 + HTML 저장 + 특징 추출
python3 scripts/probe.py --live live.json --out "$SCRATCH" --json "$SCRATCH/probe.json"
python3 scripts/probe.py https://anilife01.tv --out "$SCRATCH"        # 결과 JSON은 stdout

# 2) SPA면 scripts[]의 JS 번들에서 API 경로 찾기 (예: anilife01.tv)
curl -sL -A "Mozilla/5.0" https://anilife01.tv/assets/index-*.js \
  | grep -oE '/api/[A-Za-z0-9_/?=&.-]+' | sort -u

# 3) JS 확장 작성 — Client.get + regex/JSON만 사용 (Document/SharedPreferences/this.source 미지원)
#    단위 검증 게이트: popular>0 & (chapters|episodes)>0 & (pages|videos)>0, fetch 타임아웃 15s
#    실패 시 exit 1. 통과한 확장만 등록.

# 4) 등록(멱등) + 검증 — 앱이 종료된 상태에서만 실행, 백업은 scratch로
mgctl --dir "$DB" --backup-dir "$SCRATCH/backups" add-ext AniLife.js
mgctl --dir "$DB" verify
mgctl --dir "$DB" status
```

`scripts/probe.py` 결과(JSON 배열) 레코드: `name`, `itemType`, `final`, `status`, `error` +
성공 시 `url`, `len`, `file`(저장한 HTML), `title`, `gen`(`<meta name="generator">`), `forms`(action들),
`inputs`(name들), `scripts`(`<script src>`들), `wp`/`gnu`/`xe`/`m3u8` 힌트, `api`(HTML 안의 `/api/...` 후보).
연결 오류·비200 응답도 레코드로 남기고 다음 사이트로 계속 진행합니다.

### 영상 재생 검증 (`check-video`, `verify-all`)

두 명령 모두 HTTP 요청은 **순수 Rust**(`ureq` 3.5 + rustls, curl 서브프로세스 없음)로 보냅니다.
외부 프로세스는 디코드 게이트(`ffprobe`/`ffmpeg`)에만 사용합니다.

```
mgctl check-video <URL> [--referer U] [--ua U] [--timeout 20] [--no-decode]
                         [--retries 3] [--header "Cookie: ..."] [--header "Origin: ..."]
```

- 프로브 A: `User-Agent`만, 프로브 B: `User-Agent` + `Referer`(미지정 시 URL origin + `/`).
- 각 프로브는 `Range: bytes=0-524287`로 앞 512 KiB만 읽고 상태/Content-Type/본문 magic을 판정:
  MP4(`ftyp/styp/moov/moof`), MPEG-TS(`0x47` sync 188바이트), WebM/FLV/AVI, 이미지/HTML/텍스트.
- `#EXTM3U`는 마스터 → 변형 플레이리스트 1회 추적 후 첫 세그먼트를 같은 헤더로 확인.
  `#EXT-X-KEY:METHOD=AES-128`이면 키를 받아 **Rust에서 AES-128-CBC 복호화**하고,
  `#EXT-X-MAP`이 있으면 init 세그먼트를 합쳐 임시 파일로 ffmpeg에 넘깁니다
  (ffmpeg HLS 디먹서가 `.gif`/`.css`/`.png` 같은 위장 확장자 세그먼트를 거부하는 문제 우회).
- HTTP가 통과하면 `ffprobe`(코덱·해상도)와 `ffmpeg -t 2 -an -f null -`(rc=0)로 디코드 게이트를 실행합니다.
  연결 리셋(국내 ISP 필터)은 `--retries`로 재시도하고, 5xx/429·비정상 단문 응답도 재시도합니다.
- 결과 JSON: `ok/pass`, `verdict`, `reason`, `probes.{ua,referer}.{status,kind,bytes,detail,segment,body_snippet}`,
  `decode.{available,ok,rc,ffprobe_rc,codec,width,height,error}`, `elapsed_ms`.
- 판정 예: `통과(Referer 필요)`, `통과(Referer 금지: UA만)`, `통과(UA/Referer 모두)`,
  `403 토큰필요`, `403 Referer`, `404`, `연결불가`, `디코드실패`, `재생불가(세그먼트/본문)`.

```
mgctl --dir <DBDIR> verify-all [--ext-dir extensions/ko] [--results DIR ...]
                               [--workers 24] [--timeout 20] [--json report.json]
```

- DB에서 `isAdded=true && itemType=1`인 소스를 읽어(읽기 전용) `extensions/ko/*.js` 메타데이터와 매칭합니다.
- `--results` 디렉터리들의 harness JSON에서 `videos`(배열 또는 `{count,raw}` 문자열)의 URL과 헤더를 추출하고,
  `http://127.0.0.1:18080/p?u=...` 프록시 URL은 실제 URL로 풀어서 사용합니다.
  `--results` 미지정 시 `~/ShareDrive/Hermes/.hermes/cache/scratch/collab` 아래 알려진 결과 폴더를 자동 사용합니다.
- 각 URL에 대해 `check-video`와 같은 2-프로브 + 디코드 매트릭스를 워커 24개(기본)로 병렬 실행하고
  표(`확장 | UA만 | Referer | 판정 | 사유 | URL`), 사유별 집계, 실패 상세, JSON을 출력합니다.
- URL이 없는 소스는 `URL 없음(harness ...)` 사유로 표시합니다(확장 파일/하네스 오류 구분).

### 삭제·정리·저장소

- `rm-ext <name|id>`: 인자가 정수면 그 id의 소스를 정확히 찾고, 아니면 이름에 대한
  대소문자 무시 부분일치로 찾습니다. 일치하는 소스를 모두 삭제하고 각 행과 합계를 출력합니다.
  일치가 없으면 오류(백업만 남음)입니다.
- `cleanup-lang <json> [lang=ko]`: JSON의 `extensions` 배열 id 중 `isAdded == true`이고
  `lang`(소문자)이 지정 lang으로 시작하지 않는 소스만 삭제합니다. `deleted N non-<lang> extensions` 출력.
- `add-repo`: 해당 타입 목록에 `{name, website, jsonUrl, hidden:false}`를 추가합니다.
  같은 `jsonUrl`이 이미 그 목록에 있으면 추가하지 않고 `already exists: <url>`을 출력합니다.
- `rm-repo`: manga/anime/novel 세 목록에서 `jsonUrl`이 같은 항목을 모두 제거합니다.
  `removed N repo entries for <url>` 출력.

### install 동작

- `extensions` 배열의 각 항목은 `id`(숫자)와 `name`(문자열)이 필수입니다. 항목 검증 실패 시 즉시 중단합니다.
- 이미 `isAdded == true` 인 소스 id는 건너뜁니다(멱등).
- 같은 파일 안의 중복 id는 첫 항목만 반영합니다.
- `extension_repositories`의 세 목록(`mangaExtensionsRepo`, `animeExtensionsRepo`,
  `novelExtensionsRepo`)은 `jsonUrl` 기준으로 중복을 제거하고 추가합니다.
- 소스는 64개씩 청크로 `isar_json_import`합니다. 설정은 내보낸 JSON을 문자열 수준에서 수정해 되돌려 넣습니다.
- 전체가 하나의 쓰기 트랜잭션입니다. 실패하면 롤백되며, 실패 메시지에 백업 파일 경로가 표시됩니다.

### 안전장치

- **쓰기 직렬화**: 쓰기 명령은 `<db_dir>/.mgctl.lock`에 배타 `flock`을 잡고 실행됩니다(병렬 `add-ext` 시
  같은 ms 백업 충돌·`MdbxError (17): File exists` 방지). DB 열기 실패 시 400ms 후 1회 재시도합니다.
- **쓰기 전 자동 백업**: `mangayomiDb-<millis>-<pid>.isar` 파일을 백업 디렉터리에 복사합니다.
- **실행 중 앱 감지**: `/proc/<pid>/fd`에서 대상 `mangayomiDb.isar`를 열고 있는 프로세스를 찾아
  `database ... is open by <pid>(<comm>) — close Mangayomi first`로 거부합니다.
  (libmdbx가 DB를 열고 있는 동안 락을 잡으므로 실제 락 보유 여부를 그대로 확인합니다.
  읽기 명령(`status`/`search`/`verify`/`repos`/`backup`)도 같은 검사를 거치므로 검증은 앱 종료 중에만 가능합니다.)
- **단일 트랜잭션**: `isar_txn_begin(sync)` → 작업 → `isar_txn_finish(commit)`.
  중간 오류 시 트랜잭션 가드의 `Drop`이 abort를 호출합니다.
- **`mgctl verify`**: Isar 코어의 `isar_instance_verify`로 무결성 확인.

## 빌드

```sh
cargo build --release     # LTO fat, codegen-units=1, strip, panic=abort
cargo test                # 단위 테스트 17개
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

### 실측 결과 (v0.1.0 기준, 같은 DB, 같은 머신, median CPU ms)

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

## 릴리스 자산 (v0.2.0)

- `mgctl-v0.2.0-x86_64-linux` — Rust release 빌드 (`libisar.so` 내장, 단독 실행)
- `mgctl-v0.2.0-x86_64-linux-rattle-o3` / `...-rattle-wp` — Rattle 최적화 빌드 (`libisar.so`를 같은 디렉터리에 두고 실행)
- `libisar.so` — isar community 3.4.1 코어 (Rattle 빌드용, Apache-2.0)
- `SHA256SUMS` — 체크섬

(v0.1.0 자산은 이전 릴리스에 그대로 남아 있습니다.)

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
- v0.2.0 DB 사본(`total=2942 added=42, repos 5/1/2`)에서 `add-ext extensions/ko/Toonkor.js` →
  `updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0`, `total=2942 added=42` 유지(중복 0).
  재실행도 `updated` + 동일 개수. 새 JS → `added extension 2113418490`, 재실행 → `updated`·개수 유지,
  버전 수정 → `updated ... v1.0.0`, 같은 name+lang·다른 baseUrl → 같은 id 재사용.
- `rm-ext`(id/이름 부분일치), `cleanup-lang`(통제 1건, 다국어 4건), `add-repo`/중복/`rm-repo`,
  기존 `status`/`nsfw`/`repos`/`install`/`search`/`verify`/`backup` 회귀 모두 사본에서 확인.
- v0.2.0 Rattle `-O3`·`--whole-program` 빌드도 같은 시나리오에서 Rust와 출력·상태 패리티.
  Rattle이 쓴 소스를 Dart 모델로 읽어 필드 일치 확인.
- v0.2.0 실DB(앱 종료 확인, 15:21 KST; 외부 정리 후 `total=2934 added=34, repos 5/1/2`)에
  `add-ext extensions/ko/Toonkor.js` → `updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0`,
  적용 후 `total=2934 added=34`, `verify: ok`. 적용 전 백업은
  `~/ShareDrive/Hermes/.hermes/backups/mangayomi-db/mangayomiDb-1798179684807.isar`.

## 사용 예

```sh
# 현재 상태
mgctl --dir "$HOME/문서/Mangayomi/databases" status

# NSFW 켜기
mgctl --dir "$HOME/문서/Mangayomi/databases" nsfw on

# 확장 342개 + 저장소 3개 병합 (앱 종료 후)
mgctl --dir "$HOME/문서/Mangayomi/databases" install mangayomi_forked_merge.json

# 로컬 확장 등록/갱신 (멱등)
mgctl --dir "$HOME/문서/Mangayomi/databases" add-ext Toonkor.js
mgctl --dir "$HOME/문서/Mangayomi/databases" add-ext my-ext.js --type anime --lang ja --nsfw

# 소스 삭제 / 언어 정리
mgctl --dir "$HOME/문서/Mangayomi/databases" rm-ext "툰코 (Toonkor)"
mgctl --dir "$HOME/문서/Mangayomi/databases" rm-ext 77100001
mgctl --dir "$HOME/문서/Mangayomi/databases" cleanup-lang merge.json ko

# 저장소 추가/제거
mgctl --dir "$HOME/문서/Mangayomi/databases" add-repo manga "My Repo" https://example.com https://example.com/index.min.json
mgctl --dir "$HOME/문서/Mangayomi/databases" rm-repo https://example.com/index.min.json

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

Commands: `status`, `nsfw on|off`, `repos`, `install <backup.json>`, `add-ext <file.js>`,
`rm-ext <name|id>`, `cleanup-lang <json> [lang]`, `add-repo <type> <name> <website> <jsonUrl>`,
`rm-repo <jsonUrl>`, `search <text>`, `verify`, `backup [dest]`; global options `--dir`,
`--backup-dir`, `--libisar`.

Writes are guarded by an automatic DB backup (`mangayomiDb-<millis>-<pid>.isar`), an
exclusive `flock` on `<db_dir>/.mgctl.lock` (parallel writes serialize; DB open is retried
once after 400ms), an open-file lock check (`/proc/<pid>/fd`), and a single Isar write
transaction. `install` merges `extensions` and `extension_repositories` idempotently
(skipping `isAdded=true` ids and duplicate repo URLs). `add-ext` parses the first
`mangayomiSources` JS object (leniently), reuses an existing id for the same name+baseUrl
or name+lang (else FNV-1a 32-bit of name, NUL, baseUrl masked to 31 bits), and
imports/updates one local JavaScript source idempotently. Matching a non-local source
(`isLocal != true`) is refused unless `--force` is passed; local updates need no flag.
`scripts/probe.py` is the stdlib-only SPA/site probe helper (status, title, forms, script
URLs, `/api/...` candidates). `rm-ext` deletes by exact id or case-insensitive name
substring; `cleanup-lang` deletes added sources listed in a backup JSON whose lang does
not start with the kept language; `add-repo`/`rm-repo` merge/remove settings repository
entries by `jsonUrl`.

A Rattle port lives in `rattle/`; build it with `./rattle/build.sh o3` (see `rattle/README.md`).
Benchmarks: Rust release 51ms/50ms/83ms (status/search/install CPU median) vs Rattle `-O3`
50ms/51ms/102ms, with a 418 KB vs 2.19 MB binary.

## License

Apache-2.0. See `LICENSE` and `NOTICE` (bundled `libisar.so` from isar_community 3.4.1,
schema derived from Mangayomi Glitch).
