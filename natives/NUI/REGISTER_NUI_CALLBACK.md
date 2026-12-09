---
ns: NUI
apiset: client
---

## REGISTER_NUI_CALLBACK

```lua
-- client
RegisterNUICallback(name, fn)
```

Answers the page's `fetch("https://<resource>/<name>", { method: "POST", body })`. Call `cb(value)` once; the page's promise resolves to `value` as JSON. Calls with no handler resolve to `null`.

## Parameters

* **name**: The callback name.
* **fn**: `fn(data, cb)`: the decoded body, and the reply function.

## Examples

```lua
RegisterNUICallback("close", function(data, cb)
    SetNuiFocus(false, false)
    cb({ ok = true })
end)
```
