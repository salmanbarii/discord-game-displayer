use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

pub const DETECTABLE_URL: &str = "https://discord.com/api/v10/applications/detectable";

pub type BoxError = Box<dyn Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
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
    let games = parse_games(&body).ok()?;
    (!games.is_empty()).then_some(games)
}

fn write_cache(path: &Path, games: &[Game]) -> io::Result<()> {
    let entries: Vec<Value> = games
        .iter()
        .map(|g| json!({"id": g.id, "name": g.name, "aliases": g.aliases}))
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
        games.push(Game {
            id: id.to_owned(),
            name: name.to_owned(),
            aliases,
        });
    }
    games.sort_by_cached_key(|g| g.name.to_lowercase());
    Ok(games)
}

pub trait Stream: Read + Write {}
impl<T: Read + Write + ?Sized> Stream for T {}

/// A live Discord RPC connection. Dropping it clears the displayed activity.
pub struct Discord {
    stream: Box<dyn Stream>,
}

impl Discord {
    pub fn connect() -> Result<Self, BoxError> {
        Ok(Self {
            stream: connect_ipc()?,
        })
    }

    /// Performs the RPC handshake using the game's application id and sets it as Playing.
    pub fn set_activity(&mut self, game: &Game) -> Result<(), BoxError> {
        send_activity(&mut self.stream, game)
    }

    /// Blocks while answering Discord's pings until Discord closes the connection.
    pub fn hold(&mut self) -> Result<(), BoxError> {
        hold_activity(&mut self.stream)
    }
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
            {"id":"2","name":"Zelda","aliases":["The Legend of Zelda"]},
            {"id":"1","name":"Minecraft","aliases":["Minecraft Launcher"]},
            {"name":"Missing Id"},
            {"id":"3"}
        ]"#;
        let games = parse_games(body).unwrap();
        let names: Vec<&str> = games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Minecraft", "Zelda"]);
        let minecraft = games.iter().find(|g| g.id == "1").unwrap();
        let zelda = games.iter().find(|g| g.id == "2").unwrap();
        assert!(minecraft.matches("mine"));
        assert!(minecraft.matches("launcher"));
        assert!(zelda.matches("legend"));
        assert!(!minecraft.matches("zelda"));
        assert!(parse_games("null").is_err());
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

        let games = vec![
            Game {
                id: "2".into(),
                name: "Zelda".into(),
                aliases: vec!["Link".into()],
            },
            game("1", "Minecraft"),
        ];
        write_cache(&path, &games).unwrap();
        assert_eq!(
            read_cache(&path).unwrap(),
            vec![game("1", "Minecraft"), games[0].clone()]
        );

        let updated = vec![game("3", "Hades")];
        write_cache(&path, &updated).unwrap();
        assert_eq!(read_cache(&path).unwrap(), updated);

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
