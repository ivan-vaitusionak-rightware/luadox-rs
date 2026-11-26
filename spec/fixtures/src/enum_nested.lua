--- A closed enumeration that also carries a function and a nested table.
--- @enum Mode
Mode = {
    --- The first mode.
    --- @since 1.1
    First = 1,

    --- The second mode.
    --- @deprecated Use First.
    Second = 2,

    --- A nested table, which an enum cannot hold.
    --- @table Mode.Extra
    Extra = {
        --- A value in the nested table.
        Value = 3,
    },
}

--- Converts a mode to its name.
--- @tparam Mode mode The mode.
--- @treturn string The name.
function Mode.name(mode)
end
