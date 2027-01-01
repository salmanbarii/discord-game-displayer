use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
#[cfg(unix)]
use std::time::Duration;

pub const DETECTABLE_URL: &str = "https://discord.com/api/v10/applications/detectable";
const SPOOF_CHILD_ARG: &str = "--spoof-child";

pub type BoxError = Box<dyn Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Executable {
    pub name: String,
    pub is_launcher: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub executables: Vec<Executable>,
}

impl Game {
    /// `query_lowercase` must already be lowercase.
    pub fn matches(&self, query_lowercase: &str) -> bool {
        self.name.to_lowercase().contains(query_lowercase)
            || self
                .aliases
                .iter()
                .any(|a| a.to_lowercase().contains(query_lowercase))
    }

    fn executable_name(&self) -> Option<&str> {
        self.executables
            .iter()
            .find(|e| {
                !e.is_launcher
                    && !e.name.starts_with('>')
                    && safe_relative_path(&e.name).is_some()
            })
            .map(|e| e.name.as_str())
    }
}

/// Returns true when this process was started as the hidden stand-in game process.
pub fn run_spoof_child() -> bool {
    if std::env::args().nth(1).as_deref() != Some(SPOOF_CHILD_ARG) {
        return false;
    }
    // Exits when the parent closes stdin, including when the parent is killed.
    let mut buf = [0u8; 64];
    let mut stdin = io::stdin().lock();
    while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
    true
}

pub fn fetch_games() -> Result<Vec<Game>, BoxError> {
    let mut body = String::new();
    ureq::get(DETECTABLE_URL)
        .set(
            "User-Agent",
            concat!("discord-game-displayer/", env!("CARGO_PKG_VERSION")),
        )
        .call()?
        .into_reader()
        .read_to_string(&mut body)?;
    parse_games(&body)
}

/// Loads the games/apps list from the local cache. On first use, or when `refresh` is true,
/// fetches a fresh list from Discord and saves it to the cache.
pub fn load_games(refresh: bool) -> Result<Vec<Game>, BoxError> {
    let Some(path) = cache_path() else {
        return fetch_games();
    };
    if !refresh {
        if let Some(games) = read_cache(&path) {
            return Ok(games);
        }
    }
    let games = fetch_games()?;
    // Saving the cache is best effort: a read-only home dir should not break displaying games.
    let _ = write_cache(&path, &games);
    Ok(games)
}

fn cache_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library").join("Caches"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")));
    base.filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("discord-game-displayer").join("games.json"))
}

fn read_cache(path: &Path) -> Option<Vec<Game>> {
    let body = fs::read_to_string(path).ok()?;
    // Caches from before executables were stored cannot launch a detected game process.
    if !body.contains("\"executables\"") {
        return None;
    }
    let games = parse_games(&body).ok()?;
    (!games.is_empty()).then_some(games)
}

