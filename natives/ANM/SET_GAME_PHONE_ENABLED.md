---
ns: ANM
apiset: client
---

## SET_GAME_PHONE_ENABLED

```lua
-- client
SetGamePhoneEnabled(enabled)
```

Turns the game's own phone on or off for this resource. It is off by default: sessions are a sandbox, and a phone is something a server adds. On, `Up` (or the pad's d-pad up) opens it and `Enter` / `Backspace` select and go back in it. It goes off again when the resource stops, and stays off while any other resource has turned the `phone` control off.

## Parameters

* **enabled**: `true` to let players use the game's phone.

## Examples

```lua
-- This server uses the game's phone.
SetGamePhoneEnabled(true)
```
