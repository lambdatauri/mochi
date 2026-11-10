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
local PLUGIN = "/plugins/Mochi.lrplugin"
local FOLDER = "/data/lightroom-handoff"

-- The fake SDK ---------------------------------------------------------

local fs, catalog, dialogs, bezels, writeStatus, onWrite, progress, cancelAfter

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
  writeStatus, onWrite, progress, cancelAfter = "executed", nil, nil, nil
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
