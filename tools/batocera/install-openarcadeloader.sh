#!/bin/sh
# Installs the Open Arcade loader (the Windows arcade loader and the Linux loader behind one
# launcher) into a Batocera emulator directory, default the rgs tree's openarcadeloader:
# the launcher, payloads and system profiles (run ./build.sh first), the Linux loader (its
# release's linuxloader-linux.tar.gz in linuxloader/, the libraries it needs included: LL_TARBALL,
# else the latest release of github.com/aderumier/linuxloader; linuxloader/VERSION: its tag when
# downloaded), the configgen generator and ES options, the GUI wrapper. Keeps the directory's
# launcher.yaml; wine-prefix/ is a link to windows-arcade-loader's (the same prefixes and
# archives).
# Usage: tools/batocera/install-openarcadeloader.sh [DEST]
set -e
cd "$(dirname "$0")/../.."
RGS=${RGS:-$HOME/rgs/Batocera/system}
DEST=${1:-$RGS/rgs/emulators/openarcadeloader}
mkdir -p "$DEST"
cp dist/arcade-launcher "$DEST/"
rm -rf "$DEST/payloads" "$DEST/systemprofiles"
cp -r dist/payloads "$DEST/payloads"
cp -r systemprofiles "$DEST/systemprofiles"
[ -f "$DEST/launcher.yaml" ] || cp tools/batocera/launcher-openarcadeloader.yaml "$DEST/launcher.yaml"
cp tools/batocera/arcade-launcher-gui tools/batocera/icon.png "$DEST/"
[ -e "$DEST/wine-prefix" ] || ln -s ../windows-arcade-loader/wine-prefix "$DEST/wine-prefix"
# the Linux loader: its release, replacing the previous one
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [ -n "$LL_TARBALL" ]; then
    cp "$LL_TARBALL" "$tmp/linuxloader-linux.tar.gz"
    version=
else
    version=$(gh release view -R aderumier/linuxloader --json tagName --jq .tagName)
    gh release download "$version" -R aderumier/linuxloader -D "$tmp" -p linuxloader-linux.tar.gz
fi
rm -rf "$DEST/linuxloader"
mkdir -p "$DEST/linuxloader"
tar -xzf "$tmp/linuxloader-linux.tar.gz" -C "$DEST/linuxloader"
[ -n "$version" ] && echo "$version" > "$DEST/linuxloader/VERSION"
if [ -d "$RGS/rgs/generators" ]; then
    mkdir -p "$RGS/rgs/generators/openarcadeloader"
    cp tools/batocera/openArcadeLoaderGenerator.py "$RGS/rgs/generators/openarcadeloader/"
fi
[ -d "$RGS/configs/emulationstation" ] && cp tools/batocera/es_features_openarcadeloader.cfg "$RGS/configs/emulationstation/"
echo "installed in $DEST"
