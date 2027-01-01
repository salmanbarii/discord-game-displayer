use discord_game_displayer::{Discord, Game, load_games, run_spoof_child};
use std::error::Error;
use std::io::{self, Write};

const MAX_SHOWN: usize = 50;

fn main() -> Result<(), Box<dyn Error>> {
    if run_spoof_child() {
        return Ok(());
    }
    let mut refresh = false;
    let mut search = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--refresh" => refresh = true,
            "-h" | "--help" => {
                println!(
                    "Usage: discord-game-displayer [--refresh] [search]\n\n\
                     Lists games/apps that Discord can detect, lets you pick one, and displays it as\n\
                     \"Playing\" on your Discord profile by starting a stand-in game process that\n\
                     Discord detects as really running (so Quests count it too).\n\
                     Games without a listed executable fall back to Rich Presence only.\n\n\
                     The list is fetched from Discord on first run and cached locally; later runs\n\
                     reuse the cached list.\n\n\
                     Arguments:\n  \
                     search     optional text to filter by name or alias\n  \
                     --refresh  fetch the latest list from Discord instead of using the cache\n\n\
                     Discord desktop must be running. Press Ctrl+C to stop displaying.\n\
                     For the graphical version, run discord-game-displayer-gui."
                );
                return Ok(());
            }
            _ => search.push(arg),
        }
    }
    let has_query_arg = !search.is_empty();

    eprintln!("Loading games/apps...");
    let games = load_games(refresh)?;
    println!("Loaded {} games/apps.", games.len());

    let mut query = search.join(" ");
    let game = 'select: loop {
        if query.is_empty() {
            let Some(q) = prompt("Search games/apps (q to quit): ")? else {
                return Ok(());
            };
            let q = q.trim().to_string();
            if is_quit(&q) {
                return Ok(());
            }
            if q.is_empty() {
                continue;
            }
            query = q;
        }

        let needle = query.to_lowercase();
        let matches: Vec<&Game> = games.iter().filter(|g| g.matches(&needle)).collect();
        if matches.is_empty() {
            println!("No games/apps match \"{query}\".");
            if has_query_arg {
                return Err("no matching game/app".into());
            }
            query.clear();
            continue;
        }

        let shown = matches.len().min(MAX_SHOWN);
        for (i, g) in matches.iter().take(shown).enumerate() {
            println!("{:>3}) {}", i + 1, g.name);
        }
        if matches.len() > shown {
            println!(
                "... and {} more; refine your search to see them.",
                matches.len() - shown
            );
        }

        loop {
            let Some(input) = prompt(&format!(
                "Select 1-{shown} (Enter = new search, q = quit): "
            ))?
            else {
                return Ok(());
            };
            if input.is_empty() {
                query.clear();
                continue 'select;
            }
            if is_quit(&input) {
                return Ok(());
            }
            match input.parse::<usize>() {
                Ok(n) if (1..=shown).contains(&n) => break 'select matches[n - 1],
                _ => println!("Enter a number from 1 to {shown}."),
            }
        }
    };

    let mut discord = Discord::start(game)?;
    if discord.is_real() {
        println!(
            "Now playing \"{}\" as a real detected game on Discord (Quests count it).",
            game.name
        );
        println!("Discord should pick it up within a few seconds. Press Ctrl+C to stop.");
    } else {
        println!("Now displaying \"{}\" as Playing via Rich Presence only.", game.name);
        println!("No executable is listed for this game, so Discord Quests will not count it.");
        println!("Press Ctrl+C to stop.");
    }
    discord.hold()
}

fn is_quit(input: &str) -> bool {
    input.eq_ignore_ascii_case("q") || input.eq_ignore_ascii_case("quit")
}

fn prompt(label: &str) -> io::Result<Option<String>> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}
