# Controls

AmericanM reads the keyboard itself and turns keys into the game's pad
buttons, by situation: on foot, driving, flying, as a passenger, and in
menus (pause menu, map). The defaults follow GTA V's PC layout wherever this
game has the same action. The mouse is the translation layer's (larp): it
turns the camera, and its buttons fire and aim.

Change keys in `keybinds.txt` in the AmericanM data folder: one line per
control, `name = Key, Key`. An empty list unbinds a control. The file is
written with every control and its default keys, all commented out; while
nothing in it is uncommented it is rewritten with the current defaults at
each start, so it always lists the keys in use.

Key names: letters, digits, `F1`-`F12`, `Num0`-`Num9`, `Space`, `Enter`,
`Esc`, `Tab`, `Shift`, `Ctrl`, `Alt`, `Backspace`, `CapsLock`, `Up`, `Down`,
`Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`, `Insert`, `Delete`,
`Mouse1`-`Mouse5`.

Scripts use the same names with `SetControlEnabled` and `IsControlPressed`
(see [scripting API](scripting-api.md#controls)).

## Defaults

"Pad" is the game's pad button the key presses. Checked in game: `A` jumps
(and climbs fences), `X` held sprints, d-pad up opens the phone, `L3`
sounds the horn when driving.

### On foot

| Control | Default keys | Pad | GTA V PC |
|---|---|---|---|
| `move_forward` / `move_back` / `move_left` / `move_right` | `W` / `S` / `A` / `D` | left stick | same |
| `sprint` | `Shift` (hold) | X | same |
| `jump` | `Space` | A | same |
| `reload` | `R` | B | same (also melee) |
| `cover` | `Q` | RB | same |
| `crouch` | `Ctrl` | L3 | same (stealth) |
| `interact` | `E` | d-pad right | same (context action) |

### Driving

| Control | Default keys | Pad | GTA V PC |
|---|---|---|---|
| `accelerate` / `brake` | `W` / `S` | RT / LT | same (S also reverses) |
| `steer_left` / `steer_right` | `A` / `D` | left stick | same |
| `handbrake` | `Space` | RB | same |
| `horn` | `E` | L3 | same |
| `lean_forward` / `lean_back` | `Shift` / `Ctrl` | left stick up / down | same (bikes) |
| `vehicle_aim` | none (right mouse, from larp) | LB | right mouse |

### Flying

| Control | Default keys | Pad | GTA V PC |
|---|---|---|---|
| `throttle_up` / `throttle_down` | `W` / `S` | RT / LT | same |
| `yaw_left` / `yaw_right` | `A` / `D` | LB / RB | same |
| `pitch_down` / `pitch_up` | `Num8` / `Num5` | left stick | same |
| `roll_left` / `roll_right` | `Num4` / `Num6` | left stick | same |

### Anywhere in the world (on foot, driving, flying, passenger)

| Control | Default keys | Pad | GTA V PC |
|---|---|---|---|
| `enter_vehicle` | `F` | Y | same (enter and exit) |
| `look_behind` | `C` | R3 | same |
| `weapon_wheel` | `Tab` (not flying) | LB | same |
| `phone` | `Up` (**off by default**) | d-pad up | same |
| `phone_select` | `Enter` (**off by default**) | A | same |
| `phone_back` | `Backspace` (**off by default**) | B | same |
| `dpad_down` | `Down`, `Z` | d-pad down | `Z` expands the radar |
| `dpad_left` | `Left` | d-pad left | |
| `dpad_right` | `Right` | d-pad right | |
| `pause` | `Esc`, `P` | Menu | same |
| `map` | `M` | View | pause menu map tab |
| `push_to_talk` | `N` (also in menus) | none: voice chat | `N` (GTA Online) |
| `voice_range` | `F11` | none: voice range Whisper, Normal, Shouting | `F11` (common voice resources) |

### Menus (pause menu, map)

| Control | Default keys | Pad | GTA V PC |
|---|---|---|---|
| `menu_accept` | `Enter` | A | same |
| `menu_back` | `Backspace`, `Esc` | B | same |
| `menu_up` / `menu_down` / `menu_left` / `menu_right` | arrows, `W` `S` `A` `D` | d-pad | same |
| `menu_tab_left` / `menu_tab_right` | `Q` / `E` | LB / RB | same |
| `menu_option` | `Space` | X | same |

## The phone

A sandbox session has the map and the players; everything else comes from
scripts. The game's own phone is therefore off by default: `Up` does
nothing in the world and the pad's d-pad up is held back too (menus and the
map still get it). A client script brings it back with
`SetGamePhoneEnabled(true)` (or `SetControlEnabled("phone", true)` for the
opening key alone); it goes off again when that resource stops. If any
resource turns a control off, it stays off.


## The mouse

larp keeps the mouse (`LARP_MNK=1`, set by `americanm launch`): it turns the
camera 1:1 and its buttons follow the seat. On foot, as a passenger and
flying: left button fires (RT), right button aims (LT). Driving: left button
is the drive-by attack (RB), right button the drive-by aim (LB). The middle
button is look behind (R3). F6 lets the mouse go and takes it back; `[` and
`]` change its speed. The launcher gives larp an empty bindings file in
bindings-only mode, so larp presses nothing for keys and every key is
AmericanM's.

larp's own keys stay larp's: F10 its settings menu, F9 its performance
panel, F7 and V first and third person, Alt+Enter borderless window.

## Not like GTA V

- Things this game does not have, or that AmericanM cannot press yet, have
  no key: special ability, character switch, the mouse wheel's weapon and
  radio cycling (the wheel goes to larp, which has nothing bound to it).
- `M` opens the map, as the pause menu's map tab does in GTA V (GTA V's `M`
  is GTA Online's interaction menu).
- Headlights (`H`), the radio (`Q` in a car) and the cinematic camera (`R`
  in a car) have no control yet: which pad buttons do them in this game is
  not checked.
- In a car `E` is the horn (as in GTA V), so the context action is on foot
  only.

## Testing without a keyboard

`AMERICANM_KEY_SCRIPT=<file>` plays keys and pad buttons for a run nobody
plays, counted from 3 s after the player is in the world. A step a line:

```text
3 key Space          # hold a key 150 ms; it goes through the bindings
12 key W 3000        # hold W for 3 s
43 pad LS 600        # a pad button as it is (A B X Y MENU VIEW UP DOWN LEFT RIGHT LB RB LS RS)
```

`AMERICANM_INPUT_TRACE=1` logs, ten times a second, the situation, the pad
buttons the game got, the controls held and the player's position to
`logs/client.log`.
