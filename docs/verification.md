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
