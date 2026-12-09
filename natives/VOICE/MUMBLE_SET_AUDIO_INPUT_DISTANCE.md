---
ns: VOICE
apiset: client
---

## MUMBLE_SET_AUDIO_INPUT_DISTANCE

```lua
-- client
MumbleSetAudioInputDistance(distance)
```

The same as [NETWORK_SET_TALKER_PROXIMITY](NETWORK_SET_TALKER_PROXIMITY.md).

## Parameters

* **distance**: Metres, 0 or more (at most 500). 0 means no limit of its own: the server's `voice_maxRange` (100 m unless set) applies.
