---
ns: ANM
apiset: client
---

## SET_GAME_DEATH_SCREEN_ENABLED

```lua
-- client
SetGameDeathScreenEnabled(enabled)
```

Turns the game's own death screen on or off for this resource: the big word in the middle of the screen when the player dies. It is off by default, because sessions are a sandbox and a server decides how death looks. It shows while any running resource has turned it on, and goes off again when that resource stops.

The red look the game puts over the picture at death (the picture goes grey, then red) goes with it: while no resource has the death screen on, AmericanM stops those effects for as long as the player is dead.

## Parameters

* **enabled**: `true` to show the game's death screen.

## Examples

```lua
-- This server keeps the game's own death screen.
SetGameDeathScreenEnabled(true)
```
