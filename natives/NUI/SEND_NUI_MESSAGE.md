---
ns: NUI
apiset: client
---

## SEND_NUI_MESSAGE

```lua
-- client
SendNUIMessage(message)
```

Sends a table to the resource's `ui_page` as JSON; the page gets it as a `message` event (`event.data`).

## Parameters

* **message**: A table.

## Examples

```lua
SendNUIMessage({ speed = GetPlayerSpeed() * 3.6 })
```