fn write_cache(path: &Path, games: &[Game]) -> io::Result<()> {
    let entries: Vec<Value> = games
        .iter()
        .map(|g| {
            let executables: Vec<Value> = g
                .executables
                .iter()
                .map(|e| json!({"name": e.name, "is_launcher": e.is_launcher}))
                .collect();
            json!({
                "id": g.id,
                "name": g.name,
                "aliases": g.aliases,
                "executables": executables,
            })
        })
        .collect();
    let data = serde_json::to_vec(&entries).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

pub fn parse_games(body: &str) -> Result<Vec<Game>, BoxError> {
    let value: Value = serde_json::from_str(body)?;
    let apps = value
        .as_array()
        .ok_or("unexpected response from Discord's detectable-apps endpoint")?;
    let mut games = Vec::with_capacity(apps.len());
    for app in apps {
        let (Some(id), Some(name)) = (app["id"].as_str(), app["name"].as_str()) else {
            continue;
        };
        let aliases = app["aliases"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let executables = app["executables"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|e| {
                        let name = e["name"].as_str()?;
                        Some(Executable {
                            name: name.to_owned(),
                            is_launcher: e["is_launcher"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        games.push(Game {
            id: id.to_owned(),
            name: name.to_owned(),
            aliases,
            executables,
        });
    }
    games.sort_by_cached_key(|g| g.name.to_lowercase());
    Ok(games)
}

pub trait Stream: Read + Write {}
impl<T: Read + Write + ?Sized> Stream for T {}

/// A live displayed game. Either a stand-in game process that Discord detects for real,
/// or a Rich Presence fallback for entries with no executable.
pub struct Discord {
    stream: Option<Box<dyn Stream>>,
    child: Option<Child>,
    child_stdin: Option<ChildStdin>,
    real: bool,
}

impl Discord {
    /// Starts a stand-in game process named like the game's executable so the Discord client
    /// detects it as actually playing (which also counts toward Quests). Falls back to Rich
    /// Presence when Discord lists no executable for the game.
    pub fn start(game: &Game) -> Result<Self, BoxError> {
        if let Some(name) = game.executable_name() {
            return spawn_spoof(game, name);
        }
        let mut stream = connect_ipc()?;
        send_activity(&mut *stream, game)?;
        Ok(Self {
            stream: Some(stream),
            child: None,
            child_stdin: None,
            real: false,
        })
    }

    pub fn is_real(&self) -> bool {
        self.real
    }

    /// Blocks while the displayed game stays active, answering Discord's pings.
    pub fn hold(&mut self) -> Result<(), BoxError> {
        if let Some(child) = self.child.as_mut() {
            let status = child.wait()?;
            println!("Game process ended ({status}); activity cleared.");
            return Ok(());
        }
        if let Some(stream) = self.stream.as_mut() {
            return hold_activity(&mut **stream);
        }
        Ok(())
    }
}

impl Drop for Discord {
    fn drop(&mut self) {
        // Closing stdin also tells the stand-in to exit if it outlives its parent.
        self.child_stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn safe_relative_path(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(':')
            || part.contains('\0')
        {
            return None;
        }
        path.push(part);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

fn spoof_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library").join("Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local").join("share"))
        });
    base.filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("discord-game-displayer").join("games"))
}

fn spawn_spoof(game: &Game, name: &str) -> Result<Discord, BoxError> {
    let rel = safe_relative_path(name).ok_or("game has an unsafe executable path")?;
    let dir = spoof_dir().ok_or("could not find a data directory for the game process")?;
    let dest = dir.join(&game.id).join(rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let source = std::env::current_exe()?;
    let same_size = fs::metadata(&dest)
        .ok()
        .zip(fs::metadata(&source).ok())
        .is_some_and(|(dest, source)| dest.len() == source.len());
    if !same_size {
        fs::copy(&source, &dest)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
    }

    let mut child = Command::new(&dest)
        .arg(SPOOF_CHILD_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start game process {}: {e}", dest.display()))?;
    let child_stdin = child.stdin.take();
    Ok(Discord {
        stream: None,
        child: Some(child),
        child_stdin,
        real: true,
    })
}

#[cfg(unix)]
fn connect_ipc() -> Result<Box<dyn Stream>, BoxError> {
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    let mut dirs = Vec::new();
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Some(dir) = std::env::var_os(var).filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(dir));
        }
    }
    dirs.push(PathBuf::from("/tmp"));
    // Flatpak and Snap builds of Discord keep the socket in their own runtime dir.
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        for sub in [
            "app/com.discordapp.Discord",
            "app/com.discordapp.DiscordCanary",
            "snap.discord",
            "snap.discord-canary",
        ] {
            dirs.push(PathBuf::from(&runtime).join(sub));
        }
    }

    for dir in dirs {
        for i in 0..10 {
            if let Ok(stream) = UnixStream::connect(dir.join(format!("discord-ipc-{i}"))) {
                stream.set_read_timeout(Some(Duration::from_secs(15)))?;
                return Ok(Box::new(stream));
            }
        }
    }
    Err("could not find Discord's IPC socket; is the Discord desktop app running?".into())
}

#[cfg(windows)]
fn connect_ipc() -> Result<Box<dyn Stream>, BoxError> {
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        if let Ok(pipe) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            return Ok(Box::new(pipe));
        }
    }
    Err("could not find Discord's IPC pipe; is the Discord desktop app running?".into())
}

fn send_activity<S: Read + Write + ?Sized>(stream: &mut S, game: &Game) -> Result<(), BoxError> {
    write_frame(stream, 0, &json!({"v": 1, "client_id": game.id}))?;

    let (op, msg) = read_frame(stream)?;
    if op == 2 {
        return Err(format!("Discord rejected the connection: {}", close_reason(&msg)).into());
    }
    if msg["evt"] != "READY" {
        return Err(format!("unexpected handshake reply from Discord: {msg}").into());
    }

    // Using the game's own application id makes Discord label the activity with the game's name.
    let nonce = format!("set-activity-{}", std::process::id());
    write_frame(
        stream,
        1,
        &json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": {"name": game.name, "type": 0},
            },
            "nonce": nonce,
        }),
    )?;

    loop {
        let (op, msg) = read_frame(stream)?;
        if op == 2 {
            return Err(format!("Discord closed the connection: {}", close_reason(&msg)).into());
        }
        if op == 3 {
            write_frame(stream, 4, &msg)?;
            continue;
        }
        if msg["nonce"].as_str() == Some(nonce.as_str()) {
            if msg["evt"] == "ERROR" {
                let reason = msg["data"]["message"].as_str().unwrap_or("unknown error");
                return Err(format!("Discord rejected the activity: {reason}").into());
            }
            return Ok(());
        }
    }
}

