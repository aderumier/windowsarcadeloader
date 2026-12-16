#!/bin/sh
# Monster Eye 5D (IGS, Unity 4.6.6f2, Mono, 32-bit): builds the loader's game folder from the
# cabinet disk's extraction. The cabinet's driver decrypted the disk on the fly: the extraction
# holds 20 DLLs and 66 of the 265 scene/asset files encrypted (docs/IMPLEMENTATION.md, Monster
# Eye 5D).
#
#   prepare.sh <extraction> <recovered candidates> <UnitySetup-4.6.6.exe> <destination>
#
# <extraction> is linuxloader's tools/monster-eye-extract.py output (MonsterEye/, rewrite/),
# <recovered candidates> its tools/monster-eye-recover-candidates.py output (plain copies carved
# from the disk's free sectors), the installer Unity's (beta.unity3d.com/download/UnitySetup-4.6.6.exe).
# Files are reflink copies (copy on write: the extraction is never changed). Every replacement is
# checked against its SHA-256 and listed with its origin in <destination>/MANIFEST.monster-eye.
# The game's assembly and scenes are then rebuilt by MonsterEyeRebuild (build.sh in this folder).
set -eu
[ $# -eq 4 ] || { echo "usage: $0 <extraction> <candidates> <UnitySetup-4.6.6.exe> <destination>" >&2; exit 2; }
SRC=$1/MonsterEye; REWRITE=$1/rewrite; CAND=$2/dlls; SETUP=$3; DEST=$4
[ ! -e "$DEST" ] || { echo "$DEST exists: give a new destination" >&2; exit 1; }
WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT

sha() { sha256sum <"$1" | cut -d' ' -f1; }
check() { # file sha256
    [ "$(sha "$1")" = "$2" ] || { echo "$1: unexpected SHA-256 (not the expected file)" >&2; exit 1; }
}
check "$SRC/MonsterEye.exe" a4a69777a6a31f373062a7c78c68e7d5d013572177bade5fa1a014adf42a4067
check "$SRC/MonsterEye_Data/Managed/Assembly-CSharp.dll" 6f714d33eba28f2dbfc87dd13224a45de7034bcbcca0281e6ccba920f89eb8ee

# The SDK's player assemblies. Mono's 2.0 profile: the dump's readable mscorlib, System,
# System.Xml, Mono.Security, Mono.Data.Tds, Boo.Lang and System.EnterpriseServices are
# byte-identical to it, and every encrypted one has its file's exact size. uGUI: its standalone
# build (the exact size). UnityEngine: the Windows 32-bit player's, identical to the copy carved
# from the disk.
SDK=Data/Mono/lib/mono/2.0
UI=Data/UnityExtensions/Unity/GUISystem/4.6.6/Standalone/UnityEngine.UI.dll
PLAYER=Data/PlaybackEngines/windowsstandalonesupport/Variations/win32_nondevelopment/Data/Managed/UnityEngine.dll
SHA_UnityScript_Lang=50bef6f251680060765acad9e34827ce87ff5870fdae06af51cda2d43bdd7e09
SHA_System_Data=db65ae9f30e2f3f9ecc738edd03b92408a37a02e6b5c1054123337d34747562e
SHA_System_Core=ccf1f1ca87415a3abd4491139d570497688a5187bd0dfe6ac742693be8204355
SHA_System_Security=33ffc5b6656b4dbd9060b7cb2b7291d9f135645c90ab68844332ad9b1c25c1fa
SHA_System_Transactions=9740f643bb3cf93599020f0884e0a0e4acb878aee934024913b0bb66e6a3c7d3
SHA_System_Configuration=72d83194a1a5e4ba6b0c4b23a6f62d105f84986d60146eace5fec6bb50af8f53
SHA_Mono_Posix=947ccdd874ec0207a488bd0a240ec47c1770d1bed169b2c1b35d4cdfd52afc2f
MONO="UnityScript.Lang System.Data System.Core System.Security System.Transactions System.Configuration Mono.Posix"
7z x -y -o"$WORK" "$SETUP" "$UI" "$PLAYER" $(for a in $MONO; do echo "$SDK/$a.dll"; done) >/dev/null

mkdir -p "$DEST"
cp -a --reflink=always "$SRC/." "$DEST/"
M=$DEST/MonsterEye_Data/Managed; P=$DEST/MonsterEye_Data/Plugins
LIST=$DEST/MANIFEST.monster-eye
printf 'file\tsha256\torigin\n' >"$LIST"

# replace <file in destination> <source> <expected sha256> <origin>: a new file in its place
replace() {
    check "$2" "$3"
    [ "$(head -c2 "$1")" != MZ ] || { echo "$1 is not encrypted: not replaced" >&2; exit 1; }
    rm -f "$1"; cp "$2" "$1"
    printf '%s\t%s\t%s\n' "${1#"$DEST"/}" "$3" "$4" >>"$LIST"
}
replace "$M/UnityEngine.dll" "$WORK/$PLAYER" 5b86a7c02329d5856c73f8efeda76db127b72f5416e80c8258d318cf1e570ada \
    "Unity 4.6.6f2 SDK, Windows 32-bit player (= the copy carved from the disk)"
replace "$M/UnityEngine.UI.dll" "$WORK/$UI" 3c9e55d03dbce4ec4ba9c2778501433490b21c4a8c3269f2ac34676d26949488 \
    "Unity 4.6.6 SDK, uGUI standalone"
for a in $MONO; do
    eval "want=\$SHA_$(echo "$a" | tr . _)"
    replace "$M/$a.dll" "$WORK/$SDK/$a.dll" "$want" "Unity 4.6.6 SDK, Mono 2.0 profile"
done
# the dump's plain copies of the other folder's encrypted files
replace "$M/I18N.CJK.dll" "$SRC/MonsterEye_Data/Plugins/I18N.CJK.dll" \
    630430dd0c8ee6ee309b780888da38a1f6c8920b5c048eb903e889d7cfd00430 "the dump's Plugins/I18N.CJK.dll"
replace "$P/I18N.dll" "$SRC/MonsterEye_Data/Managed/I18N.dll" \
    f2d76451ef74e0c8f5850741a26bf5289e3e4ca8fa45c92758321fa50ebfe671 "the dump's Managed/I18N.dll"
# copies carved from the disk (their PE and metadata checked whole; no SDK file to compare)
replace "$M/DecalSystem.Runtime.dll" "$CAND/DecalSystem.Runtime.dll" \
    c238cae0aef90a2076e5d146ef46053cec01a4c9ab81265b623f3af819d422fd "carved from the disk"
replace "$P/DecalSystem.Runtime.dll" "$CAND/DecalSystem.Runtime.dll" \
    c238cae0aef90a2076e5d146ef46053cec01a4c9ab81265b623f3af819d422fd "carved from the disk"
replace "$M/OpenNI.Net.dll" "$CAND/OpenNI.Net.dll" \
    5cdbd3a87f8d31cff21a8324cb1d18bd6c844f185e0839ad6025b7b0063fdd59 "carved from the disk"
replace "$P/OpenNI.Net.dll" "$CAND/OpenNI.Net.dll" \
    5cdbd3a87f8d31cff21a8324cb1d18bd6c844f185e0839ad6025b7b0063fdd59 "carved from the disk"
replace "$P/pthreadVC2.dll" "$CAND/pthreadVC2.dll" \
    3dafb5083ed3469ed78d3f236ca9665d7db0fc1a8401fa0ecd49f19d4dc77f2c "carved from the disk (PE checksum matches)"
replace "$P/LFHHelper.dll" "$CAND/LFHHelper.dll" \
    4dd8c8208051023a1686242ab1d53739a5ca7a2830aee142b3f445c74ff5b976 "carved from the disk (PE checksum matches)"
# the cabinet's I/O DLLs (HunterIO, LightBoardIO, A36Controller): no copy anywhere; the payload
# stands in for them (WAL_ARCADEPC_BOARD=monstereye), so the encrypted files are removed
for d in HunterIO LightBoardIO A36Controller; do
    rm -f "$P/$d.dll"; printf '%s\t-\tremoved: emulated by the payload\n' "MonsterEye_Data/Plugins/$d.dll" >>"$LIST"
done

# the save folder (the game's rewrite path is E:/rewrite/, else its own folder's rewrite/): the
# readable settings only (the logs and rankings were copied encrypted; the game makes new ones)
mkdir -p "$DEST/rewrite"
for f in OperatorSettingData.csv IOEX.csv IOEX.csv.bak DataJson.json DataJson.json.bak volume.txt; do
    cp "$REWRITE/$f" "$DEST/rewrite/$f"
done
echo "prepared $DEST: now run MonsterEyeRebuild (tools/monster-eye/build.sh)"
