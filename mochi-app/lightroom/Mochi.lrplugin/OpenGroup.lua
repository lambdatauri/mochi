-- File > Plug-in Extras > Open a Mochi Group.

local LrTasks = import "LrTasks"

local MochiImport = require "MochiImport"

LrTasks.startAsyncTask(function()
  MochiImport.chooseAndOpen()
end)
