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
`perf` also shows the slowest time of each part of a tick: joins, scripts,
world, entities and players.

When a tick takes longer than its time, the server logs a warning with the
time of each part, slowest first. It logs at most one every 10 seconds and
says how many slow ticks it did not log:

```
WARN tick took 58.5 ms of 50.0: scripts 58.5 ms, entities 0.0 ms, joins 0.0 ms, world 0.0 ms, players 0.0 ms (86 more slow ticks not logged since the last)
```

If `scripts` is the slow part, `resmon` shows which resource it is.

## Load test

`americanm load` joins many bots to a server. They stand in one place,
each walking its own 2 m circle within `--spread` metres (30 by default),
and each sends 20 states a second. It prints what the bots received and,
with `--metrics`, the server's numbers for the same time. The bad-network
options are the bot's: `--delay`, `--jitter`, `--loss`, `--reorder`,
`--seed`. Run it against your own server only.

```
americanm-server --dir .\loadtest      # max_players = 256, [metrics] enabled = true
americanm load 127.0.0.1:30120 --bots 128 --around 0,0,10 --secs 20 --metrics 127.0.0.1:30122
```

Results on one PC (release build, server and bots on loopback, 20 ticks a
second, 20 s, 2026-12-12). "Bad network" is `--delay 80 --jitter 30
--loss 3 --reorder 2`. "Missed" counts states a bot never received from
another player: sequence numbers skipped between the ones it did receive.

| Bots | Network | Tick avg | Tick max | Out per player | In per player | Missed | Dropped by server | Server CPU |
|---|---|---|---|---|---|---|---|---|
| 64 | clean | 0.55 ms | 0.62 ms | 49 KiB/s | 2.1 KiB/s | 0.0% | 0 | 9% of a core |
| 64 | bad | 0.56 ms | 0.77 ms | 57 KiB/s | 2.0 KiB/s | 5.8% | 0 | 8% |
| 128 | clean | 1.79 ms | 2.01 ms | 101 KiB/s | 2.1 KiB/s | 0.0% | 0 | 19% |
| 128 | bad | 1.91 ms | 3.53 ms | 113 KiB/s | 2.1 KiB/s | 5.8% | 0 | 20% |

The tick has 50 ms, so 128 players in one place use under 4% of it. What
limits a crowd is bandwidth. Everyone sees everyone (up to 128), so the
traffic out grows with the square of the players. Spread over the map,
each player gets only the players within `stream_radius`.

Protocol 16 and the slower rates for far players (same test, 30 s,
clean network). "Spread" is `--spread`: 30 m puts everyone within 100 m
of each other, 400 m spreads them over the stream radius.

| Bots | Spread | Tick avg | Out per player | Before | Server CPU |
|---|---|---|---|---|---|
| 64 | 30 m | 0.55 ms | 31 KiB/s | 49 KiB/s | 8% of a core |
| 128 | 30 m | 1.87 ms | 64 KiB/s | 101 KiB/s | 21% |
| 64 | 400 m | 0.46 ms | 7.7 KiB/s | | 7% |
| 128 | 400 m | 1.39 ms | 15 KiB/s | | 13% |

- Smaller states cut a crowd's traffic by about 37%. 128 players in one place
  now take about 8 MiB/s (64 Mbit/s) from the server, 0.5 Mbit/s each.
- Spread out, players more than 100 m apart come at 10 or 5 states a second.
  So "missed" reads about 63% there: those states are skipped on purpose,
  not lost.

What the test found and fixed:

- **States lost between ticks.** The server forwarded only each player's
  newest state per tick, so when two states came within one tick, the first
  never reached anyone. That was 5% on a clean network and 24% with the
  jitter above. Now every state that came since the last tick is forwarded,
  oldest first (at most 4 per player). Missed states fell to 0% and 5.8%,
  which is the loss and reordering asked for. It costs 2 to 15% more bytes.
- **Warnings when many players leave at once.** Sending to a player whose
  connection had just ended counted as a full queue: 5,000 "outbound queue
  full" warnings when 128 bots left together. Now only a really full queue
  warns.
- **Dropped datagrams are counted:** `americanm_datagrams_dropped_total` in
  the [metrics](metrics.md).
