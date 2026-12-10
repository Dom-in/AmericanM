# Voice chat

Proximity voice, as players know it from FiveM servers: hold a key to talk,
players near you hear you, quieter the farther they are.

## For players

- **Push-to-talk: N.** Hold it to talk. Change it in `keybinds.txt`
  (`push_to_talk = CapsLock`, for example). It does nothing while a page has
  the keyboard (chat, console).
- **Range: F11** steps through Whisper (5 m), Normal (15 m) and Shouting
  (30 m). Change the key with `voice_range` in `keybinds.txt`. A script can
  set another range (`NetworkSetTalkerProximity`).
- Bottom right, small text shows the range (`Voice: Normal`); it lights up
  while your voice goes out. The names of other players talking show above
  it.
- `voice.txt` in the AmericanM folder (`key = value` lines, `#` comments):

  | Setting | Default | |
  |---|---|---|
  | `enabled` | `true` | `false`: no microphone, nobody heard |
  | `open_mic` | `false` | `true`: send whenever the microphone hears speech, without the key |
  | `open_mic_level` | `0.01` | How loud (RMS, 0-1) sound must be to open the open mic |
  | `volume` | `1.0` | Other players' volume, 0-2 |
  | `mic_volume` | `1.0` | Your microphone's level, 0-4 |

- The system's default microphone and speakers are used (Windows sound
  settings).
- Microphone check on one PC: start with `AMERICANM_VOICE_LOOPBACK=1` and
  you hear yourself as others would, through the codec, when you hold N.

## Privacy

- Nothing is sent unless push-to-talk is held, or open mic is switched on
  in `voice.txt` (then only while the gate hears speech).
- The microphone stream stays open during a session (so the first word is
  not cut off), but samples not sent are thrown away at once.
- The `Voice:` text in the bottom right lights up whenever your voice goes
  out.
- Nothing is recorded: no voice is written to disk, on the client or the
  server. The server only forwards frames; it does not decode them.

## How it works

- **Capture**: the default microphone (WASAPI shared mode, through `cpal`)
  is mixed down to mono, resampled to 48 kHz and cut into 20 ms frames.
- **Codec**: Opus (VoIP mode, ~24 kb/s, about 60 bytes a frame), a pure Rust
  implementation (`opus-rs`): no C toolchain or system library to build.
- **Transport**: each frame is one QUIC datagram on the game connection
  (`ClientDatagram::Voice`), with a sequence number and the talker's range.
  Datagrams are unreliable on purpose: a late voice frame is useless, a lost
  one is concealed by the decoder.
- **Relay**: the server sends a frame on (`ServerDatagram::Voice`) to every
  player within the talker's range (capped by `voice_maxRange`) in the same
  routing bucket, by the positions it holds. A talker with no position yet
  is not relayed. Voice has its own rate limit (60 frames a second), apart
  from position updates.
- **Playback**: each talker gets a jitter buffer (60 ms before a talk spurt
  starts, frames reordered, duplicates and late ones dropped, losses
  concealed, a gentle fade when the talker stops) and its own decoder.
  Every 20 ms, paced by the speakers, one frame of each is mixed at a
  volume from the distance between the two players (full up close, nothing
  at the range's edge), or what a script set; a soft limiter keeps the sum
  in range.
- **Talking state**: a player is "talking" while its frames arrive (300 ms
  hold); this player while it transmits (`NetworkIsPlayerTalking`).

## For servers

| ConVar | Default | |
|---|---|---|
| `voice_enabled` | `true` | `false` turns voice off. Use `setr` so clients also stop sending and show voice as off |
| `voice_maxRange` | `100` | The farthest anyone is heard, in metres (at most 500), whatever a client script asks |

Scripts set ranges (`NetworkSetTalkerProximity`), read who is talking
(`NetworkIsPlayerTalking`) and set per-player volumes; see
[scripting-api.md](scripting-api.md#voice-chat).

## Later: radio and calls

Frames carry a target (`VoiceTarget`). Today the only target is
`Proximity { range }`; radio channels and phone calls become further
targets (a channel the server's scripts put players in, heard at full
volume without distance), relayed by the same path. Peers that do not know a
new target drop those frames instead of misreading them.

## Not yet

- Choosing a microphone or speakers other than the system default.
- 3D panning (left/right by direction); volume follows distance only.
- Server-side muting of a player by scripts.
