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
# the HUD's fonts (DejaVu Sans, Noto Sans CJK): fontconfig with the game folder's fonts/ added
# to the system's (MONSTEREYE_FONTS: another folder)
FONTS=$(cd "${MONSTEREYE_FONTS:-$1/fonts}" 2>/dev/null && pwd || true)
if [ -n "$FONTS" ]; then
  printf '<?xml version="1.0"?>\n<fontconfig>\n<dir>%s</dir>\n<cachedir>%s/fc-cache</cachedir>\n<include ignore_missing="yes">/etc/fonts/fonts.conf</include>\n</fontconfig>\n' "$FONTS" "$OUT" > "$OUT/fonts.conf"
  export FONTCONFIG_FILE="$OUT/fonts.conf"
fi
mcs -nologo -r:System.Drawing.dll -out:"$OUT/MonsterEyeRebuild.exe" "$HERE/MonsterEyeRebuild.cs" "$HERE/MonsterEyeHud.cs" "$HERE/MonsterEyeFaces.cs" "$HERE/MonsterEyePark.cs" "$HERE/MonsterEyeHeroes.cs" "$HERE/MonsterEyeStage5.cs" "$HERE/MonsterEyeHelicopter.cs" "$HERE/MonsterEyeBus.cs" "$HERE/MonsterEyeBoss.cs" "$HERE/MonsterEyeShards.cs" "$HERE/MonsterEyeHull.cs" "$HERE/MonsterEyeMend.cs" "$HERE/MonsterEyeGate.cs"
mono "$OUT/MonsterEyeRebuild.exe" "$1" "$HERE/monoscripts.tsv" "$HERE/shaders" "$HERE/lost-objects.tsv" "$HERE/standins" "$HERE/damaged-objects.tsv" ${2:+"$HERE/recovered-objects.tsv" "$2"}
