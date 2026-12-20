#!/bin/sh
# Installs the Open Arcade PC loader (the Windows arcade loader and the Linux loader behind one
# launcher) into a Batocera emulator directory, default the rgs tree's openarcadepcloader:
# the launcher, payloads and system profiles (run ./build.sh first), the Linux loader's
# Batocera builds (LL32: its build-bato, LL64: its build-bato64, LLEXTRA: the libraries it
# ships, the rgs tree's linuxloader emulator's), the configgen generator and ES options, the
# GUI wrapper. Keeps the directory's launcher.yaml; wine-prefix/ is a link to
# windows-arcade-loader's (the same prefixes and archives).
# Usage: tools/batocera/install-openarcadepcloader.sh [DEST]
set -e
cd "$(dirname "$0")/../.."
RGS=${RGS:-$HOME/rgs/Batocera/system}
DEST=${1:-$RGS/rgs/emulators/openarcadepcloader}
LL32=${LL32:-$HOME/code/linuxloader.worktrees/rawthrills-windows/build-bato}
LL64=${LL64:-$HOME/code/linuxloader.worktrees/rawthrills-windows/build-bato64}
LLEXTRA=${LLEXTRA:-$RGS/rgs/emulators/linuxloader}
mkdir -p "$DEST" "$DEST/linuxloader"
cp dist/arcade-launcher "$DEST/"
rm -rf "$DEST/payloads" "$DEST/systemprofiles"
cp -r dist/payloads "$DEST/payloads"
cp -r systemprofiles "$DEST/systemprofiles"
[ -f "$DEST/launcher.yaml" ] || cp tools/batocera/launcher-openarcadepcloader.yaml "$DEST/launcher.yaml"
cp tools/batocera/arcade-launcher-gui tools/batocera/icon.png "$DEST/"
[ -e "$DEST/wine-prefix" ] || ln -s ../windows-arcade-loader/wine-prefix "$DEST/wine-prefix"
# the Linux loader: its libraries first (libSDL-1.2, libGLEW...), then this build's programs
for f in "$LLEXTRA"/*; do
    case "$(basename "$f")" in linuxloader|linuxloader.so|linuxloader64|linuxloader64.so|linuxloader_freebsd) ;; *) cp -a "$f" "$DEST/linuxloader/" ;; esac
done
cp "$LL32/linuxloader" "$LL32/linuxloader.so" "$LL32/linuxloader_freebsd" "$LL32/libcsneo_display.so" "$LL32/libcurl.so.4" "$DEST/linuxloader/"
cp "$LL64/linuxloader64" "$DEST/linuxloader/"
# 32-bit libpulse needs libsndfile, which Batocera's lib32 lacks: without it no 32-bit
# game has sound (SDL's pulseaudio target missing, OpenAL without a device)
cp -L "${SNDFILE32:-/usr/lib32/libsndfile.so.1}" "$DEST/linuxloader/libsndfile.so.1"
cp -L "$LL64/linuxloader64.so" "$DEST/linuxloader/"
if [ -d "$RGS/rgs/generators" ]; then
    mkdir -p "$RGS/rgs/generators/openarcadepcloader"
    cp tools/batocera/openArcadePcLoaderGenerator.py "$RGS/rgs/generators/openarcadepcloader/"
fi
[ -d "$RGS/configs/emulationstation" ] && cp tools/batocera/es_features_openarcadepcloader.cfg "$RGS/configs/emulationstation/"
echo "installed in $DEST"
