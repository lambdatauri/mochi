--[[
Tests for the Mochi Lightroom Classic plug-in, run with Lua 5.1 against a
fake Lightroom SDK:

  lua5.1 mochi-app/lightroom/tests/run.lua mochi-app/lightroom

The Rust test `lightroom_plugin_lua_tests` runs this when Lua 5.1 is found.
]]

local root = assert(arg[1], "usage: run.lua <mochi-app/lightroom>")
package.path = root .. "/Mochi.lrplugin/?.lua;" .. package.path

local function readFile(path)
  local file = assert(io.open(path, "rb"))
  local text = file:read("*a")
  file:close()
  return text
end

local FIXTURE = readFile(root .. "/tests/fixture.mochihandoff")
local GROUPS = readFile(root .. "/tests/groups.mochigroups")
local PLUGIN = "/plugins/Mochi.lrplugin"
local FOLDER = "/data/lightroom-handoff"

-- The fake SDK ---------------------------------------------------------

local fs, catalog, dialogs, bezels, writeStatus, onWrite, progress, cancelAfter, picker
-- Lines the plug-in logs, and the fake clock, in seconds.
local logged, clock = {}, 0

local function newCatalog()
  local photos = {}
  local sets, collections = {}, {}
  local self = { photos = photos, sets = sets, collections = collections, active = nil, writes = 0 }
  function self:findPhotoByPath(path)
    return photos[path]
  end
  function self:withWriteAccessDo(_, action, options)
    assert(options and options.timeout, "writes must not wait forever")
    if writeStatus ~= "executed" then
      return writeStatus
    end
    self.inWrite = true
    action()
    self.inWrite = false
    self.writes = self.writes + 1
    if onWrite then
      onWrite()
    end
    return "executed"
  end
  function self:addPhoto(path)
    assert(self.inWrite, "addPhoto needs write access")
    if not fs[path] or fs[path] == "unsupported" then
      error("cannot import " .. path)
    end
    assert(not photos[path], "added twice: " .. path)
    photos[path] = { path = path }
    return photos[path]
  end
  function self:createCollectionSet(name, parent, returnExisting)
    assert(self.inWrite and parent == nil and returnExisting)
    sets[name] = sets[name] or { name = name }
    return sets[name]
  end
  function self:createCollection(name, set, returnExisting)
    assert(self.inWrite and returnExisting)
    local key = set.name .. "/" .. name
    if not collections[key] then
      local members = {}
      collections[key] = { members = members }
      collections[key].addPhotos = function(_, list)
        assert(catalog.inWrite)
        for _, photo in ipairs(list) do
          members[photo.path] = true
        end
      end
    end
    return collections[key]
  end
  function self:setActiveSources(sources)
    self.active = sources[1]
  end
  return self
end

