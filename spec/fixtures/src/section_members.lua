--- @module Tools

--- Constants. An explicit section takes undocumented top-level assignments as members.
--- @section Constants

Tools.LIMIT = 10

--- Builds the table of defaults.
function Tools.defaults()
    Tools.CACHE = {}
    if Tools.LIMIT then
        Tools.FLAG = true
    end
end

do
    Tools.HIDDEN = 1
end

Tools.AFTER = 20
