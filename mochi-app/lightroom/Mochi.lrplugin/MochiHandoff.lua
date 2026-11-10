--[[
Reads Mochi's handoff files and group list (mochi-core/src/handoff.rs,
ADR 0030).

Pure Lua 5.1 with no Lightroom imports, so it is tested outside Lightroom.
]]

local M = {}

M.FORMAT_VERSION = "1"
M.EXTENSION = "mochihandoff"
-- The group list Mochi keeps in the handoff folder.
M.GROUP_INDEX_FILE = "groups.mochigroups"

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

-- Splits a file into its records after checking the header and closing
-- line. Returns the records, or nil and a reason.
local function records(text, kind)
  if type(text) ~= "string" then
    return nil, "invalid"
  end
  local lines = {}
  for line in text:gmatch("([^\n]*)\n") do
    lines[#lines + 1] = line
  end
  local header = fields(lines[1] or "")
  if header[1] ~= kind then
    return nil, "invalid"
  end
  if header[2] ~= M.FORMAT_VERSION then
    return nil, "version"
  end
  if lines[#lines] ~= "end" then
    return nil, "incomplete"
  end
  local result = {}
  for index = 2, #lines - 1 do
    result[#result + 1] = fields(lines[index])
  end
  return result
end

local function isPhoto(record)
  return record[1] == "photo" and #record == 3 and isUuid(record[2]) and record[3] ~= ""
end

local function isGroup(record)
  return record[1] == "group" and #record == 3 and isUuid(record[2]) and record[3] ~= ""
end

-- Adds a photo record to a group, keeping each image's copies together in
-- the order Mochi listed them.
local function addPhoto(group, byAsset, record)
  local photo = byAsset[record[2]]
  if not photo then
    photo = { assetId = record[2], paths = {} }
    byAsset[record[2]] = photo
    group.photos[#group.photos + 1] = photo
  end
  photo.paths[#photo.paths + 1] = unescape(record[3])
end

--[[
Returns a table
  { requestId, groupId, groupName, photos = { { assetId, paths = { ... } }, ... } }
or nil and a reason: "version" when the file needs a newer plug-in,
"incomplete" while it is being written or was truncated, "invalid" otherwise.
]]
function M.parse(text)
  local list, reason = records(text, "mochi-handoff")
  if not list then
    return nil, reason
  end
  local handoff = { photos = {} }
  local byAsset = {}
  for _, record in ipairs(list) do
    if record[1] == "request" and #record == 2 and isUuid(record[2]) then
      handoff.requestId = record[2]
    elseif isGroup(record) and not handoff.groupId then
      handoff.groupId = record[2]
      handoff.groupName = unescape(record[3])
    elseif isPhoto(record) and handoff.groupId then
      addPhoto(handoff, byAsset, record)
    else
      return nil, "invalid"
    end
  end
  if not handoff.requestId or not handoff.groupId or handoff.groupName == "" then
    return nil, "invalid"
  end
  return handoff
end

--[[
Reads the group list Mochi keeps while the plug-in is installed. Returns
  { groups = { { groupId, groupName, photos = { ... } }, ... } }
in Mochi's order, or nil and a reason as for `parse`.
]]
function M.parseIndex(text)
  local list, reason = records(text, "mochi-groups")
  if not list then
    return nil, reason
  end
  local index = { groups = {} }
  local group, byAsset
  for _, record in ipairs(list) do
    if isGroup(record) then
      group = { groupId = record[2], groupName = unescape(record[3]), photos = {} }
      byAsset = {}
      index.groups[#index.groups + 1] = group
    elseif isPhoto(record) and group then
      addPhoto(group, byAsset, record)
    else
      return nil, "invalid"
    end
  end
  return index
end

--[[ The plug-in's collection set; each group gets one collection inside it. ]]
M.COLLECTION_SET = "Mochi"

return M
