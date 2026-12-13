---
ns: ANM
apiset: shared
---

## GET_MODEL_KEY

```lua
-- shared
local key = GetModelKey(name)
```

The key the game uses for a model name. Case does not matter.

This game does not key models by the [GET_HASH_KEY](GET_HASH_KEY.md) hash:
a model's key is the low 64 bits of MurmurHash3_x64_128 (seed 0) of its
lower-case name, and this gives the low 32 bits.

## Parameters

* **name**: A model name, such as `sultan`.

## Return value

The key as a signed 32-bit integer, so it compares equal to `GetEntityModel`.

## Examples

```lua
local car = CreateVehicle("sultan", 0.0, 0.0, 10.0)
print(GetEntityModel(car) == GetModelKey("sultan")) -- true
```
