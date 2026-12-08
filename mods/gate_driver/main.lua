-- The gate's driver mod (docs/lua-modding.md, "The gate's driver mod"). Ships disabled: a run enables a copy of it.
-- It needs LARP_GAME_ACTIONS=1 for the player's position. An optional gate.txt beside this file sets
-- `mode = idle` or `mode = roam` and any number of driver.lua's defaults (`give_up = 600`, ...), one a line.

local driver = require("driver")

local config = {}
local text = larp.read_file("gate.txt")
if text then
  for line in text:gmatch("[^\r\n]+") do
    local key, value = line:match("^%s*([%w_]+)%s*=%s*(.-)%s*$")
    if key == "mode" and (value == "idle" or value == "roam") then
      config.mode = value
    elseif key and type(driver.defaults[key]) == "number" and tonumber(value) then
      config[key] = tonumber(value)
    end
  end
end

local d = driver.new({
  time = larp.time,
  frame = larp.frame,
  position = larp.player_position,
  hold = larp.hold_keys,
  release = larp.release_keys,
  shot = larp.screenshot,
  log = larp.log,
}, config)
larp.log("GATE", "loaded", "mode=" .. d.cfg.mode)
larp.on("frame", function() d:step() end)
