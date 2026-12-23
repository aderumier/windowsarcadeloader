#!/bin/sh
# Monster Eye 5D: rebuilds the lost files in a game folder prepare.sh made
# (docs/IMPLEMENTATION.md, Monster Eye 5D). Needs mono's mcs.
#
#   tools/monster-eye/build.sh <game folder> [<partials folder>]
#
# <partials folder>: a partial decode of encrypted asset files (<file>.partial and its
# <file>.known-blocks mask); the files of recovered-objects.tsv get their whole objects back.
set -eu
[ $# -eq 1 ] || [ $# -eq 2 ] || { echo "usage: $0 <game folder> [<partials folder>]" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT
mcs -nologo -r:System.Drawing.dll -out:"$OUT/MonsterEyeRebuild.exe" "$HERE/MonsterEyeRebuild.cs" "$HERE/MonsterEyeHud.cs"
mono "$OUT/MonsterEyeRebuild.exe" "$1" "$HERE/monoscripts.tsv" "$HERE/shaders" "$HERE/lost-objects.tsv" "$HERE/standins" "$HERE/damaged-objects.tsv" ${2:+"$HERE/recovered-objects.tsv" "$2"}
