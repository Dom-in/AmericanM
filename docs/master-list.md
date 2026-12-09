# Master server list

`americanm-master` keeps the list of public servers. Servers announce
themselves; players' menus fetch the list and ask each server for its
details.

## Running a master

```
americanm-master --bind 0.0.0.0:30110
```

It keeps the list in memory only, so a restart starts empty; servers come
back with their next heartbeat (within 30 s). Open TCP 30110.

## Listing a server

In `server.toml`:

```toml
master = "list.example.org"      # or "host:port"; TCP 30110 by default
```

Every 30 s the server tells the master which port it runs on. The master
lists the address the connection comes from, with that port, but only after
it has asked the server over the game protocol and got an answer. So the
game port must be reachable from the internet (forward UDP 30120 on a home
router). A server that misses heartbeats for 90 s leaves the list.

## Finding servers

- Launcher: `americanm servers public --master list.example.org` lists and
  queries them, and saves the master in `americanm.toml` (`master = ...`).
- In game: with `master` set, the menu's **Internet** tab shows them.

## Protocol

One request per TCP connection, one ASCII line each way:

| Request | Answer |
|---|---|
| `HEARTBEAT <port>` | `OK <seconds until the next one>` or `ERR <reason>` |
| `LIST` | one `ip:port` line per listed server, then the connection closes |

The list holds addresses only. Names, player counts and the rest come from
each server itself, so a listing can't claim anything about a server. TCP
needs a full handshake, so a server can only list the address it really
connects from.

Limits:
- at most 8 servers per IP address and 20,000 in all;
- one heartbeat per server every 10 s;
- request lines of at most 64 bytes, sent within 5 s;
- 256 connections and 32 checks of new servers at a time.
