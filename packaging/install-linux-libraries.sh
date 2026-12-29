#!/usr/bin/env bash
# What the program links on Debian and Ubuntu, plus the packages given.
set -euo pipefail
sudo apt-get update
sudo apt-get install --yes --no-install-recommends \
  build-essential cmake pkg-config \
  libfontconfig-dev libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev "$@"
