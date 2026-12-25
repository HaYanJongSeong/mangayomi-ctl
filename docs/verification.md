# 검증 로그 (2026-12-25, Miriam)

환경: Linux x86-64 (Bazzite 45), `rustc/cargo 1.100.1`, Isar core `3.4.1`
(`libmdbx v0.13.8-temp-upstream-fix`), DB 파일 `mangayomiDb.isar`.
쓰기 동작은 실제 DB의 **바이트 단위 사본**에서 먼저 검증한 뒤 실제 DB에도 적용했고,
결과는 Dart `isar_community 3.4.1` + 앱 모델로 다시 읽어 교차 확인했습니다.

## 1. 초기 스냅샷 사본 (47개 소스)

```
$ mgctl --dir COPY status
isar: 3.4.1 (libmdbx v0.13.8-temp-upstream-fix)
sources: total=47 added=40
settings: id=227 showNSFW=true
repos: manga=2 anime=1 novel=2

$ mgctl --dir COPY repos
manga:
  DC Toki Mangayomi Manga Native | https://dc-toki-mangayomi-manga.pages.dev/index.min.json | hidden=false
  DC Manhwa | https://dc-manhwa-29bc3f.espr.page/mangayomi/index.json | hidden=false
anime:
  DC Manhwa | https://dc-manhwa-29bc3f.espr.page/mangayomi/index.json | hidden=false
novel:
  DC Toki Mangayomi Novel | https://dc-toki-mangayomi-novel.pages.dev/index.min.json | hidden=false
  DC Manhwa | https://dc-manhwa-29bc3f.espr.page/mangayomi/index.json | hidden=false

$ mgctl --dir COPY search naver
905815046 | Naver 웹툰 | ko | v1.0.4 | added=true | manga

$ mgctl --dir COPY verify
verify: ok

$ mgctl --dir COPY --backup-dir B nsfw off
backup: .../mangayomiDb-1798176610.isar
showNSFW: true -> false
$ mgctl --dir COPY status | grep settings
settings: id=227 showNSFW=false
$ mgctl --dir COPY --backup-dir B nsfw on
showNSFW: false -> true
$ mgctl --dir COPY status | grep settings
settings: id=227 showNSFW=true

$ time mgctl --dir COPY --backup-dir B install mangayomi_forked_merge.json
backup: .../mangayomiDb-1798176617537.isar
installed 342 extensions (requested 342, already added 0, duplicate ids 0)
repos added: manga=1 anime=1 novel=1
repos total: manga=3 anime=2 novel=3
real 0m0.499s

$ mgctl --dir COPY status
sources: total=389 added=382
settings: id=227 showNSFW=true
repos: manga=3 anime=2 novel=3

$ mgctl --dir COPY --backup-dir B install mangayomi_forked_merge.json   # 재실행(멱등)
installed 0 extensions (requested 342, already added 342, duplicate ids 0)
repos added: manga=0 anime=0 novel=0
repos total: manga=3 anime=2 novel=3

$ mgctl --dir COPY verify
verify: ok
```

Dart 모델로 결과 확인(같은 사본):

```
$ dart run bin/check.dart COPY
dart read: total=389 added=382
source 554316969: name=Anikiga lang=tr ver=0.1.4 added=true itemType=ItemType.manga repo=Mangayomi Forked code=15265
settings: showNSFW=true repos manga=3 anime=2 novel=3 last=Mangayomi Forked
```

## 2. 최신 스냅샷 사본 + 사전 조작 (Rust/Rattle 패리티)

실제 DB의 최신 사본에서 Dart로 `isAdded=true` 소스 5개를 삭제하고,
`Mangayomi Forked` 저장소 3개를 설정에서 제거한 뒤(사전 상태: `total=2940 added=40`,
`repos 5/1/2`) 각 빌드로 `install` 실행:

| 빌드 | install 출력 |
|---|---|
| Rust release | `installed 5 extensions (requested 342, already added 337, duplicate ids 0)` / `repos added: manga=1 anime=1 novel=1` / `repos total: manga=6 anime=2 novel=3` |
| Rattle dev | 동일 |
| Rattle -O3 | 동일 |
| Rattle -O3 --whole-program | 동일 |

각 실행 후 `status`는 모두 `total=3282 added=382, showNSFW=true, repos manga=6 anime=2 novel=3`,
재실행은 모두 `installed 0`, `verify: ok`. Rattle이 쓴 사본을 Dart 모델로 읽어도
`Anikiga` 소스와 설정 3/2/3이 정상이었습니다.

