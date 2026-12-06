-- MAME autoboot script (-autoboot_script wal.lua): the seatbelts of the 8 seats fastened (the
-- interlocks: the ride starts only with them; toggles, off at each start otherwise)
local belts = manager.machine.ioport.ports[":mainpcb:PLAYERS0"]
for i = 1, 8 do
  belts.fields["Player " .. i .. " Seatbelt"]:set_value(1)
end
