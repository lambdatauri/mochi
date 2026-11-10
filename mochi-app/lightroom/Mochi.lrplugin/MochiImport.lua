--[[
Opens the groups Mochi handed off (ADR 0030).

Each photograph is added by reference: the original stays where it is and
is never copied or moved. A photograph already in the catalog, under any of
the paths Mochi lists for it, is reused instead of added again. The group's
photographs are gathered in a collection named after it inside the "Mochi"
collection set. Collections only ever gain photographs here; nothing in the
catalog is removed or changed, and later Lightroom edits are not sent back.
]]

local LrApplication = import "LrApplication"
local LrDialogs = import "LrDialogs"
local LrFileUtils = import "LrFileUtils"
local LrPathUtils = import "LrPathUtils"
local LrTasks = import "LrTasks"

local Handoff = require "MochiHandoff"

local M = {}

-- Seconds to wait for the catalog when another task is writing to it.
local WRITE_TIMEOUT = 30
-- Paths named in one message about photographs that could not be added.
local LISTED_FAILURES = 10

local busy = false
-- Requests the user was already told about, by path, so a request this
-- plug-in cannot read raises one message rather than one per poll.
local announced = {}

function M.handoffFolder()
  local text = LrFileUtils.readFile(LrPathUtils.child(_PLUGIN.path, "handoff-folder.txt"))
  if type(text) ~= "string" then
    return nil
  end
  text = text:gsub("[\r\n]+$", "")
  if text == "" then
    return nil
  end
  return text
end

local function pendingRequests(folder)
  local requests = {}
  if LrFileUtils.exists(folder) ~= "directory" then
    return requests
  end
  for path in LrFileUtils.files(folder) do
    if LrPathUtils.extension(path) == Handoff.EXTENSION then
      requests[#requests + 1] = path
    end
  end
  table.sort(requests)
  return requests
end

local function announceOnce(path, text, title, message)
  if announced[path] == text then
    return
  end
  announced[path] = text
  LrDialogs.message(title, message, "warning")
end

-- Returns nil when the catalog stayed busy, so the request is tried again.
local function catalogPhotos(catalog, handoff)
  local result = { photos = {}, added = 0, existing = 0, failed = {} }
  local missing = {}
  for _, item in ipairs(handoff.photos) do
    local found
    for _, path in ipairs(item.paths) do
      found = catalog:findPhotoByPath(path)
      if found then
        break
      end
    end
    if found then
      result.photos[#result.photos + 1] = found
      result.existing = result.existing + 1
    else
      missing[#missing + 1] = item
    end
  end
  if #missing == 0 then
    return result
  end

  local status = catalog:withWriteAccessDo("Add Photos from Mochi", function()
    for _, item in ipairs(missing) do
      local photo
      for _, path in ipairs(item.paths) do
        if LrFileUtils.exists(path) == "file" then
          local ok, added = LrTasks.pcall(function()
            return catalog:addPhoto(path)
          end)
          if ok and added then
            photo = added
            break
          end
        end
      end
      if photo then
        result.photos[#result.photos + 1] = photo
        result.added = result.added + 1
      else
        result.failed[#result.failed + 1] = item.paths[1]
      end
    end
  end, { timeout = WRITE_TIMEOUT })
  if status ~= "executed" then
    return nil
  end
  return result
end

-- Returns the collection, or nil when the catalog stayed busy.
local function gather(catalog, name, photos)
  local collection
  local status = catalog:withWriteAccessDo("Add Mochi Collection", function()
    local set = catalog:createCollectionSet(Handoff.COLLECTION_SET, nil, true)
    collection = catalog:createCollection(name, set, true)
    if #photos > 0 then
      collection:addPhotos(photos)
    end
  end, { timeout = WRITE_TIMEOUT })
  if status ~= "executed" then
    return nil
  end
  return collection
end

local function plural(count, word)
  if count == 1 then
    return "1 " .. word
  end
  return tostring(count) .. " " .. word .. "s"
end

local function report(handoff, result)
  local total = result.added + result.existing
  LrDialogs.showBezel(string.format("%s from Mochi in \226\128\156%s\226\128\157",
    plural(total, "photo"), handoff.groupName))
  if #result.failed == 0 then
    return
  end
  local lines = {}
  for index = 1, math.min(#result.failed, LISTED_FAILURES) do
    lines[#lines + 1] = result.failed[index]
  end
  if #result.failed > LISTED_FAILURES then
    lines[#lines + 1] = string.format("and %d more", #result.failed - LISTED_FAILURES)
  end
  LrDialogs.message(
    string.format("%s could not be added", plural(#result.failed, "photo")),
    "These files were moved, renamed, or are on a drive that is not connected, "
      .. "or Lightroom Classic cannot read them:\n\n" .. table.concat(lines, "\n"),
    "warning")
end

local function openRequest(catalog, path)
  local text = LrFileUtils.readFile(path)
  local handoff, reason = Handoff.parse(text)
  if not handoff then
    -- Mochi replaces requests atomically; a partial one is never final.
    if reason == "version" then
      announceOnce(path, text, "Update the Mochi plug-in",
        "This group was sent by a newer version of Mochi. In Mochi, open Settings and "
          .. "update the Lightroom Classic plug-in, then restart Lightroom Classic.")
    elseif reason == "invalid" then
      announceOnce(path, text, "Mochi could not open a group",
        "The request from Mochi is damaged. Open the group in Lightroom Classic from Mochi again.")
    end
    return
  end

  local result = catalogPhotos(catalog, handoff)
  if not result then
    return
  end
  local ok, collection = LrTasks.pcall(gather, catalog, handoff.groupName, result.photos)
  if not ok then
    announceOnce(path, text, "Mochi could not create the collection", tostring(collection))
    return
  end
  if not collection then
    return
  end

  -- Keep a newer request Mochi wrote for this group while this one ran.
  if LrFileUtils.readFile(path) == text then
    LrFileUtils.delete(path)
  end
  announced[path] = nil
  LrTasks.pcall(function()
    catalog:setActiveSources({ collection })
  end)
  report(handoff, result)
end

--[[
Opens every pending request. `manual` is true from the menu command, which
also explains when there is nothing to open.
]]
function M.openPending(manual)
  if busy then
    return
  end
  busy = true
  local ok, failure = LrTasks.pcall(function()
    local folder = M.handoffFolder()
    if not folder then
      if manual then
        LrDialogs.message("Reinstall the Mochi plug-in",
          "In Mochi, open Settings and install the Lightroom Classic plug-in again.", "warning")
      end
      return
    end
    local requests = pendingRequests(folder)
    if manual and #requests == 0 then
      LrDialogs.message("No groups waiting",
        "In Mochi, open a group and choose Open in Lightroom Classic.", "info")
    end
    local catalog = LrApplication.activeCatalog()
    for _, path in ipairs(requests) do
      openRequest(catalog, path)
    end
  end)
  busy = false
  if not ok and manual then
    LrDialogs.message("Mochi could not open a group", tostring(failure), "critical")
  end
end

return M
