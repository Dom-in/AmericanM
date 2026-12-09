---
ns: ANM
apiset: server
---

## PERFORM_HTTP_REQUEST

```lua
-- server
PerformHttpRequest(url, cb, method?, data?, headers?)
```

Calls a web service without holding the server. The callback runs on a later tick. Only http and https; 30 s timeout; bodies up to 16 MiB; 32 requests in flight per resource.

## Parameters

* **url**: An http or https URL.
* **cb**: `cb(status, body, headers, errorData)`. A 2xx or 3xx answer gives its body; any other gives nil and the body as `errorData`; no answer gives status 0 and the reason. Header names are lowercase.
* **method**: `"GET"` by default.
* **data**: The request body (text).
* **headers**: A table of request headers.

## Examples

```lua
PerformHttpRequest("https://example.com/api", function(status, body)
    print(status, body)
end, "POST", json.encode({ hello = true }), { ["Content-Type"] = "application/json" })
```
