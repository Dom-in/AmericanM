---
ns: ANM
apiset: shared
---

## REGISTER_COMMAND

```lua
-- shared
RegisterCommand(name, fn, restricted?)
```

Adds a command. On the server it runs from the server console and from players' chat or F8 lines; on a client it is an F8 console command (lines no client resource handles go to the server).

## Parameters

* **name**: The command, without a slash.
* **fn**: `fn(source, args, raw)`: the player (0 for the console), the words after the name, and the whole line.
* **restricted**: Server only: players need the permission `command.<name>`.

## Examples

```lua
RegisterCommand("hello", function(source, args)
    print("hello " .. (args[1] or "world"))
end)
```
