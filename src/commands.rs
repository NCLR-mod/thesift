//! `/weather` (dimension-aware) and `/sift` commands.

use mod_api::*;

use crate::world;

pub fn register_commands(event: &mut RegisterCommandsEvent<'_>) {
    event.commands.extend([
        Command::op("weather clear [duration:integer]", 2),
        Command::op("weather rain [duration:integer]", 2),
        Command::op("weather thunder [duration:integer]", 2),
        Command::op("sift tide", 0),
    ]);
}

pub fn replace_vanilla_commands(event: &mut ReplaceVanillaCommandsEvent<'_>) {
    event.roots.push("weather".to_owned());
}

fn tell(host: &mut dyn ServerHost, source: &CommandSource, msg: &str) {
    if let CommandSource::Player { player, .. } = source {
        if let Some(p) = host.player(player.uuid()) {
            let _ = p.action_bar(host, Text::literal(msg.to_owned()));
        }
    }
}

pub fn run(host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
    let root = event.command.literals.first().map(String::as_str).unwrap_or("");
    if root == "sift" {
        if event.command.literals.get(1).map(String::as_str) == Some("tide") {
            let ticks = world::world_ticks(host);
            let tide = world::tide(ticks);
            let into = ticks.rem_euclid(world::TIDE_TICKS);
            let left = (world::TIDE_TICKS - into) / 20;
            let msg = format!("The Sift tide: {} ({}s remaining)", tide.name(), left);
            tell(host, event.source, &msg);
        }
        return Flow::Cancel;
    }
    if root != "weather" {
        return Flow::Continue;
    }
    let mode = event.command.literals.get(1).map(String::as_str).unwrap_or("");
    if !matches!(mode, "clear" | "rain" | "thunder") {
        return Flow::Cancel;
    }
    let seconds = match event.command.argument("duration") {
        Some(CommandArgumentValue::Integer(v)) => (*v).max(0),
        _ => 300,
    };
    let ticks = (seconds.saturating_mul(20)).min(1_000_000);
    let dim = match event.source {
        CommandSource::Player { player, .. } => host
            .player(player.uuid())
            .and_then(|p| p.level(host))
            .and_then(|l| l.dimension().id(host)),
        CommandSource::CommandBlock { .. } => None,
        _ => Some(world::OVERWORLD.to_owned()),
    };
    let Some(dim) = dim else {
        return Flow::Cancel;
    };
    let Some(level) = host.level(&dim) else { return Flow::Cancel };
    let ok = match mode {
        "clear" => level.set_weather(host, ticks.max(1), 0, false, false),
        "rain" => level.set_weather(host, 0, ticks.max(1), true, false),
        "thunder" => level.set_weather(host, 0, ticks.max(1), true, true),
        _ => false,
    };
    if ok {
        tell(host, event.source, &format!("Set the weather to {mode}"));
    }
    Flow::Cancel
}
