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

The game's own effect at death goes with it: while no resource has the death screen on, AmericanM stops that effect when the player dies, and again when the player comes back. With the death screen on, the game keeps its effect until the player is back.

## Parameters

* **enabled**: `true` to show the game's death screen.

## Examples

```lua
-- This server keeps the game's own death screen.
SetGameDeathScreenEnabled(true)
```
