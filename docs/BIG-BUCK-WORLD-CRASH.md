# Big Buck World (Windows, Linux loader): crash ~140 s in (`0xc0000005`)

Status: **SOLVED** (2026-12-24), user-confirmed (no crash after the fix).
Cause: `libogg.so.0` missing from the Windows package's `linuxloader\ll-deps`.
Fix: ship a 32-bit `libogg.so.0` in `ll-deps` (see "Fix" and "Still to do").

## Symptom

`logs\big-buck-world.log` ends after ~140 s of attract mode with

```
launcher: game exited (exit code: 0xc0000005)
```

and no crash report (the Linux loader prints none; the last log line is cut mid-write).
The README lists the game as "boots to attract mode (Batocera, 2026-12-20); play not tested":
the crash comes at the first video of a stage load, so it was not reached there.

## Timeline from the log

- 0.0 s: game ELF loaded (`md5 e8317b18...`, a known version). **`ERROR> Library file not
  found at path: libogg.so.0 (searched in 13 paths)`** right after `libtheora.so.0` (from the
  image's `lib\`) is loaded. This is the only ERROR line of the whole run.
- 0.0-0.04 s: `Raw Thrills: hook target ... not found` x13 (DongleWriteLoop, pmrt_usb_*, ...):
  those are for other Raw Thrills games' symbols, harmless here.
- 111-125 s: attract mode cycles the selection screens (`bbhos`, `worldintro`, `bbs2\ecf\sel*`).
- 138 s: `bsswipe4.g3`, `gemsbok.g3` (a Safari stage) read.
- ~140 s: dead.

Red herring: ~1300 `no recorded dongle answer ..., using a stand-in` warnings (768 distinct
32-byte inputs; the image's `hasp\` has 3399 recorded answers). They are in the log from 0.3 s on
and the game ran for 2 minutes with them; they are not the cause.

## Finding the fault

The log has no fault address, so a Win32 debug-API harness (`tools/attach-debug.c`, 32-bit,
waits for `linuxloader.exe`, attaches, prints exception address, registers, code bytes, stack and
EBP chain, and the process's memory totals) was run beside `arcade-loader.exe run <image>`:

```
first code=c0000005 addr=776D73FE write 00000000      (ntdll memcpy: rep movsb)
 edi=00000000 (destination)  ebx=ecx=00001000 (length)  esi=352c41f0 (source)
 MEM committed=840 MB (private 612 MB) free=3061 MB largestfree=2044 MB
 ebp-chain: 0807923e 0806286d 0806bc4e ...                (guest return addresses)
```

(`0x406d1388` first-chance exceptions are thread naming and are ignored.)

- Memory exhaustion ruled out (840 MB committed, 3 GB free; the loader is large-address-aware).
- The guest maps at its original addresses (no shift), so the return addresses read straight
  against `game`. `llvm-objdump -d` around `0x08079bd0`:

```
8079c0e: pushl $0x1000
8079c17: calll ogg_sync_buffer@plt      ; returns NULL
8079c25: movl  %eax, %esi
...
8079c50: calll memcpy@plt               ; memcpy(NULL, data, 0x1000)
```

  the game's Theora player (`ogg_sync_init`, `theora_comment_init`, `theora_info_init`, then
  feeding the sync buffer 4096 bytes). Its caller `0x0807923e` is the video-open path.

## Cause

`libtheora.so.0` (the image's own, `lib\`) needs `libogg.so.0`, a system library on the
cabinet. The Windows package's `linuxloader\ll-deps` has `libvorbis.so.0` and `libvorbisfile.so.3`
but **no `libogg.so.0`**, so the Ogg symbols never resolve (the loader keeps going), and the first
Theora movie dereferences NULL. Batocera works because `tools/linux-runtimes.txt` lists
`32 libogg.so.0` (runtimes/linux32). The Windows build takes `linuxloader-win32.zip` from
`github.com/openarcadeloader/linuxloader` (see `.github/workflows/release.yml`), whose
`ll-deps` lacks it.

## Fix (verified)

A 32-bit `libogg.so.0` (Debian `libogg0_1.3.5-3+b2_i386.deb`, `libogg.so.0.8.5`, 38 140 bytes)
copied to `linuxloader\ll-deps\libogg.so.0`: the ERROR line disappears and the game runs past
the 140 s point without the crash (user-confirmed).

## Still to do

1. Add `libogg.so.0` to `ll-deps` in the `linuxloader` repo's `linuxloader-win32.zip`
   (not in this checkout).
2. Optionally in `release.yml`, add it into `linuxloader/ll-deps` after unpacking the zip.
3. Other Raw Thrills games that play Theora (Big Buck Hunter ones...) likely hit the same on
   Windows: check their logs for the same `libogg.so.0` ERROR.
4. A loader crash handler printing the fault address and guest backtrace would have made this a
   one-log diagnosis.
