--[[
Reads a Mochi handoff file (mochi-core/src/handoff.rs, ADR 0030).

Pure Lua 5.1 with no Lightroom imports, so it is tested outside Lightroom.
]]

local M = {}

M.FORMAT_VERSION = "1"
M.EXTENSION = "mochihandoff"

local function unescape(value)
  return (value:gsub("%%(%x%x)", function(hex)
    return string.char(tonumber(hex, 16))
  end))
end

local function fields(line)
  local result = {}
  for field in (line .. "\t"):gmatch("([^\t]*)\t") do
    result[#result + 1] = field
  end
  return result
end

local UUID = "^%x%x%x%x%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%x%x%x%x%x%x%x%x$"

local function isUuid(value)
  return type(value) == "string" and value:match(UUID) ~= nil
end

--[[
Returns a table
  { requestId, groupId, groupName, photos = { { assetId, paths = { ... } }, ... } }
or nil and a reason: "version" when the file needs a newer plug-in,
"incomplete" while it is being written or was truncated, "invalid" otherwise.
]]
function M.parse(text)
  if type(text) ~= "string" then
    return nil, "invalid"
  end
  local lines = {}
  for line in text:gmatch("([^\n]*)\n") do
    lines[#lines + 1] = line
  end
  local header = fields(lines[1] or "")
  if header[1] ~= "mochi-handoff" then
    return nil, "invalid"
  end
  if header[2] ~= M.FORMAT_VERSION then
    return nil, "version"
  end
  if lines[#lines] ~= "end" then
    return nil, "incomplete"
  end

  local handoff = { photos = {} }
  local byAsset = {}
  for index = 2, #lines - 1 do
    local record = fields(lines[index])
    local kind = record[1]
    if kind == "request" and #record == 2 and isUuid(record[2]) then
      handoff.requestId = record[2]
    elseif kind == "group" and #record == 3 and isUuid(record[2]) then
      handoff.groupId = record[2]
      handoff.groupName = unescape(record[3])
    elseif kind == "photo" and #record == 3 and isUuid(record[2]) and record[3] ~= "" then
      local photo = byAsset[record[2]]
      if not photo then
        photo = { assetId = record[2], paths = {} }
        byAsset[record[2]] = photo
        handoff.photos[#handoff.photos + 1] = photo
      end
      photo.paths[#photo.paths + 1] = unescape(record[3])
    else
      return nil, "invalid"
    end
  end
  if not handoff.requestId or not handoff.groupId or not handoff.groupName
      or handoff.groupName == "" then
    return nil, "invalid"
  end
  return handoff
end

--[[ The plug-in's collection set; each group gets one collection inside it. ]]
M.COLLECTION_SET = "Mochi"

return M
