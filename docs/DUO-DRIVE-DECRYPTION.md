# Duo Drive: HASP investigation and an experimental replacement player

The original `DuoDrive.exe` has **not** been decrypted. The software envelope can be
unpacked, but the first game code section is passed directly to HASP decryption.
A bounded search for exposed key material and eight simple-key/mode hypotheses did
not recover a runnable original executable.

A useful alternative exists in this same dump: the unprotected
`SysStart/Plugin/M3BootLoader_Burn_Release/M3BootLoader_Burn.exe` is a Virtools custom
player with a byte-for-byte identical resource section and nearly matching original
code/data section sizes. Duo Drive's external `main.vmo` and `.nmo` compositions
contain readable, zlib-compressed game data and scripts. They can be loaded by that
sibling player without executing the encrypted `DuoDrive.exe`.

## Build the experimental player

```bash
python3 tools/scripts/duo-drive-build-player.py
```

Outputs, beside the original game:

- `games/unis/DuoDrive/SysStart/Game/Straight Racing_Ver1.1/DuoDrive.player.exe`
- `games/unis/DuoDrive/SysStart/Game/Straight Racing_Ver1.1/duo.ini`

The script validates both input executable hashes and their matching resources. It
copies the sibling player, changing its INI filename from `\setting.ini` to `\duo.ini`
in place with zero padding. All RVAs and imports remain unchanged. The separate INI
loads the supplied external `main.vmo`; the original INI references `Main_9.vmo`,
which is absent from this dump. Existing `duo.ini` contents survive reruns.

This is a replacement runtime for the external compositions, **not** a decrypted or
byte-identical reconstruction of the original executable.

| Artifact | SHA-256 |
| --- | --- |
| Original `DuoDrive.exe`, unchanged | `86d576f4093b27e7b964375bbb77b77bb6a46dc90c2cfb80a76655305914988b` |
| Original sibling player, unchanged | `26c01913209d63e80b00bafdaf50ea07751afbd26e06c9347a56d791f93e0111` |
| Experimental `DuoDrive.player.exe` | `6496266b34b6263a745cec9f3eec77d07c62372f7cd7d8a43726239a30d93cb6` |

## Validation and current limits

Controlled Wine runs used a separate prefix and a temporary game directory. The
sibling player loads Duo Drive's external compositions and compiles game scripts
with `0 error(s), 0 warning(s)`, including input, coin/ticket handling, MCU commands
and movie handling. Direct3D 9 initialization is observed with WineD3D and DXVK.

The captured display remains black; no playable scene, cabinet input, coins/tickets,
working video playback or complete gameplay has been validated. Movie-filter errors
were observed in the WineD3D test. Changing the copied cabinet configuration to
keyboard control did not establish working gameplay. The original game configuration
was preserved. The experimental player requires further initialization/rendering
investigation before treating it as a working game launch path.

## Launch with the loader (2026-11-06)

A test profile runs the experimental player through the launcher:

- `games/unis/DuoDrive/duo-drive.windowsloader`:
  `SysStart/Game/Straight Racing_Ver1.1/DuoDrive.player.exe`
- `systemprofiles/unis/duo-drive.yaml`: `system: unis`, `payload_loader: true`,
  `xinput1_3: "n,b"`, its own prefix `wine-prefix/duo-test` with `prefix_tricks: []`,
  `WAL_UNIS_BOARD: none` (no board emulated yet: the payload logs an unknown board).

```bash
arcade-launcher run "games/unis/DuoDrive" --headless --no-input --profile layer.yaml
# layer.yaml: a free port: and WAL_SCREENSHOT: "5" (d3d9 screenshots)
```

Result: the payload connects, `duo.ini` and `main.vmo` load, the Direct3D 9 device comes
up through DXVK and the game draws (not black, unlike the earlier runs): a grey screen
with a white 680x382 panel at the left reading `MENU ERROR Please Restore The OS`. Every
screenshot over 60 s is identical; the run stops cleanly (exit 0).

