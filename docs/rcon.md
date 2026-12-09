# Remote console (RCON)

Run server console commands from another PC and get their output back.
It is off unless you set a password.

## server.toml

```toml
[rcon]
password = "a-long-random-password"   # 16-256 characters; off when missing or empty
bind = "127.0.0.1:30121"              # TCP; the default only accepts this PC
```

The server log says `rcon listening` with the address when it is on.

## Use

```powershell
$env:AMERICANM_RCON_PASSWORD = "a-long-random-password"
americanm rcon 127.0.0.1 status                  # port 30121 by default
americanm rcon my.server.example:30121 kick 3 "too fast"
americanm rcon 127.0.0.1 restart chat
```

The command is any console line (`help` lists them; resource commands
work too, with console rights). Output lines are printed; the exit code is
non-zero if the server refused the request. Words with spaces are sent in
quotes, so they stay one argument.

The password is read only from `AMERICANM_RCON_PASSWORD`, never from the
command line, so it does not end up in shell history or process lists.

## Audit log

Every request is appended to `rcon-audit.log` in the server folder:

```
2026-12-09 08:27:08Z 127.0.0.1:56385 ok "status"
2026-12-09 08:27:09Z 127.0.0.1:56387 denied "status"
2026-12-09 08:27:20Z 127.0.0.1:56390 locked ""
```

Time (UTC), source address, result (`ok`, `denied`, `locked`,
`bad-request`) and the command, quoted and escaped so it cannot fake a
line. A `locked` line is written once, when an address gets locked out.
The password is never logged.

## Security

- **Off by default.** No password, no listener.
- **The password never crosses the network.** The server sends a random
  nonce; the client sends a BLAKE3 keyed hash of the nonce and the command,
  keyed with a key derived from the password. A captured request cannot be
  replayed (new nonce per connection) or changed into another command.
  Tags are compared in constant time.
- **Lockout.** 5 wrong passwords from one IP address within 15 minutes lock
  that address out for the rest of the 15 minutes, right password or not.
  Each wrong password is also answered half a second late.
- **Limits.** One command per connection, at most 1024 bytes, one line;
  10 seconds to send it; at most 4 connections at once; replies are cut
  at 256 KiB.
- **Not encrypted.** Commands and their output travel in plain text, and
  someone who records a request could try to guess a weak password
  offline. So: use a long random password (16 characters minimum), keep
  `bind` on `127.0.0.1` and reach it through SSH or a VPN, or allow the port
  only from your own addresses in the firewall. The server warns at start
  when RCON listens beyond this PC.

## Wire format

For other clients: TCP, one command per connection.

1. Server: `AMRCON1\n` (8 bytes), then a 32-byte random nonce.
2. Client: command length (u16, big-endian), 32-byte tag, command (UTF-8).
   `tag = BLAKE3-keyed(key, nonce || command)` with
   `key = BLAKE3-derive-key("AmericanM rcon v1 password", password)`.
3. Server: status byte (0 ok, 1 denied, 2 locked, 3 bad request,
   4 failed), text length (u32, big-endian), text: output lines joined by
   `\n`. Then it closes.

Code: `crates/am-net/src/rcon.rs` (format and client),
`apps/am-server/src/rcon.rs` (listener). Output is copied from the log
lines the command writes on the simulation thread
(`apps/am-server/src/capture.rs`); the local console log is unchanged.
