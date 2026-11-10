--[[
The dialog for File > Plug-in Extras > Open a Mochi Group: one checkbox per
group in the list Mochi keeps (ADR 0030).
]]

local LrBinding = import "LrBinding"
local LrDialogs = import "LrDialogs"
local LrFunctionContext = import "LrFunctionContext"
local LrView = import "LrView"

local M = {}

local function count(photos)
  if #photos == 1 then
    return "1 photo"
  end
  return tostring(#photos) .. " photos"
end

--[[
Shows the groups and returns the ones the user ticked, in list order, or
nil when the dialog was canceled.
]]
function M.choose(groups)
  local chosen
  LrFunctionContext.callWithContext("Open a Mochi Group", function(context)
    local properties = LrBinding.makePropertyTable(context)
    local f = LrView.osFactory()
    local boxes = { spacing = f:control_spacing() }
    for index, group in ipairs(groups) do
      local key = "group" .. index
      properties[key] = false
      boxes[#boxes + 1] = f:checkbox({
        title = string.format("%s \226\128\148 %s", group.groupName, count(group.photos)),
        value = LrView.bind(key),
      })
    end
    local contents = f:column({
      bind_to_object = properties,
      spacing = f:control_spacing(),
      f:static_text({
        title = "Each group opens as a collection in the Mochi collection set. Photos are "
          .. "added where they are; nothing is copied or moved.",
        width_in_chars = 50,
        height_in_lines = 2,
      }),
      f:scrolled_view({
        width = 460,
        height = math.min(360, 28 * #groups + 16),
        horizontal_scroller = false,
        f:column(boxes),
      }),
    })
    local action = LrDialogs.presentModalDialog({
      title = "Open a Mochi Group",
      contents = contents,
      actionVerb = "Open",
    })
    if action ~= "ok" then
      return
    end
    chosen = {}
    for index, group in ipairs(groups) do
      if properties["group" .. index] then
        chosen[#chosen + 1] = group
      end
    end
  end)
  return chosen
end

return M
