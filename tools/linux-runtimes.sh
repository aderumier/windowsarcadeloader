#!/bin/sh
# Collects the system libraries of tools/linux-runtimes.txt, and the ones they need, into
# runtimes/linux32 and runtimes/linux64 (the Linux loader's library path, linuxloader.library_path):
# the Linux loader's games then run on a desktop without the 32-bit libraries Batocera has.
# The host keeps its glibc, GL driver (Mesa or NVIDIA) and ALSA (libasound loads the host's
# plugins, PipeWire's default device among them, built for the host's own libasound: a copy
# fails with "wrong ELF class" or a missing ALSA_1.2.x version): never copied. 32-bit games run
# with Batocera's libstdc++ / libgcc as there (WMMT3 crashes in a desktop's newer libstdc++), and
# its old ones (libstdc++.so.5: America's Army) from the Lindbergh loader's extralibs; 64-bit
# ones keep the host's.
# Source: a Batocera system (its /lib32 and /usr/lib), over ssh (SSH: the command, e.g.
# "ssh -o ControlPath=... root@batocera.local") or a local root (ROOT: its target/ tree).
# Usage: SSH="ssh root@batocera.local" tools/linux-runtimes.sh   (or ROOT=/path tools/...)
set -e
cd "$(dirname "$0")/.."
HOST_LIBS='^(libc\.so|libm\.so|libdl\.so|libpthread\.so|librt\.so|ld-linux|libresolv\.so|libutil\.so|libGL\.so|libGLX|libEGL|libGLdispatch|libOpenGL|libGLES|libvulkan|libdrm|libgbm|libnvidia|libasound|libanl|libBrokenLocale|libmvec|libthread_db|linux-gate|linux-vdso)'
# the host's C++ runtime for its 64-bit games only
HOST_LIBS64='^(libstdc\+\+\.so|libgcc_s\.so)'
remote() {
    if [ -n "$SSH" ]; then $SSH "$1"; else (cd "${ROOT:?set SSH or ROOT}" && sh -c "$1"); fi
}
# the real file of a library on the source, by its name: its first folder that has it
find_lib() { # bits name
    if [ "$1" = 32 ]; then dirs="/lib32 /lib32/extralibs /lib32/pulseaudio /usr/bin/lindbergh/extralibs"; else dirs="/usr/lib /lib /usr/lib/pulseaudio"; fi
    remote "for d in $dirs; do p=\${ROOTPFX:-}\$d/$2; [ -e \"\$p\" ] && { readlink -f \"\$p\"; exit 0; }; done; exit 1" 2>/dev/null
}
fetch() { # real path -> local file
    if [ -n "$SSH" ]; then $SSH "cat '$1'" > "$2"; else cp "$ROOT$1" "$2"; fi
}
collect() { # bits
    out=runtimes/linux$1
    mkdir -p "$out"
    todo=$(awk -v b="$1" '$1 == b { print $2 }' tools/linux-runtimes.txt)
    seen=""
    while [ -n "$todo" ]; do
        next=""
        for name in $todo; do
            case " $seen " in *" $name "*) continue ;; esac
            seen="$seen $name"
            echo "$name" | grep -Eq "$HOST_LIBS" && continue
            [ "$1" = 64 ] && echo "$name" | grep -Eq "$HOST_LIBS64" && continue
            if ! real=$(find_lib "$1" "$name"); then echo "linux$1: $name not found on the source" >&2; continue; fi
            file=$(basename "$real")
            [ -f "$out/$file" ] || fetch "$real" "$out/$file"
            [ "$file" = "$name" ] || ln -sfn "$file" "$out/$name"
            next="$next $(readelf -dW "$out/$file" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
        done
        todo=$next
    done
    echo "runtimes/linux$1: $(ls "$out" | wc -l) files, $(du -sh "$out" | cut -f1)"
}
collect 32
collect 64
