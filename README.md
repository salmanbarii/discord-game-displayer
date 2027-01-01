# Discord Game Displayer

A small Rust tool — command-line and desktop GUI — that lists every game/app Discord can detect,
lets you pick one, and displays it as **Playing <game/app>** on your Discord profile. It starts a
stand-in game process with the game's real executable name, so Discord treats it as actually
running (and play-time Quests count it).

![Discord Game Displayer GUI](screenshot.png)

## Download

Prebuilt archives for Linux (x86_64), Windows (x86_64), and macOS (Apple Silicon and Intel) are
published on the [Releases page](https://github.com/salmanbarii/discord-game-displayer/releases).
Each archive contains both the CLI and GUI binaries, plus this README.

Releases are built and published by GitHub Actions from `v*` tags (see
`.github/workflows/release.yml`).

## Requirements

- The Discord desktop app (official client, including Phoenix) must be running and logged in.
- An internet connection on first run or when refreshing the list (afterwards the games list is
  cached locally).
- Rust 1.95+ to build.
- For the GUI: a desktop with OpenGL and X11 or Wayland (Windows and macOS are supported by the
  same GUI framework, but are untested here).

## Build

```sh
cargo build --release
```

This produces two binaries:

- `target/release/discord-game-displayer` — command-line version
- `target/release/discord-game-displayer-gui` — graphical version

Run the tests with `cargo test`.

## GUI

```sh
./target/release/discord-game-displayer-gui
```

- The first launch fetches the games list from Discord and saves it to a local cache file, so
  later launches load instantly without hitting the network.
- **Refresh** fetches the latest list from Discord and updates the cache.
- Type in the search box to filter all games/apps live by name or alias.
- Click a game to select it, then press **Display as Playing** (or double-click it). The tool
  starts a stand-in game process that Discord detects as the game actually running, so it shows
  as Playing and counts toward play-time Quests in the official client/Phoenix.
- **Stop** clears the status and ends the game process. Closing the window also stops it.
- If Discord lists no executable for a game, it falls back to Rich Presence only (shown in the
  footer); that does not count for Quests.

## CLI

```sh
./target/release/discord-game-displayer                 # interactive search (uses cache)
./target/release/discord-game-displayer minecraft       # start with a search
./target/release/discord-game-displayer --refresh       # fetch the latest list from Discord first
```

```
$ ./target/release/discord-game-displayer minecraft
Loading games/apps...
Loaded 25978 games/apps.
  1) Minecraft
  2) Minecraft Dungeons
  ...
 11) Minecraft: Story Mode Season Two - Episode 1: Hero in Residence
Select 1-11 (Enter = new search, q = quit): 1
Now playing "Minecraft" as a real detected game on Discord (Quests count it).
Discord should pick it up within a few seconds. Press Ctrl+C to stop.
```

- Run without arguments and type part of a name to search; aliases are searched too.
- Pick a number to start displaying it. Press Ctrl+C to stop (the game process ends and Discord
  clears the status when the tool exits).
- If a search has more than 50 matches, only the first 50 are shown; refine the search to narrow
  it down.
- The list is cached on first run; later runs use the cache until you pass `--refresh`.
- `-h` / `--help` prints usage.

## How it works

1. Fetches `https://discord.com/api/v10/applications/detectable` — Discord's own list of
   games/apps it can show as "Playing" — and caches it as compact JSON (`id`, `name`, `aliases`,
   `executables`).
   The cache lives at:
   - Linux: `$XDG_CACHE_HOME/discord-game-displayer/games.json` (or `~/.cache/...`)
   - macOS: `~/Library/Caches/discord-game-displayer/games.json`
   - Windows: `%LOCALAPPDATA%\discord-game-displayer\games.json`

   The cache is reused on every launch until you press **Refresh** / pass `--refresh`, or delete
   the file. If the cache is missing or unreadable, the list is fetched again automatically.
2. Picks a non-launcher executable from the game's `executables` list (for example
   `wwm.exe` for Where Winds Meet), copies the tool's own binary to a per-game folder under the
   data directory (see below) ending in that executable path, and runs it in a hidden
   `--spoof-child` mode.
3. That stand-in process is detected by Discord's native process scanner as the game actually
   running, so the official client/Phoenix shows it as Playing and sends Quest play-time
   heartbeats for it. The process stays alive while the tool is displaying the game and exits
   when you press Stop / Ctrl+C / close the window (or if the tool is killed).
4. For games with no executable listed in Discord's data, it falls back to the old Rich Presence
   `SET_ACTIVITY` over Discord's local IPC socket (`discord-ipc-*`; named pipes on Windows).
   That shows Playing but does not count toward Quests.

Stand-in game binaries live at:
- Linux: `$XDG_DATA_HOME/discord-game-displayer/games` (or `~/.local/share/...`)
- macOS: `~/Library/Application Support/discord-game-displayer/games`
- Windows: `%LOCALAPPDATA%\discord-game-displayer\games`

No Discord token, login, or account credentials are used; no Discord files are modified. Only
the public detectable-apps endpoint, the local IPC socket (fallback only), and your own data
directory are used.

## Known limits

- Game detection only works for entries that have an executable in Discord's list. Games with no
  executable fall back to Rich Presence only, which does not count for Quests.
- Quest progress is tracked by the official Discord client/Phoenix itself while the stand-in game
  process runs; this tool does not talk to the Quests API. Keep the tool (and Discord) running
  while the Quest needs play time. Faking game activity may violate Discord's Terms of Service —
  use at your own risk.
- Relies on Discord's public detectable-apps endpoint and process detection; a Discord/Phoenix
  update could change either.
- Tested on Linux with Discord Phoenix 2.0.102204. Windows support uses the same executable-name
  approach and standard paths but was not tested here; macOS Phoenix only detects regular apps, so
  the plain stand-in file may not be detected there.