local sdk = {
  LrApplication = { activeCatalog = function() return catalog end },
  LrDialogs = {
    message = function(title, message) dialogs[#dialogs + 1] = { title = title, message = message } end,
    showBezel = function(message) bezels[#bezels + 1] = message end,
    -- `picker` plays the user: it gets the checkbox labels and returns the
    -- indexes to tick, or nil to cancel.
    presentModalDialog = function(options)
      local properties = options.contents.bind_to_object
      local labels, keys = {}, {}
      local function walk(view)
        if type(view) ~= "table" then
          return
        end
        if view.value and view.value.bind then
          labels[#labels + 1] = view.title
          keys[#keys + 1] = view.value.bind
        end
        for _, child in ipairs(view) do
          walk(child)
        end
      end
      walk(options.contents)
      local ticked = picker(labels, options)
      if not ticked then
        return "cancel"
      end
      for _, index in ipairs(ticked) do
        properties[keys[index]] = true
      end
      return "ok"
    end,
  },
  LrBinding = { makePropertyTable = function() return {} end },
  LrFunctionContext = { callWithContext = function(_, action) return action({}) end },
  LrView = {
    bind = function(key) return { bind = key } end,
    osFactory = function()
      local view = function(_, properties) return properties end
      return {
        column = view,
        checkbox = view,
        static_text = view,
        scrolled_view = view,
        control_spacing = function() return 8 end,
      }
    end,
  },
  LrFileUtils = {
    readFile = function(path)
      local value = fs[path]
      if type(value) == "function" then
        return value()
      end
      if type(value) == "string" and value ~= "file" and value ~= "unsupported" then
        return value
      end
      return nil
    end,
    exists = function(path)
      if path == FOLDER then
        return fs[FOLDER] and "directory" or false
      end
      return fs[path] and "file" or false
    end,
    files = function(folder)
      local names = {}
      for path in pairs(fs) do
        if path:sub(1, #folder + 1) == folder .. "/" then
          names[#names + 1] = path
        end
      end
      local index = 0
      return function()
        index = index + 1
        return names[index]
      end
    end,
    delete = function(path) fs[path] = nil return true end,
  },
  LrPathUtils = {
    child = function(parent, name) return parent .. "/" .. name end,
    extension = function(path) return path:match("%.([^./\\]+)$") or "" end,
  },
  LrProgressScope = function(options)
    progress = { title = options.title, portions = {}, isDone = false }
    function progress:setCancelable(value) self.cancelable = value end
    function progress:setPortionComplete(done, total) self.portions[#self.portions + 1] = { done, total } end
    function progress:isCanceled() return cancelAfter ~= nil and #self.portions >= cancelAfter end
    function progress:done() self.isDone = true end
    return progress
  end,
  LrTasks = { pcall = pcall, yield = function() end },
  LrDate = { currentTime = function() clock = clock + 0.5 return clock end },
  LrLogger = function()
    local logger = {}
    function logger:enable(target) self.target = target end
    function logger:info(text) logged[#logged + 1] = text end
    function logger:infof(format, ...) logged[#logged + 1] = string.format(format, ...) end
    return logger
  end,
}
function import(name) -- luacheck: ignore (the SDK's global)
  return assert(sdk[name], "unexpected import " .. name)
end
_PLUGIN = { path = PLUGIN }

local Handoff = require "MochiHandoff"
local MochiImport = require "MochiImport"

local REQUEST = FOLDER .. "/00000000-0000-0000-0000-000000000002.mochihandoff"
local GROUP = "Iceland 100% \t aurora\nnight"
local FIRST = "/Volumes/Photos/2024/IMG_0001.CR3"
local BACKUP = "/Users/ana/Backup/IMG_0001.CR3"
local OTHER = "D:\\Fotos\\\195\145and\195\186\\DSC_0042.NEF"

local function reset()
  fs = { [PLUGIN .. "/handoff-folder.txt"] = FOLDER .. "\n", [FOLDER] = true, [REQUEST] = FIXTURE }
  catalog = newCatalog()
  dialogs, bezels = {}, {}
  writeStatus, onWrite, progress, cancelAfter, picker = "executed", nil, nil, nil, nil
  logged = {}
end

-- A request for `count` images, one copy each, all on disk.
local function largeRequest(count)
  local lines = { "mochi-handoff\t1", "request\t00000000-0000-0000-0000-000000000001",
    "group\t00000000-0000-0000-0000-000000000002\tBig" }
  for index = 1, count do
    local path = string.format("/photos/%03d.CR3", index)
    fs[path] = "file"
    lines[#lines + 1] = string.format("photo\t00000000-0000-0000-0000-%012d\t%s", index, path)
  end
  lines[#lines + 1] = "end"
  return table.concat(lines, "\n") .. "\n"
end

local function count(map)
  local total = 0
  for _ in pairs(map) do
    total = total + 1
  end
  return total
end

-- Tests ----------------------------------------------------------------

local tests = {}

tests["parses the fixture Mochi writes"] = function()
  local handoff = assert(Handoff.parse(FIXTURE))
  assert(handoff.requestId == "00000000-0000-0000-0000-000000000001")
  assert(handoff.groupId == "00000000-0000-0000-0000-000000000002")
  assert(handoff.groupName == GROUP, handoff.groupName)
  assert(#handoff.photos == 2)
  assert(handoff.photos[1].paths[1] == FIRST and handoff.photos[1].paths[2] == BACKUP)
  assert(#handoff.photos[2].paths == 1 and handoff.photos[2].paths[1] == OTHER)
end

tests["rejects newer, partial, and damaged requests"] = function()
  local _, reason = Handoff.parse((FIXTURE:gsub("^mochi%-handoff\t1", "mochi-handoff\t2")))
  assert(reason == "version")
  _, reason = Handoff.parse(FIXTURE:sub(1, -5))
  assert(reason == "incomplete")
  _, reason = Handoff.parse(FIXTURE:sub(1, 40))
  assert(reason == "incomplete")
  _, reason = Handoff.parse((FIXTURE:gsub("photo\t00000000", "photo\tnot-a-uuid", 1)))
  assert(reason == "invalid")
  _, reason = Handoff.parse((FIXTURE:gsub("group\t[^\n]*\n", "")))
  assert(reason == "invalid")
  _, reason = Handoff.parse("something else\nend\n")
  assert(reason == "invalid")
  _, reason = Handoff.parse(nil)
  assert(reason == "invalid")
end

tests["adds by reference, reuses catalog photos, and gathers a collection"] = function()
  reset()
  fs[FIRST], fs[BACKUP], fs[OTHER] = "file", "file", "file"
  catalog.photos[BACKUP] = { path = BACKUP }
  MochiImport.openPending(false)
  assert(catalog.photos[FIRST] == nil, "a copy already in the catalog is reused")
  assert(catalog.photos[OTHER], "a new photo is added")
  local collection = assert(catalog.collections["Mochi/" .. GROUP])
  assert(collection.members[BACKUP] and collection.members[OTHER])
  assert(catalog.active == collection, "the collection is shown")
  assert(fs[REQUEST] == nil, "the request is done")
  assert(#dialogs == 0 and #bezels == 1, bezels[1])
  assert(bezels[1]:find("2 photos", 1, true))
end

tests["opening the same group again adds nothing twice"] = function()
  reset()
  fs[FIRST], fs[OTHER] = "file", "file"
  MochiImport.openPending(false)
  fs[REQUEST] = FIXTURE
  MochiImport.openPending(false)
  local count = 0
  for _ in pairs(catalog.photos) do
    count = count + 1
  end
  assert(count == 2)
  assert(fs[REQUEST] == nil)
end

tests["tries the next copy and reports photos it cannot add"] = function()
  reset()
  fs[BACKUP] = "file"
  fs[OTHER] = "unsupported"
  MochiImport.openPending(false)
  assert(catalog.photos[BACKUP], "the first copy that exists is added")
  assert(catalog.photos[OTHER] == nil)
  assert(catalog.collections["Mochi/" .. GROUP].members[BACKUP])
  assert(#dialogs == 1 and dialogs[1].title == "1 photo could not be added")
  assert(dialogs[1].message:find(OTHER, 1, true))
  assert(fs[REQUEST] == nil)
end

tests["a busy catalog keeps the request for the next check"] = function()
  reset()
  fs[FIRST], fs[OTHER] = "file", "file"
  writeStatus = "aborted"
  MochiImport.openPending(false)
  assert(fs[REQUEST] == FIXTURE)
  assert(#dialogs == 0 and #bezels == 0)
  writeStatus = "executed"
  MochiImport.openPending(false)
  assert(fs[REQUEST] == nil and catalog.photos[FIRST])
end

tests["a request replaced while opening is kept"] = function()
  reset()
  fs[FIRST], fs[OTHER] = "file", "file"
  local newer = (FIXTURE:gsub("000000000001\n", "000000000009\n", 1))
  onWrite = function() fs[REQUEST] = newer end
  MochiImport.openPending(false)
  assert(fs[REQUEST] == newer)
end

tests["a request from a newer Mochi asks for an update once"] = function()
  reset()
  fs[REQUEST] = (FIXTURE:gsub("^mochi%-handoff\t1", "mochi-handoff\t2"))
  MochiImport.openPending(false)
  MochiImport.openPending(false)
  assert(#dialogs == 1 and dialogs[1].title == "Update the Mochi plug-in")
  assert(fs[REQUEST], "left for an updated plug-in")
  assert(catalog.writes == 0)
end

tests["the menu command explains an empty queue and a broken install"] = function()
  reset()
  fs[REQUEST] = nil
  MochiImport.openPending(true)
  assert(#dialogs == 1 and dialogs[1].title == "No groups waiting")
  fs[PLUGIN .. "/handoff-folder.txt"] = nil
  MochiImport.openPending(true)
  assert(#dialogs == 2 and dialogs[2].title == "Reinstall the Mochi plug-in")
  MochiImport.openPending(false)
  assert(#dialogs == 2, "the background check stays quiet")
end

tests["adds a large group in batches the collection shows as they land"] = function()
  reset()
  fs[REQUEST] = largeRequest(60)
  local membersAtWrite = {}
  onWrite = function()
    local collection = catalog.collections["Mochi/Big"]
    membersAtWrite[#membersAtWrite + 1] = collection and count(collection.members) or 0
  end
  MochiImport.openPending(false)
  assert(count(catalog.photos) == 60)
  assert(count(catalog.collections["Mochi/Big"].members) == 60)
  -- The empty collection, then three batches of at most 25, each followed
  -- by gathering it.
  assert(catalog.writes == 7, catalog.writes)
  assert(table.concat(membersAtWrite, ",") == "0,0,25,25,50,50,60", table.concat(membersAtWrite, ","))
  assert(#progress.portions == 3 and progress.portions[3][1] == 50 and progress.portions[3][2] == 60)
  assert(progress.cancelable and progress.isDone)
  assert(fs[REQUEST] == nil)
  assert(bezels[1]:find("60 photos", 1, true), bezels[1])
end

tests["logs timings and counts for each batch, never paths"] = function()
  reset()
  fs[REQUEST] = largeRequest(30)
  MochiImport.openPending(false)
  local text = table.concat(logged, "\n")
  assert(#logged == 4, text)
  assert(logged[1]:find("^open: 30 images, 0 in catalog, 30 to add"), logged[1])
  assert(logged[2]:find("^batch 1: 25 images, 25 added, 0 failed; write [%d.]+s %(wait"), logged[2])
  assert(logged[3]:find("^batch 26: 5 images, 5 added"), logged[3])
  assert(logged[4]:find("^open: done in [%d.]+s, 30 added, 0 already in catalog, 0 failed$"), logged[4])
  assert(not text:find("/photos/", 1, true), text)
end

tests["canceling keeps the photos added so far and ends the request"] = function()
  reset()
  fs[REQUEST] = largeRequest(60)
  cancelAfter = 2
  MochiImport.openPending(false)
  assert(count(catalog.photos) == 50)
  assert(count(catalog.collections["Mochi/Big"].members) == 50)
  assert(fs[REQUEST] == nil, "a canceled request is not reopened")
  assert(progress.isDone)
  assert(bezels[1]:find("^Stopped: 50 photos"), bezels[1])
end

tests["an interrupted open resumes without adding twice"] = function()
  reset()
  fs[REQUEST] = largeRequest(60)
  local writes = 0
  onWrite = function()
    writes = writes + 1
    if writes == 4 then
      writeStatus = "aborted"
    end
  end
  MochiImport.openPending(false)
  -- The second batch was added, but the catalog was busy before it joined
  -- the collection.
  assert(count(catalog.photos) == 50 and fs[REQUEST], "added batches stay")
  assert(count(catalog.collections["Mochi/Big"].members) == 25)
  writeStatus, onWrite = "executed", nil
  MochiImport.openPending(false)
  assert(count(catalog.photos) == 60)
  assert(count(catalog.collections["Mochi/Big"].members) == 60)
  assert(fs[REQUEST] == nil)
  assert(bezels[1]:find("60 photos", 1, true), bezels[1])
end

local GROUP_LIST = FOLDER .. "/groups.mochigroups"

tests["parses the group list Mochi keeps"] = function()
  local index = assert(Handoff.parseIndex(GROUPS))
  assert(#index.groups == 2)
  local first, second = index.groups[1], index.groups[2]
  assert(first.groupId == "00000000-0000-0000-0000-000000000002" and first.groupName == GROUP)
  assert(#first.photos == 2 and first.photos[1].paths[2] == BACKUP and first.photos[2].paths[1] == OTHER)
  assert(second.groupName == "Lofoten" and second.photos[1].paths[1] == "E:\\Lofoten\\_DSC1234.ARW")
  assert(#assert(Handoff.parseIndex("mochi-groups\t1\nend\n")).groups == 0)
  local _, reason = Handoff.parseIndex((GROUPS:gsub("^mochi%-groups\t1", "mochi-groups\t2")))
  assert(reason == "version")
  _, reason = Handoff.parseIndex(GROUPS:sub(1, -5))
  assert(reason == "incomplete")
  _, reason = Handoff.parseIndex("mochi-groups\t1\nphoto\t00000000-0000-0000-0000-000000000001\t/a\nend\n")
  assert(reason == "invalid", "a photo needs a group")
  _, reason = Handoff.parseIndex(FIXTURE)
  assert(reason == "invalid", "a handoff is not a group list")
  _, reason = Handoff.parse(GROUPS)
  assert(reason == "invalid", "a group list is not a handoff")
end

tests["opens the groups chosen from Mochi's list"] = function()
  reset()
  fs[REQUEST] = nil
  fs[GROUP_LIST] = GROUPS
  fs[FIRST], fs[OTHER], fs["E:\\Lofoten\\_DSC1234.ARW"] = "file", "file", "file"
  local shown
  picker = function(labels)
    shown = labels
    return { 2 }
  end
  MochiImport.chooseAndOpen()
  assert(shown[1] == GROUP .. " \226\128\148 2 photos", shown[1])
  assert(shown[2] == "Lofoten \226\128\148 1 photo", shown[2])
  assert(catalog.collections["Mochi/Lofoten"].members["E:\\Lofoten\\_DSC1234.ARW"])
  assert(catalog.collections["Mochi/" .. GROUP] == nil, "only the ticked group opens")
  assert(count(catalog.photos) == 1)
  assert(fs[GROUP_LIST] == GROUPS, "the list is Mochi's to change")
  assert(#dialogs == 0 and bezels[1]:find("Lofoten", 1, true), bezels[1])

  -- Choosing both later reuses Lofoten's photo and adds the other group.
  picker = function() return { 1, 2 } end
  MochiImport.chooseAndOpen()
  assert(count(catalog.photos) == 3)
  assert(count(catalog.collections["Mochi/" .. GROUP].members) == 2)
  assert(count(catalog.collections["Mochi/Lofoten"].members) == 1)
end

tests["canceling the group dialog opens nothing"] = function()
  reset()
  fs[GROUP_LIST] = GROUPS
  picker = function() return nil end
  MochiImport.chooseAndOpen()
  assert(catalog.writes == 0 and #dialogs == 0)
  picker = function() return {} end
  MochiImport.chooseAndOpen()
  assert(catalog.writes == 0 and #dialogs == 0)
end

tests["the group dialog explains a missing, newer, or empty list"] = function()
  reset()
  picker = function() error("no dialog expected") end
  MochiImport.chooseAndOpen()
  assert(dialogs[1].title == "No groups from Mochi yet")
  fs[GROUP_LIST] = (GROUPS:gsub("^mochi%-groups\t1", "mochi-groups\t2"))
  MochiImport.chooseAndOpen()
  assert(dialogs[2].title == "Update the Mochi plug-in")
  fs[GROUP_LIST] = GROUPS:sub(1, 30)
  MochiImport.chooseAndOpen()
  assert(dialogs[3].title == "Mochi is updating its groups")
  fs[GROUP_LIST] = "mochi-groups\t1\nend\n"
  MochiImport.chooseAndOpen()
  assert(dialogs[4].title == "No groups in Mochi")
  fs[PLUGIN .. "/handoff-folder.txt"] = nil
  MochiImport.chooseAndOpen()
  assert(dialogs[5].title == "Reinstall the Mochi plug-in")
  assert(catalog.writes == 0)
end

local names = {}
for name in pairs(tests) do
  names[#names + 1] = name
end
table.sort(names)
local failed = 0
for _, name in ipairs(names) do
  local ok, failure = pcall(tests[name])
  if ok then
    print("ok   " .. name)
  else
    failed = failed + 1
    print("FAIL " .. name .. ": " .. tostring(failure))
  end
end
print(string.format("%d passed, %d failed", #names - failed, failed))
os.exit(failed == 0 and 0 or 1)
