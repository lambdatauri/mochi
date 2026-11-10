-- Watches for groups Mochi hands off while Lightroom Classic runs.

local LrTasks = import "LrTasks"

local MochiImport = require "MochiImport"
local MochiState = require "MochiState"

-- Seconds between checks for new requests from Mochi.
local POLL_SECONDS = 2

MochiState.running = true
LrTasks.startAsyncTask(function()
  while MochiState.running do
    MochiImport.openPending(false)
    LrTasks.sleep(POLL_SECONDS)
  end
end)