락 감지 확인: 앱이 실제 DB를 열고 있을 때

```
$ mgctl --dir /home/Miriam/문서/Mangayomi/databases status
mgctl: database .../mangayomiDb.isar is open by 2029265(mangayomi-glitc), 2029271(mangayomi_glitc) — close Mangayomi first
```

## 3. Rattle 최적화 벤치마크

측정: 같은 DB 사본에서 명령별로 워밍업 후 반복 실행, CPU 시간(user+sys) 중앙값(ms).
`install`은 템플릿 사본을 매 실행 새로 만들어 그 위에서 측정(복사 시간 제외).

| 빌드 | 크기 | status | search naver | repos | verify | nsfw | install |
|---|---:|---:|---:|---:|---:|---:|---:|
| Rust release (LTO, strip, panic=abort) | 2,190,952 B | 51.1 | 50.4 | 41.1 | 41.1 | 43.8 | 83.2 |
| Rattle baseline (`dev`) | 1,034,432 B | 261.9 | 271.2 | 48.5 | 52.9 | 66.5 | 1245.7 |
| Rattle `-O3` | 418,032 B | 49.8 | 50.7 | 38.7 | 41.3 | 55.8 | 102.2 |
| Rattle `-O3 --whole-program` | 402,544 B | 50.2 | 50.4 | 39.9 | 40.1 | 56.5 | 104.8 |

- 읽기 명령은 Isar 인스턴스 열기(~40ms)가 대부분이라 Rust release와 Rattle O3가 사실상 같음.
- Rattle O3/WP 바이너리는 Rust release보다 약 5.4배 작고 `install`은 약 20% 느림.
- Rattle baseline은 JSON 문자열 스캔이 최적화되지 않아 크게 느림.

빌드 시간(참고): Rust release 6.1s, Rattle dev 0.16s, Rattle o3 5.6s(라이브러리 -O3 재컴파일 포함),
Rattle wp 6.0s.

## 4. 실제 DB 적용 (2026-12-25 14:52 KST)

세션 중에는 Mangayomi 앱 프로세스가 실제 DB를 열고 있어 락 가드가 명령을 거부했고,
앱이 닫힌 틈에 실제 DB에 그대로 적용했습니다.

```
$ mgctl --dir /home/Miriam/문서/Mangayomi/databases status      # 적용 전
isar: 3.4.1 (libmdbx v0.13.8-temp-upstream-fix)
sources: total=2941 added=41
settings: id=227 showNSFW=true
repos: manga=5 anime=1 novel=2

$ mgctl --dir ... --backup-dir ~/ShareDrive/Hermes/.hermes/backups/mangayomi-db nsfw on
backup: .../mangayomiDb-1798177963537.isar
showNSFW: true -> true

$ mgctl --dir ... --backup-dir ... install mangayomi_forked_merge.json
backup: .../mangayomiDb-1798177963883.isar
installed 341 extensions (requested 342, already added 1, duplicate ids 0)
repos added: manga=1 anime=1 novel=1
repos total: manga=6 anime=2 novel=3

$ mgctl --dir ... status                                         # 적용 후
sources: total=3282 added=382
settings: id=227 showNSFW=true
repos: manga=6 anime=2 novel=3
```

적용 후 사본으로 `verify: ok` 확인, Dart 모델로도 확인:

```
dart read: total=3282 added=382
source 554316969: name=Anikiga lang=tr ver=0.1.4 added=true itemType=ItemType.manga repo=Mangayomi Forked code=15265
settings: showNSFW=true repos manga=6 anime=2 novel=3 last=Mangayomi Forked
```

적용 전 백업(5MB 스냅샷, verify ok)은 `~/ShareDrive/Hermes/.hermes/backups/mangayomi-db/` 에
보관했습니다(14:52 2개, 14:56 재적용분 2개).

참고: 실제 DB 상태는 세션 중 외부 요인(앱 실행, 다른 작업의 복원/정리)으로 여러 번 바뀌었습니다
(`total=3282 added=382 repos 6/2/3` ↔ `total=2941 added=41 repos 5/1/2`).
14:52 적용·검증 후 14:55경 외부에서 `db-backups/mangayomiDb-145519-preclean.isar` 백업과 함께
DB가 `2941/41/5-1-2`로 되돌아가 있어, 14:56 앱이 닫힌 상태에서 **다시 적용**했습니다:

