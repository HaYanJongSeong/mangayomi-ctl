#!/usr/bin/env bash
# Builds the Rattle port of mgctl.
#
# Usage: ./build.sh [dev|o3|wp] [output-name]
#   dev  baseline generator (fast compile, unoptimized)
#   o3   -O3 optimized per-crate objects (library crates rebuilt with -O3 too)
#   wp   -O3 --whole-program (every crate optimized as one)
#
# Requires:
#   RATTLE_DIR  rattle source checkout with build/rattle built
#               (default: ~/ShareDrive/Hermes/.hermes/tools/rattle/rattle)
#   RATTLE_LIB  folder holding core/os/access/heap/global/alloc/std .rti/.rtc/.rto/.rtb
#               (default: ./lib next to this script)
set -euo pipefail

MODE="${1:-o3}"
NAME="${2:-mgctl}"
ROOT="$(cd "$(dirname "$0")" && pwd)"
RATTLE_DIR="${RATTLE_DIR:-$HOME/ShareDrive/Hermes/.hermes/tools/rattle/rattle}"
RATTLE="$RATTLE_DIR/build/rattle"
LIB="${RATTLE_LIB:-$ROOT/lib}"
OUT="$ROOT/build"
O3LIB="$OUT/o3lib"
mkdir -p "$OUT" "$O3LIB"

if [ ! -x "$RATTLE" ]; then
  echo "rattle compiler not found at $RATTLE (set RATTLE_DIR)" >&2
  exit 1
fi
if [ ! -f "$LIB/core.rti" ]; then
  echo "rattle library files not found in $LIB (set RATTLE_LIB)" >&2
  exit 1
fi

LIB_FLAG="--library-crates core,os,access,heap,global,alloc,std"
DEPS=()
for c in core os access heap global alloc std; do
  DEPS+=(--interface "$LIB/$c.rti" --codegen-interface "$LIB/$c.rtc")
done

# 1. Bodies of the crate's own source.
"$RATTLE" bodies "${DEPS[@]}" $LIB_FLAG --crate-name "$NAME" --output "$OUT/$NAME.rtb" "$ROOT/src/main.rs"

# 2. Library objects for the optimized modes, rebuilt from the shipped .rtb
#    bodies so every object shares the same versions as the crate object.
build_one() {
  local name="$1"
  shift
  local ifaces=() bodies=("$O3LIB/$name.rtb") d
  for d in "$@"; do
    ifaces+=(--interface "$LIB/$d.rti" --codegen-interface "$LIB/$d.rtc")
    bodies+=("$O3LIB/$d.rtb")
  done
  "$RATTLE" object $LIB_FLAG "${ifaces[@]}" -O3 --crate-name "$name" --output "$O3LIB/$name.rto" "${bodies[@]}"
}

build_o3_libs() {
  local c
  for c in core os access heap global alloc std; do
    cp -f "$LIB/$c.rtb" "$O3LIB/$c.rtb"
  done
  build_one core
  build_one os core
  build_one access core os
  build_one global core
  build_one alloc core global
  build_one heap core access os
  build_one std core access alloc global heap os
}

LIB_OBJ=()
if [ "$MODE" = "dev" ]; then
  # 3a. Baseline object straight from the source.
  "$RATTLE" object "${DEPS[@]}" $LIB_FLAG --baseline --bodies "$OUT/$NAME.rtb" \
    --crate-name "$NAME" --output "$OUT/$NAME.rto" "$ROOT/src/main.rs"
  LIB_OBJ=("$LIB/core.rto" "$LIB/os.rto" "$LIB/access.rto" "$LIB/heap.rto" "$LIB/global.rto" "$LIB/alloc.rto" "$LIB/std.rto")
elif [ "$MODE" = "wp" ]; then
  # 3b. Whole-program: every crate's bodies are positional inputs, no interfaces.
  build_o3_libs
  "$RATTLE" object $LIB_FLAG -O3 --whole-program --crate-name "$NAME" --output "$OUT/$NAME.rto" \
    "$OUT/$NAME.rtb" "$O3LIB/core.rtb" "$O3LIB/os.rtb" "$O3LIB/access.rtb" "$O3LIB/global.rtb" "$O3LIB/alloc.rtb" "$O3LIB/heap.rtb" "$O3LIB/std.rtb"
  LIB_OBJ=()
else
  # 3c. Per-crate -O3 objects sharing one set of versions.
  build_o3_libs
  "$RATTLE" object "${DEPS[@]}" $LIB_FLAG -O3 --crate-name "$NAME" --output "$OUT/$NAME.rto" \
    "$OUT/$NAME.rtb" "$O3LIB/core.rtb" "$O3LIB/os.rtb" "$O3LIB/access.rtb" "$O3LIB/heap.rtb" "$O3LIB/global.rtb" "$O3LIB/alloc.rtb" "$O3LIB/std.rtb"
  LIB_OBJ=("$O3LIB/core.rto" "$O3LIB/os.rto" "$O3LIB/access.rto" "$O3LIB/heap.rto" "$O3LIB/global.rto" "$O3LIB/alloc.rto" "$O3LIB/std.rto")
fi

# 4. Imports object naming the foreign functions the program calls.
"$RATTLE" imports $LIB_FLAG --crate-name "$NAME" --output "$OUT/$NAME.imports.o" "$OUT/$NAME.rto" "${LIB_OBJ[@]}"

# 5. System linker builds the image: libc + libisar.so + the imports stub.
LIBISAR="${MGCTL_LIBISAR:-}"
if [ -z "$LIBISAR" ]; then
  for cand in "$ROOT/../rust/vendor/libisar.so" "$ROOT/../vendor/libisar.so" "$ROOT/vendor/libisar.so" "$HOME/ShareDrive/Hermes/.hermes/tools/mangayomi-ctl/rust/vendor/libisar.so"; do
    if [ -f "$cand" ]; then
      LIBISAR="$cand"
      break
    fi
  done
fi
cp -f "$LIBISAR" "$OUT/libisar.so"
cc "$OUT/$NAME.imports.o" "$OUT/libisar.so" -Wl,-rpath,'$ORIGIN' -o "$OUT/$NAME.image"

# 6. Join the Rattle program into the image.
"$RATTLE" link --unproved $LIB_FLAG --crate-name "$NAME" --output "$OUT/$NAME" --image "$OUT/$NAME.image" "$OUT/$NAME.rto" "${LIB_OBJ[@]}"
echo "built $OUT/$NAME"
