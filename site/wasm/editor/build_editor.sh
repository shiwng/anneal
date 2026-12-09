#!/usr/bin/env bash
# Copyright 2026 The Fuchsia Authors
#
# Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
# <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
# license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
# This file may not be copied, modified, or distributed except according to
# those terms.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
OUT_FILE="${REPO_ROOT}/site/static/js/vendor/cm6-anneal.bundle.mjs"
MAX_GZ_BYTES=$((145 * 1024))

mkdir -p "$(dirname "${OUT_FILE}")"

TMP_BUILD="$(mktemp -d "${TMPDIR:-/tmp}/anneal-cm6-build.XXXXXX")"
trap 'rm -rf -- "${TMP_BUILD}"' EXIT

cp "${SCRIPT_DIR}/package.json" "${TMP_BUILD}/package.json"
if [ -f "${SCRIPT_DIR}/package-lock.json" ]; then
  cp "${SCRIPT_DIR}/package-lock.json" "${TMP_BUILD}/package-lock.json"
  (cd "${TMP_BUILD}" && npm ci --no-audit --no-fund)
else
  (cd "${TMP_BUILD}" && npm install --no-audit --no-fund)
  cp "${TMP_BUILD}/package-lock.json" "${SCRIPT_DIR}/package-lock.json"
fi

cp "${SCRIPT_DIR}/entry.mjs" "${TMP_BUILD}/entry.mjs"

esbuild "${TMP_BUILD}/entry.mjs" \
  --bundle \
  --format=esm \
  --minify \
  --target=es2022 \
  --outfile="${OUT_FILE}"

RAW_BYTES="$(wc -c < "${OUT_FILE}")"
GZ_BYTES="$(gzip -c -9 "${OUT_FILE}" | wc -c)"
echo "Built ${OUT_FILE}: raw=${RAW_BYTES} B, gzip=${GZ_BYTES} B (cap=${MAX_GZ_BYTES} B)"

if [ "${GZ_BYTES}" -gt "${MAX_GZ_BYTES}" ]; then
  echo "ERROR: CM6 bundle gzipped size ${GZ_BYTES} exceeds cap ${MAX_GZ_BYTES}" >&2
  exit 1
fi
