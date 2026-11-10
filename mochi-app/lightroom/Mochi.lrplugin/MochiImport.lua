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
local LrDate = import "LrDate"
local LrDialogs = import "LrDialogs"
local LrFileUtils = import "LrFileUtils"
local LrLogger = import "LrLogger"
local LrPathUtils = import "LrPathUtils"
local LrProgressScope = import "LrProgressScope"
local LrTasks = import "LrTasks"

local Handoff = require "MochiHandoff"
local Picker = require "MochiPicker"

local M = {}

-- Seconds to wait for the catalog when another task is writing to it.
local WRITE_TIMEOUT = 30
-- Photographs added per catalog write; see openGroup.
local BATCH_SIZE = 25
-- Paths named in one message about photographs that could not be added.
local LISTED_FAILURES = 10

-- Timings and counts, never paths, in Lightroom's log folder
-- (Logs/LrClassicLogs/Mochi.log), so a slow open can be explained.
local log = LrLogger("Mochi")
log:enable("logfile")

local function since(start)
  return LrDate.currentTime() - start
end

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

-- The photographs listed in a request that are already in the catalog,
-- under any of their copies, and the requested images that are not.
local function findInCatalog(catalog, handoff)
  local found, missing = {}, {}
  for _, item in ipairs(handoff.photos) do
    local photo
    for _, path in ipairs(item.paths) do
      photo = catalog:findPhotoByPath(path)
      if photo then
        break
      end
    end
    if photo then
      found[#found + 1] = photo
    else
      missing[#missing + 1] = item
    end
  end
  return found, missing
end

-- Adds one batch by reference, trying each copy in order. Returns the added
-- photographs and the first path of each image that could not be added, or
-- nil when the catalog stayed busy.
local function addBatch(catalog, items, timing)
  local added, failed = {}, {}
  local asked = LrDate.currentTime()
  local status = catalog:withWriteAccessDo("Add Photos from Mochi", function()
    timing.wait = since(asked)
    for _, item in ipairs(items) do
      local photo
      for _, path in ipairs(item.paths) do
        local checked = LrDate.currentTime()
        local exists = LrFileUtils.exists(path) == "file"
        timing.exists = timing.exists + since(checked)
        if exists then
          local adding = LrDate.currentTime()
          local ok, result = LrTasks.pcall(function()
            return catalog:addPhoto(path)
          end)
          local took = since(adding)
          timing.add = timing.add + took
          timing.slowest = math.max(timing.slowest, took)
          if ok and result then
            photo = result
            break
          end
        end
      end
      if photo then
        added[#added + 1] = photo
      else
        failed[#failed + 1] = item.paths[1]
      end
    end
  end, { timeout = WRITE_TIMEOUT })
  timing.write = since(asked)
  if status ~= "executed" then
    return nil
  end
  return added, failed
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
  local summary = string.format("%s from Mochi in \226\128\156%s\226\128\157",
    plural(total, "photo"), handoff.groupName)
  if result.canceled then
    summary = "Stopped: " .. summary
  end
  LrDialogs.showBezel(summary)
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

--[[
Adds the request's photographs in batches, each in its own catalog write,
and gathers each batch into the collection as it lands. Lightroom reads
every new file as it adds it, so one write for a large group would hold the
catalog for minutes with nothing to show and lose everything if Lightroom
stopped; batches show progress, can be canceled, and survive an interrupted
run, whose photographs the next run finds in the catalog. Returns nil when
the catalog stayed busy, so the request is tried again.
]]
local function openGroup(catalog, handoff, progress)
  local started = LrDate.currentTime()
  local found, missing = findInCatalog(catalog, handoff)
  log:infof("open: %d images, %d in catalog, %d to add, lookup %.2fs",
    #handoff.photos, #found, #missing, since(started))
  local result = { added = 0, existing = #found, failed = {}, canceled = false }
  local collection = gather(catalog, handoff.groupName, found)
  if not collection then
    log:info("open: catalog busy")
    return nil
  end
  LrTasks.pcall(function()
    catalog:setActiveSources({ collection })
  end)
  for first = 1, #missing, BATCH_SIZE do
    if progress:isCanceled() then
      result.canceled = true
      break
    end
    progress:setPortionComplete(first - 1, #missing)
    local batch = {}
    for index = first, math.min(first + BATCH_SIZE - 1, #missing) do
      batch[#batch + 1] = missing[index]
    end
    local timing = { wait = 0, exists = 0, add = 0, slowest = 0, write = 0 }
    local added, failed = addBatch(catalog, batch, timing)
    if not added then
      log:infof("batch %d: catalog busy after %.2fs", first, timing.write)
      return nil
    end
    local gathering = LrDate.currentTime()
    if not gather(catalog, handoff.groupName, added) then
      log:infof("batch %d: catalog busy", first)
      return nil
    end
    log:infof("batch %d: %d images, %d added, %d failed; write %.2fs (wait %.2fs, "
        .. "file checks %.2fs, addPhoto %.2fs, %.2fs a photo, slowest %.2fs); collection %.2fs",
      first, #batch, #added, #failed, timing.write, timing.wait, timing.exists, timing.add,
      timing.add / math.max(#added + #failed, 1), timing.slowest, since(gathering))
    result.added = result.added + #added
    for _, path in ipairs(failed) do
      result.failed[#result.failed + 1] = path
    end
    LrTasks.yield()
  end
  log:infof("open: done in %.2fs, %d added, %d already in catalog, %d failed%s",
    since(started), result.added, result.existing, #result.failed,
    result.canceled and ", canceled" or "")
  return result
end

-- Opens one group under a progress bar and reports it. Returns "busy" when
-- the catalog stayed busy, "done" otherwise, or nil and the error.
local function run(catalog, handoff)
  local progress = LrProgressScope({
    title = string.format("Opening \226\128\156%s\226\128\157 from Mochi", handoff.groupName),
  })
  progress:setCancelable(true)
  local ok, result = LrTasks.pcall(openGroup, catalog, handoff, progress)
  progress:done()
  if not ok then
    return nil, tostring(result)
  end
  if not result then
    return "busy"
  end
  report(handoff, result)
  return "done"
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

  local status, failure = run(catalog, handoff)
  if not status then
    announceOnce(path, text, "Mochi could not open a group", failure)
    return
  end
  if status == "busy" then
    return
  end
  -- Keep a newer request Mochi wrote for this group while this one ran. A
  -- canceled request is done too: the user stopped it, and Mochi can send
  -- the group again.
  if LrFileUtils.readFile(path) == text then
    LrFileUtils.delete(path)
  end
  announced[path] = nil
end

-- Runs `work` unless another open is running, so the background check and
-- the menu commands never add the same photographs at once. Returns false
-- when busy.
local function exclusive(work)
  if busy then
    return false
  end
  busy = true
  local ok, failure = LrTasks.pcall(work)
  busy = false
  if not ok then
    error(failure, 0)
  end
  return true
end

local function folderOrExplain(manual)
  local folder = M.handoffFolder()
  if not folder and manual then
    LrDialogs.message("Reinstall the Mochi plug-in",
      "In Mochi, open Settings and install the Lightroom Classic plug-in again.", "warning")
  end
  return folder
end

--[[
Opens every pending request. `manual` is true from the menu command, which
also explains when there is nothing to open.
]]
function M.openPending(manual)
  local ok, failure = LrTasks.pcall(exclusive, function()
    local folder = folderOrExplain(manual)
    if not folder then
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
  if not ok and manual then
    LrDialogs.message("Mochi could not open a group", tostring(failure), "critical")
  end
end

-- The group list Mochi keeps, or nil after explaining why it cannot be used.
local function readGroupList()
  local folder = folderOrExplain(true)
  if not folder then
    return nil
  end
  local text = LrFileUtils.readFile(LrPathUtils.child(folder, Handoff.GROUP_INDEX_FILE))
  if type(text) ~= "string" then
    LrDialogs.message("No groups from Mochi yet",
      "Open Mochi on this computer; it lists its groups here while the plug-in is installed.",
      "info")
    return nil
  end
  local index, reason = Handoff.parseIndex(text)
  if index then
    return index
  end
  if reason == "version" then
    LrDialogs.message("Update the Mochi plug-in",
      "This list was written by a newer version of Mochi. In Mochi, open Settings and "
        .. "update the Lightroom Classic plug-in, then restart Lightroom Classic.", "warning")
  elseif reason == "incomplete" then
    LrDialogs.message("Mochi is updating its groups", "Try again in a moment.", "info")
  else
    LrDialogs.message("Mochi could not list its groups",
      "The list from Mochi is damaged. Open Mochi to write it again.", "warning")
  end
  return nil
end

--[[
File > Plug-in Extras > Open a Mochi Group: lets the user choose groups from
the list Mochi keeps, then opens each one as a collection.
]]
function M.chooseAndOpen()
  local index = readGroupList()
  if not index then
    return
  end
  if #index.groups == 0 then
    LrDialogs.message("No groups in Mochi",
      "Groups with photos on a known drive appear here. Create one in Mochi first.", "info")
    return
  end
  local chosen = Picker.choose(index.groups)
  if not chosen or #chosen == 0 then
    return
  end
  local ok, ran = LrTasks.pcall(exclusive, function()
    local catalog = LrApplication.activeCatalog()
    for _, group in ipairs(chosen) do
      local status, failure = run(catalog, group)
      if not status then
        LrDialogs.message("Mochi could not open a group", failure, "critical")
      elseif status == "busy" then
        LrDialogs.message("Lightroom Classic is busy",
          "Another task is using the catalog. Try again when it finishes.", "info")
        return
      end
    end
  end)
  if not ok then
    LrDialogs.message("Mochi could not open a group", tostring(ran), "critical")
  elseif not ran then
    LrDialogs.message("Mochi is already opening a group",
      "Try again when it finishes.", "info")
  end
end

return M
