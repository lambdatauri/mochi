-- File > Plug-in Extras > Open Groups Sent from Mochi.

local LrTasks = import "LrTasks"

local MochiImport = require "MochiImport"

LrTasks.startAsyncTask(function()
  MochiImport.openPending(true)
end)