```
$ mgctl --dir ... install mangayomi_forked_merge.json
installed 341 extensions (requested 342, already added 1, duplicate ids 0)
repos added: manga=1 anime=1 novel=1
repos total: manga=6 anime=2 novel=3
$ mgctl --dir ... status
sources: total=3282 added=382
settings: id=227 showNSFW=true
repos: manga=6 anime=2 novel=3
$ mgctl --dir ... verify
verify: ok
```

재적용 후 사본을 Dart 모델로 다시 읽어 `Anikiga` 소스와 설정 6/2/3을 확인했고,
20초 뒤에도 상태가 유지됨을 확인했습니다.

## 5. v0.2.0 확장/저장소 관리 명령 검증 (2026-12-25)

추가 명령: `add-ext`, `rm-ext`, `cleanup-lang`, `add-repo`, `rm-repo` (Rust + Rattle 구현 동일).
단위 테스트 17개(`cargo test`), `cargo clippy --all-targets -- -D warnings` 통과.

### 5.1 DB 사본 검증 (Rust release)

기준 사본: 실제 DB의 바이트 사본 `total=2942 added=42, showNSFW=true, repos 5/1/2`.
`extensions/ko/Toonkor.js`(7,411 B, `const mangayomiSources` 1개)로 재적용:

```
$ mgctl --dir COPY --backup-dir B add-ext extensions/ko/Toonkor.js
backup: B/mangayomiDb-1798179393881.isar
updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0
$ mgctl --dir COPY status
sources: total=2942 added=42
settings: id=227 showNSFW=true
repos: manga=5 anime=1 novel=2
$ mgctl --dir COPY --backup-dir B add-ext extensions/ko/Toonkor.js   # 재실행
updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0
# status: total=2942 added=42 (중복 0)
$ mgctl --dir COPY verify
verify: ok
```

