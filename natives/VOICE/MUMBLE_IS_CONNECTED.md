---
ns: VOICE
apiset: client
---

## MUMBLE_IS_CONNECTED

```lua
-- client
local on = MumbleIsConnected()
```

Whether voice chat runs for this player: a microphone or speakers opened, and voice is not off (in `voice.txt`, by the server's `voice_enabled`, or by [NETWORK_SET_VOICE_ACTIVE](NETWORK_SET_VOICE_ACTIVE.md)).

## Return value

A boolean.
