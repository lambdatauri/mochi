--[[
Mochi for Lightroom Classic (ADR 0030). Installed by Mochi into Lightroom's
Modules folder; it opens groups Mochi hands off, by reference, without
copying or moving the original photographs.
]]

return {
  LrSdkVersion = 10.0,
  LrSdkMinimumVersion = 6.0,
  LrToolkitIdentifier = "co.paradas.mochi.lightroom",
  LrPluginName = "Mochi",
  LrInitPlugin = "Init.lua",
  LrShutdownPlugin = "Shutdown.lua",
  LrExportMenuItems = {
    { title = "Open a Mochi Group\226\128\166", file = "OpenGroup.lua" },
    { title = "Open Groups Sent from Mochi", file = "OpenPending.lua" },
  },
  LrLibraryMenuItems = {
    { title = "Open a Mochi Group\226\128\166", file = "OpenGroup.lua" },
    { title = "Open Groups Sent from Mochi", file = "OpenPending.lua" },
  },
  VERSION = { major = 1, minor = 1, revision = 0 },
}
