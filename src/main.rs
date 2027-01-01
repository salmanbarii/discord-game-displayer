use discord_game_displayer::{Discord, Game, fetch_games};
use std::error::Error;
use std::io::{self, Write};

const MAX_SHOWN: usize = 50;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: discord-game-displayer [search]\n\n\
             Lists games/apps that Discord can detect, lets you pick one, and shows it as\n\
             \"Playing\" on your Discord profile.\n\n\
             Arguments:\n  \
             search   optional text to filter by name or alias\n\n\
             Discord desktop must be running. Press Ctrl+C to stop displaying.\n\
             For the graphical version, run discord-game-displayer-gui."
        );
        return Ok(());
    }

    eprintln!("Fetching games/apps from Discord...");
    let games = fetch_games()?;
    println!("Loaded {} games/apps from Discord.", games.len());

    let mut query = args.join(" ");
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
            if !args.is_empty() {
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

    let mut discord = Discord::connect()?;
    discord.set_activity(game)?;
    println!("Now displaying \"{}\" as Playing on Discord.", game.name);
    println!("Press Ctrl+C to stop.");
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
