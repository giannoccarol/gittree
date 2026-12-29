#!/usr/bin/env bash
# Fails when a package could not be installed or started by GitTree 1.x users.
set -euo pipefail
folder="$1"

single() {
  local found
  found="$(find "$folder" -maxdepth 1 -type f -name "$1" -print -quit)"
  if [[ -z "$found" ]]; then
    echo "$2 was not generated." >&2
    exit 1
  fi
  echo "$found"
}

deb="$(single 'GitTree-*-linux-*.deb' 'Linux DEB artifact')"
pacman_package="$(single 'GitTree-*-linux-*.pacman' 'Linux Pacman artifact')"
single 'GitTree-*-linux-*.AppImage' 'Linux AppImage artifact' >/dev/null

# 1.x installs with `dpkg -i`, which adds no package: these are all it had.
allowed='^(libgcc-s1|libxcb1|libxkbcommon0|xdg-utils)$'
while read -r dependency; do
  if ! [[ "$dependency" =~ $allowed ]]; then
    echo "The DEB package needs $dependency, which 1.x did not install." >&2
    exit 1
  fi
done < <(dpkg-deb --field "$deb" Depends | tr ',' '\n' | awk '{print $1}')

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
dpkg-deb --extract "$deb" "$work"
program="$work/opt/GitTree/gittree"
[[ "$(cat "$work/opt/GitTree/resources/package-type")" == deb ]]
[[ "$(bsdtar -xOf "$pacman_package" opt/GitTree/resources/package-type)" == pacman ]]

if ldd "$program" | grep 'not found'; then
  echo "The program links libraries that the package does not carry." >&2
  exit 1
fi
newest="$(objdump -T "$program" "$work"/opt/GitTree/lib/*.so* | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)"
if [[ "$(printf '%s\nGLIBC_2.35\n' "$newest" | sort -V | tail -1)" != GLIBC_2.35 ]]; then
  echo "The program needs $newest: build it on Ubuntu 22.04." >&2
  exit 1
fi
echo "Linux packages are ready."
