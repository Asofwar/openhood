#!/usr/bin/env bash
# Installs the ALSA headers that alsa-sys needs to build.
# The runner image's package index is usually fresh enough, so try without
# the slow `apt-get update` first and fall back to it only if that fails.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
if dpkg -s libasound2-dev >/dev/null 2>&1; then
  exit 0
fi
if ! sudo apt-get install -y --no-install-recommends libasound2-dev; then
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends libasound2-dev
fi
