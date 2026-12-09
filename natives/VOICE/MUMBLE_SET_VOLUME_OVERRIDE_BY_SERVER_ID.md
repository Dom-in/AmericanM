---
ns: VOICE
apiset: client
---

## MUMBLE_SET_VOLUME_OVERRIDE_BY_SERVER_ID

```lua
-- client
MumbleSetVolumeOverrideByServerId(serverId, volume)
```

The same as [MUMBLE_SET_VOLUME_OVERRIDE](MUMBLE_SET_VOLUME_OVERRIDE.md), by server id.

## Parameters

* **player**: Another player: its server id (in AmericanM a player index is the server id).
* **volume**: 0 (silent) to 1 (full volume, whatever the distance); a negative number gives the player back to the distance.
