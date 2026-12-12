| `americanm_datagrams_dropped_total` | counter | Datagrams (states, voice) to players the server dropped: a player's queue was full, or their connection congested |
# Server metrics and dashboard

The server can show its numbers over HTTP, for a quick look in a browser or for Prometheus and Grafana. It is off unless you turn it on in `server.toml`:

```toml
[metrics]
enabled = true
bind = "127.0.0.1:30122"
```

| Address | What it is |
|---|---|
| `http://127.0.0.1:30122/` | A built-in dashboard: players, tick time, CPU, memory, network, messages, and script time and memory per resource, over the last 5 minutes. The page is self-contained and loads nothing from elsewhere |
| `/metrics` | Prometheus text format |
| `/metrics.json` | The same numbers as JSON |

It is read-only: it takes no commands, and it has no player names, keys or addresses. Anyone who can reach the port can read it, so keep `bind` on 127.0.0.1. If it listens beyond this PC, firewall the port to your own addresses. The server warns when it listens beyond this PC.

The simulation publishes the numbers once a second. The listener only reads the last copy, so a dashboard never slows the server down.

## Metrics

Counters (`_total`) only grow while the server runs. Use `rate()` or `increase()` on them. The console's `perf` and `resmon` keep their own intervals and don't change these.

| Metric | Type | What it is |
|---|---|---|
| `americanm_info{version}` | gauge | Always 1; the label is the server's version |
| `americanm_uptime_seconds` | gauge | Since the server started |
| `americanm_ticks_total` | counter | Simulation ticks run |
| `americanm_tick_seconds_total` | counter | Time spent in ticks: `rate(tick_seconds_total) / rate(ticks_total)` is the average tick time |
| `americanm_tick_max_seconds` | gauge | The slowest tick in the last second. Above `1 / tick_rate`, ticks are late |
| `americanm_tick_rate` | gauge | Ticks per second the server aims for |
| `americanm_inbound_messages_total` | counter | Messages the simulation handled (players, console, RCON) |
| `americanm_network_sent_bytes_total`, `americanm_network_received_bytes_total` | counter | UDP bytes to and from players |
| `americanm_players`, `americanm_max_players` | gauge | |
| `americanm_resources` | gauge | Resources running |
| `americanm_resource_memory_bytes{resource}` | gauge | A resource's Lua and JavaScript memory |
| `americanm_resource_script_seconds_total{resource}` | counter | Time a resource's scripts ran (an export call counts for its caller) |
| `americanm_process_cpu_seconds_total` | counter | The server process's CPU time (Windows and Linux) |
| `americanm_process_memory_bytes` | gauge | Its memory in use: the working set on Windows, the resident set on Linux |

The process metrics are left out on systems where the server can't read them.

## Prometheus

```yaml
scrape_configs:
  - job_name: americanm
    scrape_interval: 5s
    static_configs:
      - targets: ["127.0.0.1:30122"]
```
