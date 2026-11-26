--- A class whose version is not markup.
--- @class Stamp
--- @since 2.0 <beta> & "rc"

--- A field with a bare since.
--- @since
Stamp.bare = 1

--- A field whose since repeats; the first version is kept.
--- @since 1.0
--- @since 1.1
Stamp.twice = 2

--- A method that is new.
--- @since 1.5
function Stamp:fresh()
end

--- Rows. A compact section, whose rows carry the since stamp and the deprecated marker.
--- @section Rows
--- @compact

--- A compact field.
--- @since 3.0
Stamp.row = 3

--- A compact method.
--- @since 3.1
--- @deprecated
function Stamp:old()
end
