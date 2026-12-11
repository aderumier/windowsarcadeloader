-- MAME autoboot script (-autoboot_script wal.lua): the common free play option
-- (WAL_ARCADEPC_FREEPLAY, else WAL_FREEPLAY) written in the game's EEPROM (93C86, MAME's
-- ":eeprom" m_data): byte 0x21 bit 0x10 is the operator menu's COIN OPTIONS > FREE PLAY, no
-- checksum. Set before the game reads its settings (the EEPROM MAME loaded from nvram\); an
-- EEPROM the game has not set up yet (no "APOR" at 0: a first boot, the game writes its
-- factory settings, the header first) is changed 2 s after the header appears, and the board
-- reset to read it again (a hard reset: MAME saves the EEPROM, starts the machine again and
-- loads it; the board froze on its boot screen after a soft reset).
local function setting(name)
  local v = os.getenv(name)
  if v == nil or v == "" then return nil end
  v = v:lower()
  return v == "1" or v == "true" or v == "on"
end

local free = setting("WAL_ARCADEPC_FREEPLAY")
if free == nil then free = setting("WAL_FREEPLAY") end
if free == nil then return end

local eeprom = manager.machine.devices[":eeprom"]
local index
for name, i in pairs(eeprom and eeprom.items or {}) do
  if name:match("m_data$") then index = i end
end
if index == nil then
  emu.print_error("wal.lua: the EEPROM's data not found, free play unchanged")
  return
end
local data = emu.item(index)

local FREEPLAY_BYTE, FREEPLAY_BIT = 0x21, 0x10

local function set_up()
  return data:read(0) == 0x41 and data:read(1) == 0x50 and data:read(2) == 0x4f and data:read(3) == 0x52
end

-- true when the byte had to change
local function apply()
  local old = data:read(FREEPLAY_BYTE)
  local new = free and (old | FREEPLAY_BIT) or (old & ~FREEPLAY_BIT & 0xff)
  if new == old then return false end
  data:write(FREEPLAY_BYTE, new)
  emu.print_info(string.format("wal.lua: free play %s (EEPROM byte 0x%02x: 0x%02x)", free and "on" or "off", FREEPLAY_BYTE, new))
  return true
end

if set_up() then
  apply()
else
  -- a first boot: wait for the game's factory settings, then reset the board to read ours
  local since = nil
  wal_first_boot = emu.add_machine_frame_notifier(function()
    if not set_up() then return end
    since = since or manager.machine.time:as_double()
    if manager.machine.time:as_double() - since < 2 then return end
    wal_first_boot:unsubscribe()
    wal_first_boot = nil
    if apply() then manager.machine:hard_reset() end
  end)
end
