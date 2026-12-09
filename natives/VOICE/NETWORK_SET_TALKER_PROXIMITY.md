---
ns: VOICE
apiset: client
---

## NETWORK_SET_TALKER_PROXIMITY

```lua
-- client
NetworkSetTalkerProximity(distance)
```

How far this player is heard. Players nearer than this, in the same routing bucket, hear it, quieter the farther they are; beyond it, nothing. The server caps it at its `voice_maxRange`. The default is 15 m. A script switching between whisper, normal and shout ranges calls this with each.

## Parameters

* **distance**: Metres, 0 or more (at most 500). 0 means no limit of its own: the server's `voice_maxRange` (100 m unless set) applies.

## Examples

```lua
-- Whisper, normal and shout, cycled with F11.
local ranges, i = { 3.0, 15.0, 40.0 }, 2
RegisterCommand("voicerange", function()
    i = i % #ranges + 1
    NetworkSetTalkerProximity(ranges[i])
end)
RegisterKeyMapping("voicerange", "Change voice range", "keyboard", "F11")
```
