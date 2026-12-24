#!/usr/bin/env bash
# Shared helpers for the CMake demo walkthrough scripts (demo.sh, repair.sh).
# This file is sourced, not executed directly.

libscope_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

# Remember the current walkthrough stage so failures name it.
libscope_stage() {
  libscope_stage_name=$1
  echo "==> $1"
}

# Fail the walkthrough naming the stage; pass the captured output to print it.
libscope_fail() {
  echo "FAIL [$libscope_stage_name]: $*" >&2
  exit 1
}

# Run a command that must succeed; on failure print its captured output.
libscope_expect() {
  local out status
  set +e
  out=$("$@")
  status=$?
  set -e
  [ "$status" -eq 0 ] || libscope_fail "expected exit 0, got $status: $out"
  printf '%s' "$out"
}

# Configure one demo variant in its own build directory and request the
# codemodel-v2 reply so the CLI can inspect artifacts later. Does not build.
# usage: libscope_configure_variant WORK_DIR OFF|ON
libscope_configure_variant() {
  local work=$1 variant=$2
  local b="$work/$variant"
  mkdir -p "$b/.cmake/api/v1/query"
  touch "$b/.cmake/api/v1/query/codemodel-v2"
  cmake -S "$libscope_root/example" -B "$b" \
    -DLIBSCOPE_REPAIRED="$variant" --graphviz="$b/targets.dot" \
    || libscope_fail "cmake configure failed for variant $variant"
}

# Build a previously configured variant directory.
# usage: libscope_build_variant WORK_DIR OFF|ON
libscope_build_variant() {
  local work=$1 variant=$2
  cmake --build "$work/$variant" || libscope_fail "cmake build failed for variant $variant"
}
