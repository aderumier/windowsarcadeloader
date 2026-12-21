# Mario Party Fushigi no Challenge World: cabinet I/O

The cabinet is a center PC (`MPRCenter.exe`, the medal field's screen and mechanics) and
satellite PCs (`MPRSatellite.exe`, two seats each), linked by the MT network (UDP 10001,
broadcast search). Their boards' firmware images are in `MPR\IoBD` (`MPRA.bin`, `MPRB.bin`
center, `MPRS.bin` satellite, H8 code): their format strings give every reply line.

All boards speak text frames: the PC sends `/S` (or `/V`, version), its lines, `/E`, then ETX
(0x03); the board answers `/S`, its lines, `/E`, ETX. A frame is complete at ETX.

## Satellite (COM1, `mprio.rs`)

PC lines (LF): `LP`, `SW`, `ST:0,a,b`, `C<n>:a,b`, `Y<n>:a,b`, `H<n>:command,medals` for seats
1-2. Board lines: `:V,<board>,<version>`, `DP:<lo>,<hi>` (DIP switches), `S<n>:state,on,off`
(switch words, `tagSwBit`), `C<n>:0,medals` / `Y<n>:0,coins` (a change is added once),
`H<n>:command,medals,paid,error`, `ST:0,0,0`.

COM2 is the LED board (`cMprLedControl`): binary frames of 4-byte LED records (LED number * 2 + 1,
then its colour bytes, all even) ended by 0xFF, sent when the LEDs change; the board answers
ACK (0x06) within 200 ms, 15 missing ones are error 5101 (COM2). The satellite's number (seats
1-2, 3-4, 5-6) is an operator setting of its backup, bits 1 (satellite 2) and 2 (satellite 3)
of its first word, read by one getter (0x40f290 of this build): `WAL_TYPEX_MPR_SATELLITE=1..3`
makes it answer that number.

## Network

The center and its satellites find each other by UDP broadcasts on port 10001: on one PC or
across PCs they run linked (`WAL_LINK=1`, the center cabinet 1, `link.rs`); a satellite alone
stops on error 4010 NETWORK TIMEOUT. The center takes its satellites at its start: one started
long after it (the center already running its rounds alone) is not answered (4010). The center
has no input of its own: on a desktop it stalled while another window had the focus
(`WAL_DESKTOP_ACTIVE=1`).

On one PC the launcher's split screen runs them together (`WAL_SPLITSCREEN`, the profile's
`splitscreen_*`): instance 1 the center (`MPRCenter.exe /multidisplay`, no player), instances
2-4 satellites 1-3 played by players 1-3, all in one window, each screen at the same scale:
side by side for two, the center above the satellites for three or four (its picture holds both
its screens, shown at 8:3).

## Center (COM1 board MPRA, COM2 board MPRB)

Lines end with CR LF. Version answer: `V:MPRA(C) CAPCOM BUILD 2017/06/10`, `1.00A`, a hex number,
on three lines; the board name's first 4 characters must be MPRA / MPRB. Unit lines
`<unit>:<hex>,...` (`EIO_UNIT_NAME`): MPRA KR roulette, KS roulette speed, ME meters, SW
switches, DB debug, E1 errors, KM mixer; MPRB KX roulette cover, LX LEDs, SX switches, DX debug,
E2 errors, BX balls. A board answer echoes the center's two command values first (the command
acknowledged), then the unit's state: `KR:<cmd>,<arg>,<status>,...` (status 8 stopped and
ready), `KX:<cmd>,<position>,<position>` (cover at the commanded position).

Roulette: a command is sent once (`KR:9,1`), `KR:0,0` (none) on the next polls; the board keeps
answering the last one. `KR:<cmd>,<arg>,<status>,<launched>,<v5>,<v6>`: during a round the
center sends `KR:9,n` for its n-th ball (status 9 while it turns), `<launched>` the balls
launched (the center counts no more balls in the pockets than launched plus the lucky gates':
else error 2101-2118 MAIN POCKET n ERROR, its pocket; back to 0 resets its counts). A ball
fallen: `BX:<pocket>,0,0,<sequence>,0`, the pocket a letter from `A` (0-17 pockets, 18-20 the
lucky gates), the sequence one more (mod 16) each ball, 0x10 none. The payload drops a ball into
a random pocket 4 s after each `KR:9,n`; after the round's last ball the center raises the cover
(`KX:1,10f`) and stops the roulette.

Switches: `SW:<w0>,<w1>,<w2>,<w3>,0,0` (32-bit words, `STRUCT_IO_UNIT_INPUT_BIT_ASSIGN`: lifter,
mixer, roulette rotation / position sensors, the medal channels between stations, active low
0x36360000); `SX:<w>,<hi>,<x>` (`STRUCT_IO_UNIT_INPUT58_BIT_ASSIGN`: pockets 0-17, lucky gates,
bCHECK0 = 0 and bCHECK1 = 1 or the board is reported miswired).

The center's serial library closes a port whose `GetCommProperties` current receive queue is
smaller than its `SetupComm` request.

Its boot (state machine at 0x4af130 of this build, `WAL_TYPEX_MPR_STATE_TRACE=4af130` logs it):
backup board (`zendbackup.rs`), CAPCOM logo, the boards' versions, the mechanics' check (counter
to 0x1ff), title, roulette and cover set up (`KR:5`, `KX:2,100`), roulette at home (`KR:9`, the
mechanics' state 4 from `KR` status 8, `SW` word 0 bit 7 position A, word 3 bits 3-6 = 12 and bit
2), the resource archives, then the game scene (state 0x65): the round field display's betting.

The roulette has its own screen: `/multidisplay` (or `-multidisplay`) on the command line opens
a second window, "SubDisplay".
The flag `/multidisplay` sets belongs to another object than the one the window set up tests
(0x604676), so it is never seen. `mprscreens.rs` takes the test out when the argument is
given, answers a second DXGI output (the first again), and composes the "SubDisplay" picture
into the main window (`WAL_TYPEX_MPR_SCREENS`: `split` default, `swap`, `game`, `monitors`).
Center only: the satellite with `/multidisplay` stays on its logo.
