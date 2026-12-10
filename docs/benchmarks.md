# Benchmarks

The hot paths of the server have [criterion](https://github.com/bheisler/criterion.rs)
benchmarks:

```powershell
cargo bench -p am-protocol   # message codec: tick states, script event arguments
cargo bench -p am-server     # interest grid: one tick for every player
```

| Benchmark | What it measures |
|---|---|
| `states_32_encode` / `_decode` | One tick's states datagram with 32 nearby players |
| `event_args_encode` / `_decode` | A script event's arguments (a number, a string, a table) |
| `grid_tick/spread/N` | Filling the grid with N players spread over 6 km and finding who each one hears about |
| `grid_tick/crowd/N` | The same with N players in a 200 m square: the worst case, everyone sees everyone |

One run on a Ryzen 7 5700X (2026-12-10), for scale; compare runs on the
same machine only:

| Benchmark | Time |
|---|---|
| `states_32_encode` | 0.78 µs |
| `states_32_decode` | 0.87 µs |
| `event_args_encode` | 0.31 µs |
| `event_args_decode` | 0.62 µs |
| `grid_tick/spread/256` | 0.18 ms |
| `grid_tick/spread/1024` | 0.99 ms |
| `grid_tick/crowd/256` | 1.06 ms |

At the default 20 ticks per second a tick has 50 ms.

For a running server, the console's `perf` (tick time, events, network,
memory) and `resmon` (script time and memory per resource) show the live
numbers.
