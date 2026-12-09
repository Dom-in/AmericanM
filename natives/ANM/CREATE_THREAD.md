---
ns: ANM
aliases: ["Citizen.CreateThread", "Citizen.CreateThreadNow"]
apiset: shared
---

## CREATE_THREAD

```lua
-- shared
CreateThread(fn)
```

Starts `fn` as a thread on the next tick. Inside it, `Wait` pauses without blocking anything else. On the server threads run every server tick; on a client about 100 times a second.

## Parameters

* **fn**: The function to run.

## Examples

```lua
CreateThread(function()
    while true do
        print("still here")
        Wait(60000)
    end
end)
```
