#!/bin/sh
# Monster Eye 5D: rebuilds the lost files in a game folder prepare.sh made
# (docs/IMPLEMENTATION.md, Monster Eye 5D). Needs mono's mcs.
#
#   tools/monster-eye/build.sh <game folder>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <game folder>" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT
mcs -nologo -out:"$OUT/MonsterEyeRebuild.exe" "$HERE/MonsterEyeRebuild.cs"
mono "$OUT/MonsterEyeRebuild.exe" "$1" "$HERE/monoscripts.tsv" "$HERE/shaders" "$HERE/lost-objects.tsv" "$HERE/standins" "$HERE/damaged-objects.tsv"
