# Rattle 빌드 (Rattle port)

`mgctl`의 Rattle 구현입니다. Rattle은 Rust와 문법이 비슷한 의존적 타입 언어/컴파일러
([github.com/anthropics/rattle](https://github.com/anthropics/rattle), 2026 리서치 프리뷰)로,
`#![dialect(Rust)]` / `.rs` 파일은 Rust 다이얼렉트로 컴파일됩니다.

이 디렉터리의 코드는 Rust 크레이트(`../src`)와 같은 기능(status/nsfw/repos/search/verify/backup/install/
add-ext/rm-ext/cleanup-lang/add-repo/rm-repo)을
Rattle Rust 다이얼렉트로 다시 쓴 것이며, 외부 크레이트(clap/serde_json 등) 없이 표준 라이브러리와
`libisar.so` C FFI만 사용합니다.

모든 쓰기 명령은 Rust 빌드와 동일하게 `<db_dir>/.mgctl.lock` `flock` 직렬화, DB 열기 실패 시 1회 재시도,
백업 파일명 `<millis>-<pid>`를 적용하고, `add-ext`는 비-local 기존 행을 `--force` 없이 거부합니다.

## 파일 구성

| 파일 | 역할 |
|---|---|
| `src/main.rs` | CLI 인자 파싱, 기본 DB 경로(XDG 문서 폴더), 명령 디스패치 |
| `src/ffi.rs` | `libisar.so` C ABI `unsafe extern "C"` 선언 |
| `src/db.rs` | Isar 인스턴스/컬렉션/트랜잭션 래퍼, JSON import/export, id 일괄 삭제(`isar_delete_all`) |
| `src/obj.rs` | Isar 오브젝트 바이너리 디코딩(bool/byte/string) |
| `src/json.rs` | 문자열 인식 JSON 텍스트 스캐너(배열 원소 분리, 멤버 추출, 치환) |
| `src/cmds.rs` | status/nsfw/repos/search/verify/install/add-repo/rm-repo 구현 |
| `src/ext.rs` | JS `mangayomiSources` 관대한 파서, add-ext/rm-ext/cleanup-lang, JSON 문자열 이스케이프 |
| `src/backup.rs` | 백업 복사, `/proc/<pid>/fd` 기반 DB 락 검사 |
| `src/util.rs` | C 문자열 변환, 오류 메시지, 소문자 변환 |
| `src/schema_data.rs` | `schema.json` + 스키마 상수(생성 파일) |

## 준비물

1. **Rattle 컴파일러**: rattle 저장소를 소스에서 부트스트랩해 `build/rattle` 생성
   (저장소 README 기준 수 시간 소요). `RATTLE_DIR`로 경로 지정, 기본값은
   `~/ShareDrive/Hermes/.hermes/tools/rattle/rattle`.
2. **Rattle 라이브러리 산출물** (`rattle/lib/`):
   - `core`, `os`, `access`, `heap`, `global`, `alloc`, `std` 크레이트의
     `.rti`(인터페이스), `.rtc`(코드젠 인터페이스), `.rtb`(바디) 파일.
     rattle 저장소에서 `bazel build --output_groups=code //library/{core,os,access,heap,global,alloc,std}`
     실행 후 `bazel-bin/external/rattle+/library/<crate>/` 에서 복사합니다.
   - `dev` 모드(비최적화)는 추가로 각 크레이트의 baseline 오브젝트 `.rto` 가 필요합니다.
     (o3/wp 모드는 `.rtb`에서 라이브러리를 다시 -O3로 컴파일하므로 `.rto` 불필요)
3. `libisar.so` (저장소의 `../vendor/libisar.so` 또는 `MGCTL_LIBISAR`).

## 빌드

```sh
./build.sh o3  mgctl_o3   # -O3 (크레이트별, 라이브러리도 -O3로 재컴파일)
./build.sh wp  mgctl_wp   # -O3 --whole-program
./build.sh dev mgctl_dev  # --baseline (비최적화)
```

`build/` 에 결과 바이너리, `.image`, `libisar.so` 사본이 생성됩니다.
Rattle 바이너리는 `rpath=$ORIGIN`으로 `libisar.so`를 찾으므로, 배포할 때는 바이너리와
`libisar.so`를 같은 디렉터리에 두거나 `LD_LIBRARY_PATH`로 지정하세요.

## 빌드 단계 (build.sh가 하는 일)

Rattle CLI는 외부 함수(`extern "C"`)를 쓰는 프로그램을 `build` 한 번으로 링크하지 못하고
(`build`는 `--image`를 받지 않음), 다음 단계를 수동으로 실행해야 합니다.

1. `rattle bodies` — 크레이트의 바디(.rtb) 생성
2. `rattle object -O3` — 앱 크레이트와 라이브러리 크레이트들의 오브젝트(.rto) 생성
   (라이브러리는 `.rtb` + 의존 크레이트 인터페이스로 -O3 재컴파일해 버전을 일치시킴;
   `--whole-program`은 모든 `.rtb`를 한 번에 넘기고 `--interface` 없이 실행)
3. `rattle imports` — 외부 함수 이름을 담은 `imports.o` 생성
4. `cc imports.o libisar.so -Wl,-rpath,$ORIGIN -o NAME.image` — 시스템 링커로 이미지 생성
5. `rattle link --unproved --image NAME.image` — Rattle 프로그램을 이미지에 결합

## 제약

- Rattle은 crates.io 의존성을 지원하지 않아 clap/serde_json 없이 직접 구현했습니다.
- Rattle은 x86-64 Linux만 지원하며, 이 빌드는 증명 없는(`--unproved`) 빌드입니다.
- `libisar.so` 동적 링크가 필요합니다.
- Rust 버전(`../src`)과 동작은 동일하지만, 스키마 속성 인덱스는 `schema_data.rs`의 상수를 사용합니다.
  스키마를 바꾸면 `schema_data.rs`도 다시 생성해야 합니다.
- `check-video`/`verify-all`은 **Rust 크레이트 전용**입니다(ureq+rustls, AES-128, ffmpeg 게이트).
  Rattle은 crates.io 의존성·TLS를 지원하지 않아 이 두 명령은 Rattle 포트에 넣지 않았고,
  기존 명령은 `./build.sh o3`로 계속 빌드·동작합니다.
- `build.sh`는 `libisar.so`를 `../rust/vendor/libisar.so` → `../vendor/libisar.so` → `vendor/libisar.so` 순으로 찾습니다.
- `add-ext`가 기록하는 `updatedAt`은 Rattle 빌드에서 초 단위(`time()`×1000)로 기록되어 ms 끝자리가 `000`입니다.
  Rust 빌드는 실제 ms입니다.
