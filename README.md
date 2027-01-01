# Discord Game Displayer

A small Rust tool — command-line and desktop GUI — that lists every game/app Discord can detect,
lets you pick one, and displays it as **Playing <game/app>** on your Discord profile.

![Discord Game Displayer GUI](screenshot.png)

## Download

Prebuilt archives for Linux (x86_64), Windows (x86_64), and macOS (Apple Silicon and Intel) are
published on the [Releases page](https://github.com/salmanbarii/discord-game-displayer/releases).
Each archive contains both the CLI and GUI binaries, plus this README.

Releases are built and published by GitHub Actions from `v*` tags (see
`.github/workflows/release.yml`).

## Requirements

- The Discord desktop app must be running and logged in.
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
- Click a game to select it, then press **Display as Playing** (or double-click it) to set your
  Discord status.
- **Stop** clears the status. Closing the window also clears it.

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
Now displaying "Minecraft" as Playing on Discord.
Press Ctrl+C to stop.
```

- Run without arguments and type part of a name to search; aliases are searched too.
- Pick a number to start displaying it. Press Ctrl+C to stop (Discord clears the status when the
  tool exits).
- If a search has more than 50 matches, only the first 50 are shown; refine the search to narrow
  it down.
- The list is cached on first run; later runs use the cache until you pass `--refresh`.
- `-h` / `--help` prints usage.

## How it works

1. Fetches `https://discord.com/api/v10/applications/detectable` — Discord's own list of
   games/apps it can show as "Playing" — and caches it as compact JSON (`id`, `name`, `aliases`).
   The cache lives at:
   - Linux: `$XDG_CACHE_HOME/discord-game-displayer/games.json` (or `~/.cache/...`)
   - macOS: `~/Library/Caches/discord-game-displayer/games.json`
   - Windows: `%LOCALAPPDATA%\discord-game-displayer\games.json`

   The cache is reused on every launch until you press **Refresh** / pass `--refresh`, or delete
   the file. If the cache is missing or unreadable, the list is fetched again automatically.
2. Connects to Discord's local IPC socket (`discord-ipc-*`; named pipes on Windows).
3. Sends the RPC handshake using the selected app's ID, then `SET_ACTIVITY` with the app's name.
   Using the app's own ID is what makes Discord label the status with that game's name.

No Discord token, login, or account credentials are used. Only the local IPC socket and the
public detectable-apps endpoint are touched.

## Known limits

- Shows only "Playing <name>"; it does not set rich-presence details, images, or timers.
- Relies on Discord's public detectable-apps endpoint and its local RPC protocol; a Discord
  update could change either.
- Tested on Linux. Windows/macOS support uses the same protocol and standard paths but was not
  tested here.
- This works by connecting with the selected game's public application ID. Discord could restrict
  that at any time; if a status does not appear, pick another game or restart Discord.