A `+file` trace shows why: `main.vmo` loads compositions absent from the dump. It looks
for them in `nmo\`, `DATA\` and its Virtools temp folder (`%TEMP%\VTmpNNNNN\nmo\`):

| Missing composition | Probable role |
| --- | --- |
| `nmo\BootLoader.nmo` | boot / menu framework |
| `nmo\Date_Record.nmo` | bookkeeping records |
| `nmo\key.nmo` | input keys |
| `nmo\Virtual_Key.nmo` | virtual (keyboard) keys |
| `UART*.nmo` (pattern) | cabinet board I/O |

It does open the existing `nmo\CarGame.nmo`, `Demo.nmo`, `Scene.nmo`, `Server.nmo`,
`UNIS_Menu.nmo`, `UNIS_Menu_NoYes.nmo` and `Setting\Config.ini`. No `.nmo`, `.vmo` or `.cmo`
file other than those and the two `main.vmo` exists anywhere in `games/unis/DuoDrive`.

The replacement player therefore works as a Virtools runtime under the loader. The block is
content: the on-disk `main.vmo` is an older root framework that needs these modules, and
the real root (`Main_9.vmo`, which `setting.ini` names) is not in the dump, probably
sealed in `DuoDrive.exe`'s encrypted overlay. Next steps: find those `.nmo` files or
`Main_9.vmo` in another dump of a UNIS Virtools game with the same framework, or rebuild
the missing compositions (large). With a working root, the HID board (`Config.ini`
`Type=USB`, `USB_C8051F320RunTime.dll`) is the payload's next job.

## What the key investigation established

- The envelope requests HASP feature `2426` (`0x97a`).
- With a synthetic successful login, `0x4b9730` receives 12,288 bytes that exactly
  equal the first raw game section (`[0x1000, 0x4000)` in the original file).
- Returning success without decrypting the buffer fails to recover the game.
- A scan of two retained emulated states found one distinct complete AES-128
  encryption schedule, for the test-pattern key `0102030405060708090a0b0c0d0e0f10`.
  This observation does not identify the hardware's secret key.
- That candidate, ascending bytes `00..0f`, all-zero and all-`ff` keys were each
  tried as AES-ECB and AES-CBC with zero IV at the captured HASP boundary.
  All eight emulations reached the envelope's `E0002` error, as did the no-op
  experiment. None produced a recovered game.

These are bounded hypotheses. The exact HASP buffer transformation/mode was not
independently reproduced, and synthetic APIs constrain the experiment. These failures
do not prove that all weak derivations, other modes or embedded key material are absent.
A known plaintext sibling does not itself reveal an AES key.

The earlier investigation referenced artifacts under `REA-analysis/Duo Drive/`; that
directory is absent from this checkout. The HASP boundary addresses and candidate-key
results above are historical notes, not experiments reproduced in the 2026-11-26 pass.


## Current dump verification (2026-11-26)

The `games/unis/DuoDrive` executable matches the original SHA-256 above. Static
inspection with REA/Ghidra confirms an x86 PE, entry point `0x468280`, a `.protect`
section, and high-entropy initial code/data sections. The overlay starts at file
position `0x278000` and contains 3,141,319 bytes. A scan of that overlay found no
complete zlib streams with standard `78 01/5e/9c/da` headers and output larger than
256 bytes (16 MiB output cap); this does not establish the overlay's encoding.

The first software layer is reproducible without executing the target:

```bash
python3 tools/scripts/duo-drive-unpack-envelope.py --output-dir /tmp/duo-drive-analysis
```

At `0x468479`, the envelope decodes 2,384 bytes at VA `0x47c810` (file offset
`0x6d810`), starting with key `0x934c6330`. Each little-endian dword is XORed with
`key - index * 0x39fe5d97`; the next key is the decoded dword minus `0x3c26d824`,
all modulo 2^32. The extracted `envelope-stage1.bin` has SHA-256
`318192a456c62a77ae654b5e1ef4cc9122c2ab68486c1f4c6700c88dd7871188`.
It contains the next obfuscated loader, not recovered game code. Ghidra decompilation
fails on overlapping instruction paths; its disassembly is still available.

The player builder now defaults to the current `DuoDrive` directory and writes
`duo-drive.windowsloader` when building beside the original game. It preserves the
original executables and INI. Building with `--output-dir` does not register an entry.
A launcher dry run resolves the experimental profile, player, and 32-bit payload.
The profile is explicitly marked experimental; full gameplay support remains blocked
by the encrypted original/root composition and missing boot/menu modules. Cabinet
I/O remains unimplemented. A matching dongle decryption capture or an unprotected
copy of this build would provide the evidence needed to continue game recovery.
