#!/usr/bin/env bash
# Installs the ALSA headers that alsa-sys needs.
#
# `apt-get update` alone takes 8-25 s on hosted runners, so the .deb files
# are kept in ~/alsa-debs (restored by actions/cache, keyed on the runner
# image) and installed straight from there when they still apply.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
dir="$HOME/alsa-debs"

if compgen -G "$dir/*.deb" >/dev/null && sudo dpkg -i "$dir"/*.deb; then
  exit 0
fi

sudo apt-get update
mkdir -p "$dir/partial"
sudo apt-get install -y --no-install-recommends \
  -o Dir::Cache::Archives="$dir" \
  -o APT::Keep-Downloaded-Packages=true \
  libasound2-dev
sudo chmod -R a+rX "$dir"
