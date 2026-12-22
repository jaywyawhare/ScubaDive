#!/bin/sh
set -eu
from="${SCUBADIVE_RELEASE:-https://github.com/@REPOSITORY@/releases/latest/download}"
case "$(uname -s)-$(uname -m)" in
  Darwin-*) name=scubadive-macos.tar.gz ;;
  Linux-x86_64) name=scubadive-linux-x64.tar.gz ;;
  Linux-aarch64|Linux-arm64) name=scubadive-linux-arm64.tar.gz ;;
  *) echo "No download for this system. Build it with cargo instead." >&2; exit 1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
curl -fsSL -o "$name" "$from/$name"
curl -fsSL -o sums "$from/SHA256SUMS"
grep " $name\$" sums > sum
if command -v sha256sum >/dev/null; then sha256sum -c sum; else shasum -a 256 -c sum; fi
tar -xzf "$name"
bin="$HOME/.local/bin"
mkdir -p "$bin"
if [ -d ScubaDive.app ]; then
  apps="$HOME/Applications"
  mkdir -p "$apps"
  rm -rf "$apps/ScubaDive.app"
  mv ScubaDive.app "$apps/"
  ln -sf "$apps/ScubaDive.app/Contents/MacOS/scubadive" "$bin/scubadive"
  echo "Installed $apps/ScubaDive.app"
else
  install -m 755 scubadive "$bin/scubadive"
fi
echo "Installed $bin/scubadive"
case ":$PATH:" in
  *":$bin:"*) ;;
  *) echo "Add $bin to your PATH to use it in a terminal." ;;
esac
