---
ns: VOICE
apiset: client
---

## MUMBLE_SET_VOLUME_OVERRIDE

```lua
-- client
MumbleSetVolumeOverride(player, volume)
```

Sets how loud another player is, instead of the volume from the distance. The player is still only heard while the server relays its voice (near enough, same routing bucket).

## Parameters

* **player**: Another player: its server id (in AmericanM a player index is the server id).
* **volume**: 0 (silent) to 1 (full volume, whatever the distance); a negative number gives the player back to the distance.
