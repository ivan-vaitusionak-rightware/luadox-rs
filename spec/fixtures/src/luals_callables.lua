--- A class constructed by calling it.
--- @class Widget
Widget = {}

--- Creates a widget.
--- @display Widget
--- @tparam string name The widget's name.
function Widget:initialize(name)
end

--- Moves the widget.
--- @tparam number x The new position.
function Widget:move(x)
end

--- Moves the widget by a vector, an overload of move.
--- @display Widget:move
--- @tparam table v The new position.
function Widget:move_1(v)
end

--- A function whose display is not a callable path.
--- @display Reset everything
function Widget.reset()
end

--- A class constructed by a documented factory return.
--- @class Factory

--- Creates a product.
--- @display Factory
--- @treturn Widget The product.
function Factory.new()
end