새 확장 추가/갱신 (`test-ext.js`: name `테스트 확장 (Test)`, lang ja, baseUrl https://test.example, itemType 0):

```
$ mgctl --dir COPY --backup-dir B add-ext test-ext.js --type anime
added extension 2113418490 | 테스트 확장 (Test) | ja | anime | v0.9.0
# status: total=2943 added=43
$ mgctl --dir COPY --backup-dir B add-ext test-ext.js --type anime
updated extension 2113418490 | 테스트 확장 (Test) | ja | anime | v0.9.0   # total=2943 added=43
# version을 0.9.0 -> 1.0.0으로 고친 뒤
$ mgctl --dir COPY --backup-dir B add-ext test-ext.js --type anime
updated extension 2113418490 | 테스트 확장 (Test) | ja | anime | v1.0.0
# name+lang 같고 baseUrl만 다른 경우(--base-url https://other.example)도 같은 id 재사용
updated extension 2113418490 | 테스트 확장 (Test) | ja | anime | v1.0.0
# --name "다른 테스트" --lang ko --base-url https://third.example --icon-url ... --nsfw
added extension 939369674 | 다른 테스트 | ko | manga | v1.0.0
# status: total=2944 added=44
```

`rm-ext`:

```
$ mgctl --dir COPY --backup-dir B rm-ext 2113418490
removed source 2113418490 | 테스트 확장 (Test) | added=true
removed 1 source(s)
$ mgctl --dir COPY --backup-dir B rm-ext "다른 테스트"
removed source 939369674 | 다른 테스트 | added=true
removed 1 source(s)
# status: total=2942 added=42
$ mgctl --dir COPY --backup-dir B rm-ext "존재하지않는확장"
mgctl: rm-ext failed and was rolled back; backup kept at B/...isar: no source matched `존재하지않는확장`  (exit 1)
```

`cleanup-lang` 통제(ko 77100001 + ja 2113418490을 담은 JSON):

```
$ mgctl --dir COPY2 --backup-dir B add-ext test-ext.js --type anime
added extension 2113418490 | 테스트 확장 (Test) | ja | anime | v1.0.0    # total=2943 added=43
$ mgctl --dir COPY2 --backup-dir B cleanup-lang cleanup.json
deleted 1 non-ko extensions
$ mgctl --dir COPY2 status
sources: total=2942 added=42
$ mgctl --dir COPY2 search 툰코
77100001 | 툰코 (Toonkor) | ko | v1.0.0 | added=true | manga
$ mgctl --dir COPY2 verify
verify: ok
```

다국어 4건(en/ja added 4개 id + ko Toonkor) JSON:

```
$ mgctl --dir COPY --backup-dir B cleanup-lang cleanup2.json
deleted 4 non-ko extensions
$ mgctl --dir COPY status
sources: total=2938 added=38
$ mgctl --dir COPY verify
verify: ok
```

`add-repo`/`rm-repo`:

```
$ mgctl --dir COPY --backup-dir B add-repo manga "Test Repo" https://example.com https://example.com/index.min.json
added repo [manga] Test Repo -> https://example.com/index.min.json
# repos: manga=6 anime=1 novel=2
$ mgctl --dir COPY --backup-dir B add-repo manga "Test Repo" https://example.com https://example.com/index.min.json
already exists: https://example.com/index.min.json               # repos: manga=6
$ mgctl --dir COPY --backup-dir B add-repo anime "Test Repo" https://example.com https://example.com/index.min.json
added repo [anime] Test Repo -> https://example.com/index.min.json  # repos: manga=6 anime=2 novel=2
$ mgctl --dir COPY --backup-dir B rm-repo https://example.com/index.min.json
removed 2 repo entries for https://example.com/index.min.json
# repos: manga=5 anime=1 novel=2
$ mgctl --dir COPY --backup-dir B rm-repo https://example.com/index.min.json
removed 0 repo entries for https://example.com/index.min.json
$ mgctl --dir COPY verify
verify: ok
```

기존 명령 회귀(새 사본):

```
$ mgctl --dir REG --backup-dir B nsfw off   -> showNSFW: true -> false
$ mgctl --dir REG --backup-dir B nsfw on    -> showNSFW: false -> true
$ mgctl --dir REG --backup-dir B install mangayomi_forked_merge.json
installed 341 extensions (requested 342, already added 1, duplicate ids 0)
repos added: manga=1 anime=1 novel=1 ; repos total: manga=6 anime=2 novel=3
# status: total=3283 added=383
# 재실행: installed 0 extensions (requested 342, already added 342, duplicate ids 0), repos added 0
$ mgctl --dir REG search naver  # 정상, verify: ok, backup: 정상
```

락 가드: `mangayomi-holder` comm으로 사본 DB를 연 프로세스가 있는 동안 `add-ext`가
`database ... is open by <pid>(mangayomi-holde) — close Mangayomi first`로 거부됨(exit 1).
존재하지 않는 파일/헤더 없는 JS도 오류로 롤백(백업 경로 표시).

Dart 모델 교차 확인(사본, `isar_community 3.4.1` + 앱 `Source` 모델):

```
source 2113418490: name=테스트 확장 (Test) lang=ja ver=1.0.0 added=true active=true local=true
  nsfw=true manga=false itemType=ItemType.anime scl=SourceCodeLanguage.javascript supportLatest=true
  appMin=0.5.0 obsolete=false verLast=1.0.0 headers="" codeLen=359 updatedAt=1798179481097
  notes=테스트용 baseUrl=https://test.example icon=https://test.example/icon.png
  sourceCodeUrl=https://test.example typeSource=single
source 77100001 (Toonkor add-ext 후): notes=mango59 웹툰 목록 기반 자동 생성, codeLen=7367, updatedAt=1798179394191
```

### 5.2 Rattle 빌드 패리티

`rattle/build.sh o3 mgctl_o3` / `wp mgctl_wp` 빌드 성공, `--version`은 `mgctl 0.2.0`.
사본에서 같은 시나리오 실행 결과가 Rust와 동일:

- `add-ext Toonkor.js` → `updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0`, 총계 유지
- 새 확장 → 같은 해시 id `2113418490`으로 `added`/재실행 `updated`, `--type anime` 반영
- `rm-ext 2113418490` → `removed 1 source(s)`; `add-repo`/중복 `already exists`/`rm-repo` 2건 제거
- 통제 `cleanup-lang` → `deleted 1 non-ko extensions`, `verify: ok`
- Rattle이 쓴 확장을 Dart 모델로 읽음: 필드 일치(단, `updatedAt`은 `...000` 초 단위×1000)

### 5.3 실제 DB 적용 (15:21 KST)

앱 프로세스 없음 확인 후, 기존 백업 디렉터리로 자동 백업하며 적용:

```
$ mgctl --dir /home/Miriam/문서/Mangayomi/databases status     # 전 (15:21; 외부 정리 후 상태)
sources: total=2934 added=34
settings: id=227 showNSFW=true
repos: manga=5 anime=1 novel=2

$ mgctl --dir /home/Miriam/문서/Mangayomi/databases \
    --backup-dir ~/ShareDrive/Hermes/.hermes/backups/mangayomi-db add-ext extensions/ko/Toonkor.js
backup: .../mangayomiDb-1798179684807.isar
updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0

$ mgctl --dir ... status
sources: total=2934 added=34
settings: id=227 showNSFW=true
repos: manga=5 anime=1 novel=2
$ mgctl --dir ... search 툰코
77100001 | 툰코 (Toonkor) | ko | v1.0.0 | added=true | manga
$ mgctl --dir ... verify
verify: ok
```

참고: 세션 초(15:05 경) 실제 DB는 `total=2942 added=42`였으나, 15:18:35 외부 작업으로
`2934/34`로 바뀌어 있었음(앱 프로세스는 없었음). 위 적용은 그 시점의 실제 상태 기준이며
`add-ext`가 id 77100001을 재사용해 중복을 만들지 않았음(적용 전후 counts 동일).
적용 전 백업: `~/ShareDrive/Hermes/.hermes/backups/mangayomi-db/mangayomiDb-1798179684807.isar` (5,242,880 B).

## 6. v0.2.1 P0/P1 수정 검증 (2026-12-25)

### 6.1 단위 테스트·정적 검사

- `cargo test` → 18 passed (기존 17 + `guard_refuses_non_local_without_force`, schema `isLocal=13` 단언)
- `cargo clippy --all-targets -- -D warnings` 통과, `cargo fmt --check` 통과
- `cargo build --release` → `mgctl 0.2.1`
- Rattle `./rattle/build.sh o3 mgctl_o3` / `wp mgctl_wp` → 둘 다 `mgctl 0.2.1`

### 6.2 P0-2 add-ext 덮어쓰기 가드 (DB 사본)

사본: `scratch/collab/p0fix-test/db` (작업 시점 실DB 스냅샷 `total=2951 added=51`, 실DB 무변경).

- 공식 행 대상(`name=MangaDex, lang=hr, baseUrl=https://mangadex.org`) `--force` 없이:
  `refusing to overwrite non-local source 21739152 \`MangaDex\` (hr): isLocal=false; pass --force to override an official/repository source`
  → exit 1, `sources: total=2951 added=51` 유지.
- 로컬 행 대상 `extensions/ko/Toonkor.js` → `updated extension 77100001 | 툰코 (Toonkor) | ko | manga | v1.0.0` (무옵션 갱신 정상)
- 공식 행 대상 + `--force` → `updated extension 21739152 | MangaDex | hr | manga | v9.9.9` (명시 시에만 허용)
- Rattle `mgctl_o3`/`mgctl_wp`도 같은 사본 시나리오에서 동일 거부 메시지·exit 1·로컬 갱신 확인.

### 6.3 P1 flock 직렬화·pid 백업

- 사본(`db2`, `added=51`)에서 서로 다른 로컬 확장 `Test ParA`/`Test ParB`를 동시에 `add-ext`
  (공통 `--backup-dir backups2`) → 둘 다 rc=0, `added extension 1510630458`/`188966764`,
  최종 `total=2953 added=53`. `MdbxError (17): File exists` 없음.
- 백업 파일명 `mangayomiDb-1798181646740-2185335.isar`, `mangayomiDb-1798181646818-2185336.isar` (millis-pid).
- `<db_dir>/.mgctl.lock` 생성 확인. DB 열기 실패 시 400ms 후 1회 재시도 코드 추가(강제 오류 시나리오는 코드 검토).

### 6.4 scripts/probe.py

- 로컬 HTTP 픽스처(`title`/`meta generator`/`form action`/`input name`/`script src`/`.m3u8`/inline `/api/...`)
  → `status=200`, `title="SPA Fixture &amp; Test"`, `gen="FixtureGen 1.0"`, `forms=["/search"]`,
  `inputs=["q"]`, `scripts=["/assets/app.js"]`, `m3u8=true`, `api=["/api/bootstrap?v=1"]`.
- `live.json` 앞 3건 실프로브 → `3HENTAI` 200(HTML 저장), `AsmHentai` 오류 기록 후 계속, `DLsite` 200.
- 스킬 `mangayomi-ctl`의 v0.3.0 `probe`/`ext-new` 명령 표기 제거, `mango-site-extension`은 host 기준 중복 규칙으로 갱신.

## 7. v0.2.x 영상 재생 검증 (`check-video` / `verify-all`, 2026-12-25)

### 7.1 도구 구현·정적 검사

- `src/video.rs`: 순수 Rust HTTP(ureq 3.5 + rustls, curl 없음) 2-프로브(UA만 / UA+Referer),
  `Range: bytes=0-524287`, MP4/TS/WebM/FLV/AVI/이미지/HTML magic, HLS 마스터→변형 1회 추적,
  세그먼트 확인, `#EXT-X-KEY:AES-128` Rust 복호화 + `#EXT-X-MAP` init 결합, 외부 ffprobe/ffmpeg 디코드(rc=0),
  5xx/429·단문 응답·연결 리셋 재시도. JSON 출력.
- `src/verify_all.rs`: DB `isAdded=true && itemType=1` 소스 목록(읽기 전용) + `extensions/ko/*.js` 매칭,
  harness JSON(`out_*.json`, `videos` 배열/`raw` JSON, `127.0.0.1:18080/p?u=` 프록시 해제) URL 추출,
  워커 24개 병렬 매트릭스, 판정·사유 분류, JSON 저장.
- `cargo test --release` → 22 passed (신규 video 단위 테스트 4개 포함)
- `cargo clippy --all-targets -- -D warnings` 통과, `cargo fmt --check` 통과
- `cargo build --release` → `mgctl 0.2.1`
- Rattle `./rattle/build.sh o3 mgctl_o3` → rc=0, `mgctl 0.2.1` (6s; `libisar.so` 탐색 경로 수정)
- 단일 URL 실측:
  - AV조아(sg2389sgjjsk352.org) → UA 403 / Referer 206 mp4, 디코드 h264 1280x720 rc=0 → `통과(Referer 필요)`
  - 레고티비·링크애니·티비몬(AES-128 + 위장 확장자 .png/.gif/.css HLS) → 복호화 후 h264 1920x1080 rc=0 → 통과
  - 야동몬 cdn.namucdn.org(무서명) → 403 토큰필요 / sign API(`/api/video/sign?key=...`) 반환 URL → 206 mp4 rc=0
  - vod.catopolice.com HLS → UA만 200 + 세그먼트 TS 복호화 디코드 h264 1280x720 rc=0, Referer 403 → `통과(Referer 금지: UA만)`

### 7.2 전수조사 (DB added=true 영상 확장 31개)

- DB 스냅샷: `scratch/collab/verify-all-1225/snapshot` (앱 실행 중이라 최신 백업 사본 사용, 실DB 무변경)
- harness: `verify-all-1225/harness`에 31개 최신 실행 결과(out 31개) + 기존 `playback-audit-1225/out`, `out2`,
  `retry-fix-1225`, `bulk-ext-1225` 결과 145개 JSON 재사용.
- 실행: `mgctl --dir <snapshot> verify-all --ext-dir extensions/ko --results ... --workers 24 --timeout 15 --json report3.json`
- 결과: **총 31 | 통과 18 | 실패 13**
  - 통과: AV조아, XX조아, 야통령, 별별티비, 왕부랄(Referer 필요), 좋은티비·티비좋아·티비차차(Referer 금지: UA만),
    야동몬·야동위키(sign API 패치 후), 레고티비·링크애니·티비몬(AES HLS 복호화), IPTV, PigAV, XVIDEOS,
    라이브 TV·라디오, 삼성 TV 플러스
  - 실패: AV핑유걸 404, Faapy 200 1x1 GIF(43B), OnlyHentaiStuff 404, 야동데이 403 Referer(업스트림 403),
    무비코·애니365 harness videos=0, 애니라이프·애니위크·티비룸·티비착 harness 403/차단,
    애니24·티비위키 harness 연결불가, Jellyfin 설정 필요
- 소스 패치(파일 반영, DB는 앱 종료 후 add-ext 대기): Avjoa·Xxjoa·Yadongday·Ani365 getVideoList에 Referer 추가,
  Yadongwiki에 `/api/video/sign` 블록 추가.
- 산출물: `~/ShareDrive/Hermes/.hermes/cache/scratch/collab/verify-all-1225/{report3.json,table3.txt,harness/}`
