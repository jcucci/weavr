#!/usr/bin/env bash
# Extract release notes for a given version (e.g. "1.0.0", "v1.0.0", or "Unreleased")
# from CHANGELOG.md following Keep a Changelog 1.1.0 headings (`## [X.Y.Z] - YYYY-MM-DD`).
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  echo "Usage: $0 <version|Unreleased> [changelog-path]" >&2
  exit 2
fi

raw_version="$1"
version="${raw_version#v}"
changelog="${2:-CHANGELOG.md}"

if [[ ! -f "${changelog}" ]]; then
  echo "error: changelog file not found: ${changelog}" >&2
  exit 1
fi

notes="$(
  awk -v target="${version}" '
    BEGIN {
      in_section = 0
      found = 0
    }
    /^## \[/ {
      if (in_section) {
        exit
      }
      heading = $0
      sub(/^## \[/, "", heading)
      sub(/\].*$/, "", heading)
      if (heading == target) {
        in_section = 1
        found = 1
        next
      }
    }
    in_section {
      # Stop before Keep a Changelog comparison reference links at EOF.
      if ($0 ~ /^\[[^]]+\]:[ \t]+https?:\/\//) {
        exit
      }
      lines[++count] = $0
    }
    END {
      if (!found) {
        exit 3
      }
      start = 1
      while (start <= count && lines[start] ~ /^[ \t\r]*$/) {
        start++
      }
      end = count
      while (end >= start && lines[end] ~ /^[ \t\r]*$/) {
        end--
      }
      if (start > end) {
        exit 4
      }
      for (i = start; i <= end; i++) {
        print lines[i]
      }
    }
  ' "${changelog}"
)" || {
  status=$?
  if [[ ${status} -eq 3 ]]; then
    echo "error: section '## [${version}]' not found in ${changelog}" >&2
  elif [[ ${status} -eq 4 ]]; then
    echo "error: section '## [${version}]' in ${changelog} is empty" >&2
  fi
  exit 1
}

printf '%s\n' "${notes}"