fn hold_activity<S: Read + Write + ?Sized>(stream: &mut S) -> Result<(), BoxError> {
    loop {
        match read_frame(stream) {
            Ok((3, payload)) => write_frame(stream, 4, &payload)?,
            Ok((2, payload)) => {
                println!("Discord closed the connection: {}", close_reason(&payload));
                return Ok(());
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                println!("Discord disconnected; activity cleared.");
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn close_reason(msg: &Value) -> String {
    match (msg["code"].as_i64(), msg["message"].as_str()) {
        (Some(code), Some(message)) => format!("{message} (code {code})"),
        (None, Some(message)) => message.to_owned(),
        (Some(code), None) => format!("code {code}"),
        _ => msg.to_string(),
    }
}

fn write_frame<W: Write + ?Sized>(w: &mut W, op: u32, payload: &Value) -> io::Result<()> {
    let data = serde_json::to_vec(payload).map_err(io::Error::other)?;
    let len = u32::try_from(data.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "payload too large"))?;
    w.write_all(&op.to_le_bytes())?;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(&data)?;
    w.flush()
}

fn read_frame<R: Read + ?Sized>(r: &mut R) -> io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header)?;
    let op = u32::from_le_bytes(header[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if len > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Discord sent an oversized frame",
        ));
    }
    let mut data = vec![0u8; len];
    r.read_exact(&mut data)?;
    let payload = serde_json::from_slice(&data).map_err(io::Error::other)?;
    Ok((op, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn game(id: &str, name: &str) -> Game {
        Game {
            id: id.into(),
            name: name.into(),
            aliases: vec![],
            executables: vec![],
        }
    }

    #[test]
    fn frame_round_trip() {
        let payload = json!({"cmd": "SET_ACTIVITY", "text": "héllo"});
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, &payload).unwrap();
        assert_eq!(&buf[..4], &1u32.to_le_bytes());
        assert_eq!(&buf[4..8], &((buf.len() - 8) as u32).to_le_bytes());
        let (op, decoded) = read_frame(&mut Cursor::new(buf)).unwrap();
        assert_eq!(op, 1);
        assert_eq!(decoded, payload.clone());
        // Truncated frames are errors, not panics.
        let mut cut = payload.to_string().into_bytes();
        cut.truncate(5);
        assert!(read_frame(&mut Cursor::new(cut)).is_err());
    }

    #[test]
    fn parse_sorts_and_filters() {
        let body = r#"[
            {"id":"2","name":"Zelda","aliases":["The Legend of Zelda"],"executables":[{"name":"zelda.exe","is_launcher":false}]},
            {"id":"1","name":"Minecraft","aliases":["Minecraft Launcher"]},
            {"name":"Missing Id"},
            {"id":"3"}
        ]"#;
        let games = parse_games(body).unwrap();
        let names: Vec<&str> = games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Minecraft", "Zelda"]);
        let minecraft = games.iter().find(|g| g.id == "1").unwrap();
        let zelda = games.iter().find(|g| g.id == "2").unwrap();
        assert_eq!(
            zelda.executables,
            [Executable {
                name: "zelda.exe".into(),
                is_launcher: false
            }]
        );
        assert_eq!(zelda.executable_name(), Some("zelda.exe"));
        assert_eq!(minecraft.executable_name(), None);
        assert!(minecraft.matches("mine"));
        assert!(minecraft.matches("launcher"));
        assert!(zelda.matches("legend"));
        assert!(!minecraft.matches("zelda"));
        assert!(parse_games("null").is_err());
    }

    #[test]
    fn executable_choice_skips_launchers_and_unsafe_paths() {
        let mut g = game("1", "Test");
        g.executables = vec![
            Executable {
                name: ">java".into(),
                is_launcher: false,
            },
            Executable {
                name: "launcher.exe".into(),
                is_launcher: true,
            },
            Executable {
                name: "../evil.exe".into(),
                is_launcher: false,
            },
            Executable {
                name: "sub/test.exe".into(),
                is_launcher: false,
            },
        ];
        assert_eq!(g.executable_name(), Some("sub/test.exe"));
        assert_eq!(
            safe_relative_path("sub/test.exe"),
            Some(PathBuf::from("sub").join("test.exe"))
        );
        assert!(safe_relative_path("").is_none());
        assert!(safe_relative_path("/abs.exe").is_none());
        assert!(safe_relative_path("a/../b.exe").is_none());
        assert!(safe_relative_path("C:test.exe").is_none());
    }

    #[test]
    fn cache_round_trip_replace_and_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "discord-game-displayer-test-{}",
            std::process::id()
        ));
        let path = dir.join("games.json");
        fs::remove_dir_all(&dir).ok();

        assert!(read_cache(&path).is_none());

        let zelda = Game {
            id: "2".into(),
            name: "Zelda".into(),
            aliases: vec!["Link".into()],
            executables: vec![Executable {
                name: "zelda.exe".into(),
                is_launcher: false,
            }],
        };
        let games = vec![zelda, game("1", "Minecraft")];
        write_cache(&path, &games).unwrap();
        assert_eq!(
            read_cache(&path).unwrap(),
            vec![game("1", "Minecraft"), games[0].clone()]
        );

        let updated = vec![game("3", "Hades")];
        write_cache(&path, &updated).unwrap();
        assert_eq!(read_cache(&path).unwrap(), updated);

        // Old caches without executables are refetched.
        fs::write(&path, r#"[{"id":"1","name":"Minecraft","aliases":[]}]"#).unwrap();
        assert!(read_cache(&path).is_none());
        fs::write(&path, "not json").unwrap();
        assert!(read_cache(&path).is_none());
        fs::write(&path, "[]").unwrap();
        assert!(read_cache(&path).is_none());

        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn handshake_and_set_activity_over_stream() {
        use std::os::unix::net::UnixStream;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let (op, handshake) = read_frame(&mut server).unwrap();
            assert_eq!(op, 0);
            assert_eq!(handshake["v"], 1);
            assert_eq!(handshake["client_id"], "12345");
            let ready = json!({"cmd": "DISPATCH", "evt": "READY", "data": {}});
            write_frame(&mut server, 1, &ready).unwrap();

            let (op, req) = read_frame(&mut server).unwrap();
            assert_eq!(op, 1);
            assert_eq!(req["cmd"], "SET_ACTIVITY");
            assert_eq!(req["args"]["pid"], std::process::id());
            assert_eq!(req["args"]["activity"]["name"], "Test Game");
            assert_eq!(req["args"]["activity"]["type"], 0);
            let reply = json!({
                "cmd": "SET_ACTIVITY", "data": {}, "evt": null, "nonce": req["nonce"]
            });
            write_frame(&mut server, 1, &reply).unwrap();
        });
        send_activity(&mut client, &game("12345", "Test Game")).unwrap();
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejected_handshake_is_an_error() {
        use std::os::unix::net::UnixStream;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            read_frame(&mut server).unwrap();
            let close = json!({"code": 4000, "message": "Invalid Client ID"});
            write_frame(&mut server, 2, &close).unwrap();
        });
        let err = send_activity(&mut client, &game("bad", "Nope"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Invalid Client ID"), "{err}");
        server.join().unwrap();
    }
}
