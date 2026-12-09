# Game language and the sandbox profile (issue #8)

## Where a session's profile lives

`americanm launch` (without `--single-player`) gives larp its own data
folder, `<AmericanM data>\layer-data\<layer>\sandbox` (`LARP_DATA_DIR`,
forced so the player's own saves are never used). The folder is kept
between launches; the launcher never empties or overwrites it. Inside,
under the title id, are larp's `settings.ini` and the title's own
profile and saves, written by the game itself.

## Why `LARP_LANGUAGE` does not change the game's language

`LARP_LANGUAGE` (and `language` in larp's `settings.ini`) is the language
of larp's own menu (F10), overlay and advisor. It never reaches the game.

The game picks its text language itself (build b99f876b, read with
`crates/am-memscan/examples` `calls`, `disasm`, `refs` and `dump`):

1. Early at start it asks Windows for the user's locale
   (`GetUserDefaultLocaleName`; larp binds that import to the host's
   function) and maps it to one of its languages: the *system language*.
   That is Windows' **regional format** (Settings > Time & language >
   Region), not the Windows display language. With Polish regional
   settings the game is in Polish, whatever larp's language is.
2. Its settings block (the one its settings menu edits and its profile
   stores) has a language field: 0 means "follow the system language";
   anything else is a language id, the joaat hash of the language code
   (`en` = `0x08659ed8`, `pl` = `0x0ffe1db5`). When the profile is loaded,
   and on every settings change, the game applies that field with its own
   "set language" function, which accepts only languages its text system
   has, then asks for the text to be reloaded.

## `--language`

```powershell
americanm launch --connect 127.0.0.1:30120 --language en   # saved for later launches
americanm config language de                               # same, without launching
americanm config language system                           # back to the regional format
americanm config language --clear                          # leave the game's setting alone
```

The launcher passes the choice to the in-game client as
`AMERICANM_LANGUAGE`. Once the world is in (the loading screen ended and
the world had a few seconds to settle) the client puts the language into
the game's language setting and does what the game does on a settings
change: "set language", then the text reload. Doing it earlier, while the
world session was still starting, stopped the game on the loading screen
for good (first version, #67); `AMERICANM_LANGUAGE_AT=boot` still does
that, for testing only. A code the game does not have is left out (the log
says so) and the setting stays as it was. `client.log` shows the game's
values once (`language: game setting ..., in use ..., system ...`) and
each change it made.

This works only with the boot screens off (the default), where the client
runs on the game's main thread during boot.

## The first-run screens

Since the boot screens are skipped (`docs/m2-sandbox-start.md`), a fresh
profile goes straight to the world: no account prompt and no legal notices
are shown, and nothing about them is answered or changed by AmericanM. With
`AMERICANM_BOOT_SCREENS=1` the game's own flow runs as on a console; see
the test below for whether a kept profile shows it again.
