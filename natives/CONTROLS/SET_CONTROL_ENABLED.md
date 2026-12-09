---
ns: CONTROLS
apiset: client
---

## SET_CONTROL_ENABLED

```lua
-- client
SetControlEnabled(name, enabled)
```

Turns a control off or back on. Off, its keys do nothing and its pad button is held back too. It comes back on when the resource stops.

## Parameters

* **name**: A control name, such as `horn` or `jump` (see `docs/scripting-api.md`, Controls).
* **enabled**: `false` to turn it off.

## Examples

```lua
SetControlEnabled("horn", false)
```
