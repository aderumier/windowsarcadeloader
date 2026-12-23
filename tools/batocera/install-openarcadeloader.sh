#!/bin/sh
# Installs the Open Arcade loader (the Windows arcade loader and the Linux loader behind one
# launcher) into a Batocera emulator directory, default the rgs tree's openarcadeloader:
# the launcher, payloads and system profiles (run ./build.sh first), the Linux loader (its
# release's linuxloader-linux.tar.gz in linuxloader/, the libraries it needs included: LL_TARBALL,
# else the latest release of github.com/openarcadeloader/linuxloader; linuxloader/VERSION: its tag when
# downloaded), the configgen generator and ES options, the GUI wrapper. Keeps the directory's
# launcher.yaml and the prefixes unpacked in wine-prefix/; the prefix archives there are
# replaced by the checkout's newer ones (their .version).
# Usage: tools/batocera/install-openarcadeloader.sh [DEST]
set -e
cd "$(dirname "$0")/../.."
RGS=${RGS:-$HOME/rgs/Batocera/system}
DEST=${1:-$RGS/rgs/emulators/openarcadeloader}
mkdir -p "$DEST"
cp dist/arcade-loader "$DEST/"
rm -rf "$DEST/payloads" "$DEST/systemprofiles"
cp -r dist/payloads "$DEST/payloads"
cp -r systemprofiles "$DEST/systemprofiles"
[ -f "$DEST/launcher.yaml" ] || cp tools/batocera/launcher-openarcadeloader.yaml "$DEST/launcher.yaml"
cp tools/batocera/arcade-loader-gui tools/batocera/icon.png "$DEST/"
# prefixes ready to unpack: the shared one (tools/prefix-archive.sh) and games' own (dotnet11:
# Need for Speed Underground and Carbon, dotnet48), not the test prefixes (links to full.tar.gz);
# an archive older than the destination's (an rgs tree rebuilt from another checkout) is kept out
[ -L "$DEST/wine-prefix" ] && rm "$DEST/wine-prefix"
mkdir -p "$DEST/wine-prefix"
for archive in wine-prefix/*.tar.gz; do
    [ -f "$archive" ] && [ ! -L "$archive" ] || continue
    name=$(basename "${archive%.tar.gz}")
    new=$(cat "wine-prefix/$name.version" 2>/dev/null || echo 0)
    old=$(cat "$DEST/wine-prefix/$name.version" 2>/dev/null || echo 0)
    [ -f "$DEST/wine-prefix/$name.tar.gz" ] && [ "$new" -le "$old" ] && continue
    cp "$archive" "$DEST/wine-prefix/"
    [ -f "wine-prefix/$name.version" ] && cp "wine-prefix/$name.version" "$DEST/wine-prefix/"
done
# the Linux loader: its release, replacing the previous one
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [ -n "$LL_TARBALL" ]; then
    cp "$LL_TARBALL" "$tmp/linuxloader-linux.tar.gz"
    version=
else
    version=$(gh release view -R openarcadeloader/linuxloader --json tagName --jq .tagName)
    gh release download "$version" -R openarcadeloader/linuxloader -D "$tmp" -p linuxloader-linux.tar.gz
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
