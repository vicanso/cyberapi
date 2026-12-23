#!/usr/bin/env bash
# Verify that an ELF binary requires no glibc symbol version newer than
# <max-glibc-version>, and optionally check that DT_NEEDED entries only
# reference the minimal glibc / libgcc runtime libraries or the GUI runtime
# allowlist.
#
# Usage:
#   scripts/check-glibc.sh [--strict-needed | --gui-needed] <elf-binary> <max-glibc-version>
set -euo pipefail

usage() {
  echo "usage: $0 [--strict-needed | --gui-needed] <elf-binary> <max-glibc-version>" >&2
  exit 2
}

needed_mode=""
while [ $# -gt 0 ]; do
  case "$1" in
    --strict-needed)
      if [ -n "$needed_mode" ] && [ "$needed_mode" != "strict" ]; then
        echo "error: --strict-needed and --gui-needed cannot be combined" >&2
        usage
      fi
      needed_mode="strict"
      shift
      ;;
    --gui-needed)
      if [ -n "$needed_mode" ] && [ "$needed_mode" != "gui" ]; then
        echo "error: --strict-needed and --gui-needed cannot be combined" >&2
        usage
      fi
      needed_mode="gui"
      shift
      ;;
    -h | --help)
      usage
      ;;
    --)
      shift
      break
      ;;
    -*)
      echo "unknown option: $1" >&2
      usage
      ;;
    *)
      break
      ;;
  esac
done

[ $# -eq 2 ] || usage
BIN=$1
MAX_VER=$2

if ! command -v readelf >/dev/null 2>&1; then
  echo "error: readelf is required to inspect ELF symbol versions" >&2
  exit 1
fi

if [ ! -f "$BIN" ]; then
  echo "error: binary not found: $BIN" >&2
  exit 1
fi

if ! printf '%s\n' "$MAX_VER" | grep -Eq '^[0-9]+(\.[0-9]+)*$'; then
  echo "error: invalid max glibc version: $MAX_VER" >&2
  exit 1
fi

ver_info=$(readelf --version-info -W "$BIN")
needed_raw=$(readelf -d -W "$BIN")

ver_result=$(
  printf '%s\n' "$ver_info" | awk -v max="$MAX_VER" '
    function ver_gt(a, b,    pa, pb, na, nb, i, va, vb) {
      na = split(a, pa, ".")
      nb = split(b, pb, ".")
      for (i = 1; i <= (na > nb ? na : nb); i++) {
        va = (i <= na ? pa[i] + 0 : 0)
        vb = (i <= nb ? pb[i] + 0 : 0)
        if (va > vb) return 1
        if (va < vb) return 0
      }
      return 0
    }
    BEGIN {
      in_needs = 0
      count = 0
      max_seen = ""
      bad = ""
      private_found = 0
    }
    /^Version needs section/ {
      in_needs = 1
      next
    }
    /^[^[:space:]]/ {
      in_needs = 0
    }
    in_needs && /Name:[[:space:]]+GLIBC_/ {
      for (i = 1; i <= NF; i++) {
        if ($i == "Name:" && (i + 1) <= NF) {
          tok = $(i + 1)
          if (tok ~ /^GLIBC_/) {
            ver = substr(tok, 7)
            count++
            if (ver == "PRIVATE" || ver !~ /^[0-9]+(\.[0-9]+)*$/) {
              private_found = 1
              bad = (bad == "" ? tok : bad ", " tok)
            } else {
              if (max_seen == "" || ver_gt(ver, max_seen)) {
                max_seen = ver
              }
              if (ver_gt(ver, max)) {
                bad = (bad == "" ? tok : bad ", " tok)
              }
            }
          }
        }
      }
    }
    END {
      if (count == 0) {
        printf "ERR_NONE\n"
        exit 0
      }
      if (private_found || bad != "") {
        printf "ERR_MAX|%s|%s\n", max_seen, bad
        exit 0
      }
      printf "OK|%s|%d\n", max_seen, count
    }
  '
)

IFS='|' read -r status field1 field2 <<<"$ver_result"
case "$status" in
  OK)
    max_seen=$field1
    ver_count=$field2
    ;;
  ERR_NONE)
    echo "error: no GLIBC_* version requirements found in $BIN (.gnu.version_r)" >&2
    exit 1
    ;;
  ERR_MAX)
    echo "error: $BIN requires forbidden/too-new glibc versions (allowed <= GLIBC_${MAX_VER}): $field2" >&2
    exit 1
    ;;
  *)
    echo "error: failed to parse readelf --version-info output for $BIN" >&2
    exit 1
    ;;
esac

mapfile_needed() {
  printf '%s\n' "$needed_raw" | awk '
    /\(NEEDED\)/ && /Shared library: \[[^]]+\]/ {
      if (match($0, /Shared library: \[[^]]+\]/)) {
        s = substr($0, RSTART + 17, RLENGTH - 18)
        print s
      }
    }
  '
}

needed_libs=()
while IFS= read -r lib; do
  [ -n "$lib" ] && needed_libs+=("$lib")
done < <(mapfile_needed)

echo "glibc check: $BIN -> max GLIBC_${max_seen} (${ver_count} glibc symbol versions, limit GLIBC_${MAX_VER})"
if [ ${#needed_libs[@]} -gt 0 ]; then
  echo "DT_NEEDED: ${needed_libs[*]}"
else
  echo "DT_NEEDED: (none)"
fi

if [ -n "$needed_mode" ]; then
  if [ ${#needed_libs[@]} -eq 0 ]; then
    echo "error: --${needed_mode}-needed expected DT_NEEDED entries in $BIN, found none" >&2
    exit 1
  fi
  disallowed=()
  for lib in "${needed_libs[@]}"; do
    case "$needed_mode:$lib" in
      *:libc.so.6 | *:libm.so.6 | *:libdl.so.2 | *:libpthread.so.0 | *:librt.so.1 | *:libgcc_s.so.1 | *:ld-linux-x86-64.so.2 | *:ld-linux-aarch64.so.1)
        ;;
      gui:libstdc++.so.6 | gui:libfontconfig.so.1 | gui:libxkbcommon.so.0 | gui:libxkbcommon-x11.so.0 | gui:libxcb.so.1)
        ;;
      *)
        disallowed+=("$lib")
        ;;
    esac
  done
  if [ ${#disallowed[@]} -gt 0 ]; then
    echo "error: $BIN links unexpected shared libraries: ${disallowed[*]}" >&2
    exit 1
  fi
fi
