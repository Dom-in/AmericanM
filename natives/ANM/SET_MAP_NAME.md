---
ns: ANM
apiset: server
---

## SET_MAP_NAME

```lua
-- server
SetMapName(name)
```

Names the map the server runs, for server lists: the in-game server browser shows it as "Map" when the server is picked. The example `freeroam` resource sets it to the running map resource's `map_name` metadata (or its resource name).

Same rules as [SET_GAME_TYPE](SET_GAME_TYPE.md): one line, trimmed, at most 64 characters, `""` clears it, and it lasts until set again.

## Parameters

* **name**: The map's name, for example `"Sandbox start"`.

## Return value

None.

## Examples

```lua
-- resource.toml of a map: [metadata] map_name = "Docks"
SetMapName(GetResourceMetadata("docks", "map_name", 0))
```
