//! Larp's pages, grouped as classic single-player trainers group them,
//! and the backend behind them: the runtime's own settings for what the
//! runtime can do itself (the renderer's sharpening, the numbers panel, screenshots,
//! recording, the frame-rate cap, the title's clock rate), [`GameActions`]
//! for what needs the title's scripts.

use std::sync::atomic::Ordering;

use crate::actions::GameActions;
use crate::knobs::{self, Cap};
use crate::model::{Backend, Id, Item, Kind, Page, Value};

const MAIN: usize = 0;
const PLAYER: usize = 1;
const VEHICLE: usize = 2;
const SPAWN: usize = 3;
const WEAPONS: usize = 4;
const WORLD: usize = 5;
const TIME: usize = 6;
const WEATHER: usize = 7;
const TELEPORT: usize = 8;
const MISC: usize = 9;
const SETTINGS: usize = 10;
const DISPLAY: usize = 11;
const MENU: usize = 12;
const NPC: usize = 13;

/// The Lua mods' page, when the mods run (`crate::mods`): the first page
/// after Larp's own, and the mods' pages follow it.
pub const MODS: usize = NPC + 1;

/// What a shot does where it lands (the game side's `IMPACTS`, in its order).
const IMPACTS: [&str; 5] = ["Off", "Explosive", "Fire", "Teleport", "One-hit kill"];

/// World gravity levels (the game side's `GRAVITIES`, in its order).
const GRAVITIES: [&str; 4] = ["Normal", "Low", "Very low", "None"];

/// Frame-rate caps offered: the title's own pace, frames a second, none.
const CAPS: [&str; 8] = ["Game", "30", "40", "60", "90", "120", "144", "None"];
/// The game's weapon collections, in the order of the runtime's list (most
/// used by the game's scripts first); only four have known names.
const LOADOUTS: [&str; 28] = [
    "Default", "Set 2", "Set 3", "Fists or knife", "Set 5", "Set 6", "Set 7",
    "Melee", "Set 9", "Set 10", "Set 11", "Set 12", "Set 13", "Set 14",
    "Set 15", "Set 16", "Set 17", "Set 18", "Set 19", "Set 20", "Set 21",
    "Set 22", "Set 23", "Set 24", "Equip", "Set 26", "Set 27", "Set 28",
];
/// The colour filters, in the order of the runtime's list.
const FILTERS: [&str; 8] = [
    "Off",
    "Vice Neon",
    "Miami Pink",
    "Golden Hour",
    "Synthwave",
    "Noir",
    "Old Film",
    "Night Vision",
];
const WEATHERS: [&str; 9] = [
    "Extra sunny",
    "Clear",
    "Clouds",
    "Overcast",
    "Foggy",
    "Rain",
    "Thunder",
    "Smog",
    "Windy",
];

const fn toggle(id: Id, label: &'static str, help: &'static str) -> Item {
    Item::new(id, label, help, Kind::Toggle)
}
const fn action(id: Id, label: &'static str, help: &'static str) -> Item {
    Item::new(id, label, help, Kind::Action)
}
const fn page(id: Id, label: &'static str, help: &'static str, to: usize) -> Item {
    Item::new(id, label, help, Kind::Submenu(to))
}

/// The pages; the first is the main menu.
pub fn pages() -> Vec<Page> {
    let mut pages = vec![
        Page {
            title: "",
            items: Vec::new()
        };
        NPC + 1
    ];
    pages[MAIN] = Page {
        title: "Main menu",
        items: vec![
            page(
                "go.player",
                "Player",
                "Health, wanted level and abilities.",
                PLAYER,
            ),
            page(
                "go.vehicle",
                "Vehicle",
                "Spawn, repair and tune vehicles.",
                VEHICLE,
            ),
            page("go.weapons", "Weapons", "Weapons and ammunition.", WEAPONS),
            page(
                "go.world",
                "World",
                "The game's speed, gravity and traffic.",
                WORLD,
            ),
            page("go.time", "Time", "The time of day.", TIME),
            page("go.weather", "Weather", "The weather.", WEATHER),
            page("go.teleport", "Teleport", "Move the player.", TELEPORT),
            page(
                "go.misc",
                "Misc",
                "Screenshots, frame recording and the frame-rate cap.",
                MISC,
            ),
            page(
                "go.settings",
                "Settings",
                "Display settings and the menu itself.",
                SETTINGS,
            ),
        ],
    };
    pages[PLAYER] = Page {
        title: "Player",
        items: vec![
            toggle("player.god", "God mode", "The player takes no damage."),
            toggle(
                "player.never_wanted",
                "Never wanted",
                "The police never come after the player.",
            ),
            Item::new(
                "player.wanted",
                "Wanted level",
                "Set the wanted level.",
                Kind::Number {
                    min: 0.0,
                    max: 5.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "",
                },
            ),
            action(
                "player.clear_wanted",
                "Clear wanted level",
                "Lose the police at once.",
            ),
            action("player.heal", "Heal and armour", "Full health and armour."),
            toggle(
                "player.stamina",
                "Unlimited stamina",
                "Run and swim without tiring.",
            ),
            toggle(
                "player.focus",
                "Unlimited focus",
                "The special ability meter stays full.",
            ),
            toggle("player.fast_run", "Fast run", "Move at the speed below (the game allows 1.15x at most)."),
            Item::new(
                "player.move_rate",
                "Fast run speed",
                "The move rate Fast run holds.",
                Kind::Number {
                    min: 0.2,
                    max: 1.15,
                    step: 0.05,
                    decimals: 2,
                    suffix: "x",
                },
            ),
            toggle("player.keep_health", "Keep health full", "Health is topped up whenever it drops."),
            action("player.max_health", "Max health 200", "Raise max health to the game's limit and heal."),
            toggle("player.breath", "Unlimited breath", "Stay underwater as long as you like."),
            toggle("player.ignored", "Everyone ignores you", "People do not react to you."),
            toggle("player.police_ignore", "Police ignore you", "The police do not react to you."),
            toggle("player.no_gravity", "No gravity", "Gravity off for the player."),
            toggle("player.freeze", "Freeze in place", "The player cannot move."),
            action("player.clean", "Clean up", "Blood, water and sweat off."),
            action("player.extinguish", "Put out fire", "Put out a fire on the player."),
            action("player.bring_second", "Bring other character", "The other story character, in front of you."),
            toggle(
                "player.invisible",
                "Invisible",
                "Others cannot see the player.",
            ),
            toggle(
                "player.noclip",
                "Noclip",
                "Fly through anything, on foot or in a vehicle: W S A D where the camera looks, Space or E up, Ctrl or Q down, Shift fast.",
            ),
            toggle(
                "player.no_ragdoll",
                "No ragdoll",
                "The player does not fall over.",
            ),
        ],
    };
    pages[VEHICLE] = Page {
        title: "Vehicle",
        items: vec![
            page(
                "go.spawn",
                "Spawn vehicle",
                "Pick a kind of vehicle to spawn.",
                SPAWN,
            ),
            action("vehicle.repair", "Repair", "Fix the current vehicle."),
            action("vehicle.clean", "Clean", "Wash the current vehicle."),
            action(
                "vehicle.flip",
                "Flip upright",
                "Put the current vehicle back on its wheels.",
            ),
            toggle(
                "vehicle.god",
                "Indestructible",
                "The current vehicle takes no damage.",
            ),
            toggle(
                "vehicle.boost",
                "Speed boost",
                "Double top speed for the vehicle you are in.",
            ),
            toggle(
                "vehicle.auto_repair",
                "Auto repair",
                "The vehicle you are in is fixed whenever it is damaged.",
            ),
            toggle("vehicle.engine_off", "Engine off", "The engine stays off."),
            action("vehicle.speed_burst", "Speed burst", "40 m/s forward at once."),
            action("vehicle.stop", "Stop dead", "The vehicle stops at once."),
            Item::new(
                "vehicle.top_speed",
                "Top speed limit",
                "The vehicle you are in goes no faster (0: no limit).",
                Kind::Number {
                    min: 0.0,
                    max: 150.0,
                    step: 5.0,
                    decimals: 0,
                    suffix: " m/s",
                },
            ),
            action("vehicle.open_doors", "Open doors", "Every door open."),
            action("vehicle.close_doors", "Close doors", "Every door shut."),
            action("vehicle.burst_tyres", "Burst tyres", "Every tyre burst."),
            action("vehicle.fix_tyres", "Fix tyres", "Every tyre fixed."),
            toggle("vehicle.invisible", "Invisible vehicle", "The vehicle you are in cannot be seen."),
            toggle("vehicle.no_gravity", "Vehicle no gravity", "Gravity off for the vehicle you are in."),
            action("vehicle.launch", "Launch", "Up into the air."),
            action("vehicle.extinguish", "Put out fire", "Put out a fire on the vehicle."),
            toggle(
                "vehicle.seatbelt",
                "Seatbelt",
                "Never thrown through the windscreen.",
            ),
            toggle("visuals.speedometer", "Speedometer", "Your speed on screen while you drive."),
            Item::new(
                "vehicle.power",
                "Engine power",
                "More acceleration for the vehicle you drive (1x: its own).",
                Kind::Number {
                    min: 1.0,
                    max: 50.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "x",
                },
            ),
        ],
    };
    pages[SPAWN] = Page {
        title: "Spawn vehicle",
        items: vec![
            action(
                "spawn.sports",
                "Sports car",
                "A sports car beside the player.",
            ),
            action("spawn.super", "Super car", "A super car beside the player."),
            action(
                "spawn.muscle",
                "Muscle car",
                "A muscle car beside the player.",
            ),
            action("spawn.suv", "SUV", "An SUV beside the player."),
            action(
                "spawn.offroad",
                "Off-road",
                "An off-road vehicle beside the player.",
            ),
            action(
                "spawn.bike",
                "Motorcycle",
                "A motorcycle beside the player.",
            ),
            action("spawn.boat", "Boat", "A boat, on water."),
            action(
                "spawn.heli",
                "Helicopter",
                "A helicopter beside the player.",
            ),
            action("spawn.plane", "Plane", "A small plane beside the player."),
        ],
    };
    pages[WEAPONS] = Page {
        title: "Weapons",
        items: vec![
            Item::new(
                "weapons.loadout",
                "Weapon loadout",
                "Left/Right gives one of the game's weapon sets; it replaces what you carry.",
                Kind::Choice(&LOADOUTS),
            ),
            toggle(
                "weapons.infinite_ammo",
                "Infinite ammo",
                "Ammunition never runs out.",
            ),
            toggle("weapons.no_reload", "No reload", "The clip never empties."),
            action(
                "weapons.refill",
                "Refill ammo",
                "Every ammo type to its maximum, once.",
            ),
            action("weapons.drop", "Drop weapon", "Drop the weapon in your hands."),
            toggle("weapons.keep_on_death", "Keep weapons on death", "Weapons are not dropped when you die."),
            action(
                "weapons.remove",
                "Remove all weapons",
                "Fists (or a knife) only.",
            ),
            Item::new(
                "weapons.impact",
                "Impact rounds",
                "What your shots do where they land: explode, start a fire, take you there, or kill in one hit.",
                Kind::Choice(&IMPACTS),
            ),
        ],
    };
    pages[WORLD] = Page {
        title: "World",
        items: vec![
            Item::new(
                "world.speed",
                "Game speed",
                "Rate of the title's clock (QueryPerformanceCounter). Experimental: what the title times with other clocks keeps its pace.",
                Kind::Number {
                    min: 0.1,
                    max: 2.0,
                    step: 0.1,
                    decimals: 1,
                    suffix: "x",
                },
            ),
            toggle(
                "world.slow_motion",
                "Slow motion",
                "The title's clock at a third of its rate (experimental, as Game speed).",
            ),
            toggle("world.no_traffic", "No traffic", "Empty roads."),
            toggle("world.no_peds", "No pedestrians", "Empty pavements."),
            toggle("world.no_police", "No random police", "No police patrols."),
            toggle("world.no_trains", "No random trains", "No trains."),
            toggle("world.no_boats", "No random boats", "No boats."),
            toggle("world.flee", "Everyone flees", "People run from you."),
            action("world.clear_area", "Clear area", "Vehicles and people within 50 m gone."),
            action("world.stop_fires", "Put out fires", "Fires within 50 m out."),
            page("go.npc", "Nearby person", "Make the person nearest you flee, fight, freeze or vanish.", NPC),
            Item::new("world.gravity", "Gravity", "The whole world's gravity.", Kind::Choice(&GRAVITIES)),
            action("world.lightning", "Lightning strike", "A lightning flash and thunder, now."),
            action("world.clean", "Clean up blood", "Blood and scorch marks within 50 m gone."),
        ],
    };
    pages[TIME] = Page {
        title: "Time",
        items: vec![
            Item::new(
                "time.hour",
                "Hour",
                "Set the time of day.",
                Kind::Number {
                    min: 0.0,
                    max: 23.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: ":00",
                },
            ),
            action("time.forward", "Hour forward", "One hour on."),
            action("time.back", "Hour back", "One hour back."),
            toggle(
                "time.paused",
                "Clock paused",
                "The time of day stands still.",
            ),
            toggle(
                "time.system",
                "Sync with system",
                "The time of day follows the PC's clock.",
            ),
        ],
    };
    pages[WEATHER] = Page {
        title: "Weather",
        items: vec![
            Item::new(
                "weather.type",
                "Weather",
                "Pick the weather.",
                Kind::Choice(&WEATHERS),
            ),
            toggle(
                "weather.freeze",
                "Freeze weather",
                "The weather does not change.",
            ),
            toggle("weather.wind", "Strong wind", "Wind at its strongest."),
        ],
    };
    pages[TELEPORT] = Page {
        title: "Teleport",
        items: vec![
            action(
                "teleport.waypoint",
                "To waypoint",
                "To the waypoint set on the map.",
            ),
            action(
                "teleport.save",
                "Save position",
                "Remember where the player is.",
            ),
            action(
                "teleport.load",
                "Saved position",
                "Back to the remembered place.",
            ),
            action("teleport.forward", "Forward 1 m", "A short hop forward."),
            action("teleport.undo", "Undo teleport", "Back to where you were before the last teleport."),
            action("teleport.clear_waypoint", "Remove waypoint", "Take the waypoint off the map."),
            action(
                "teleport.vice",
                "To Vice City",
                "To the position in LARP_VICE_CITY (x,y,z in metres), held in place for a few seconds while the ground loads.",
            ),
        ],
    };
    pages[MISC] = Page {
        title: "Misc",
        items: vec![
            action(
                "misc.screenshot",
                "Save screenshot",
                "Saves the next frame, without the menu, as a PNG (LARP_SCREENSHOTS, else the title's screenshots folder beside its saves).",
            ),
            toggle(
                "misc.record",
                "Frame recording",
                "Saves every presented frame while on (not switched while running in this build: LARP_RECORD is set at start).",
            ),
            Item::new(
                "misc.fps_cap",
                "Frame-rate cap",
                "Frames a second at most. Game: the title's own pace. None: as fast as it renders. (The F1 menu's FRAME RATE CAP, from the next start, until this one can change while running.)",
                Kind::Choice(&CAPS),
            ),
            toggle("misc.no_shake", "No camera shake", "The camera never shakes."),
            toggle("visuals.esp", "ESP", "A box and the distance over every person within 120 m."),
            toggle("visuals.crosshair", "Crosshair", "A crosshair at the middle of the screen."),
            Item::new(
                "misc.filter",
                "Colour filter",
                "One of the game's own looks; Off clears it.",
                Kind::Choice(&FILTERS),
            ),
            Item::new(
                "misc.filter_strength",
                "Colour filter strength",
                "How strong the colour filter is.",
                Kind::Number {
                    min: 0.0,
                    max: 2.0,
                    step: 0.1,
                    decimals: 1,
                    suffix: "",
                },
            ),
            toggle("misc.filter_keep", "Keep colour filter", "Given again when the game replaces it."),
            action("misc.clear_fx", "Clear screen effects", "Screen effects and colour filters off."),
            action("misc.radio_next", "Next radio station", "Skip to the next station."),
        ],
    };
    pages[SETTINGS] = Page {
        title: "Settings",
        items: vec![
            page(
                "go.display",
                "Display",
                "Sharpening and the FPS panel.",
                DISPLAY,
            ),
            page("go.menu", "Menu", "The menu's size.", MENU),
            action("settings.about", "About", "What this menu is."),
        ],
    };
    pages[DISPLAY] = Page {
        title: "Display",
        items: vec![
            Item::new(
                "display.sharpen",
                "Sharpen strength",
                "The renderer's sharpening of the upscaled picture, 0 (off) to 1 (the F1 menu's Sharpening is the same setting).",
                Kind::Number {
                    min: 0.0,
                    max: 1.0,
                    step: 0.05,
                    decimals: 2,
                    suffix: "",
                },
            ),
            toggle(
                "display.panel",
                "FPS panel",
                "The frame-rate and memory panel in the corner (F3 too).",
            ),
        ],
    };
    pages[MENU] = Page {
        title: "Menu",
        items: vec![Item::new(
            "menu.scale",
            "Menu size",
            "The menu's size against the picture's height.",
            Kind::Number {
                min: 0.6,
                max: 1.6,
                step: 0.05,
                decimals: 2,
                suffix: "x",
            },
        )],
    };
    pages[NPC] = Page {
        title: "Nearby person",
        items: vec![
            action("npc.flee", "Flee", "The person nearest you (30 m) runs from you."),
            action("npc.attack", "Attack you", "The person nearest you fights you."),
            action("npc.hands_up", "Hands up", "The person nearest you puts their hands up for 10 seconds."),
            action("npc.cower", "Cower", "The person nearest you cowers for 10 seconds."),
            action("npc.freeze", "Freeze", "The person nearest you cannot move."),
            action("npc.unfreeze", "Unfreeze", "The person nearest you can move again."),
            action("npc.kill", "Kill", "The person nearest you dies."),
            action("npc.delete", "Remove", "The person nearest you is gone."),
        ],
    };
    pages
}

/// Larp's pages and, while the Lua mods run, the Mods page and theirs
/// (a "Mods" item last on the main page).
pub fn pages_with_mods() -> Vec<Page> {
    with_mods(pages(), crate::mods::enabled())
}

fn with_mods(mut all: Vec<Page>, on: bool) -> Vec<Page> {
    if on {
        all[MAIN].items.push(page(
            "go.mods",
            "Mods",
            "Pages the Lua mods add, and a reload of them.",
            MODS,
        ));
        all.extend(crate::mods::pages(MODS));
    }
    all
}

/// Why a runtime feature is missing.
const NO_PANEL: &str = "Not available: nothing is presented by this runtime yet.";
const NO_RECORD: &str =
    "Not available: the frame recorder is set at start here (LARP_RECORD=<folder>), not switched while running.";
const NO_CLOCK: &str = "Not available: the title's clock is not the runtime's in this run (LARP_MODMENU=0, or no title loaded).";
const NO_SHARPNESS: &str = "Not available: nothing is presented by this runtime yet.";
const NO_CAP: &str = "Not available yet: the frame-rate cap is the F1 menu's FRAME RATE CAP (LARP_MENU_FPS), applied at the next start.";
const NO_SHOT: &str = "Not available: nothing is presented by this runtime yet.";

/// The backend: runtime settings, else the game's scripts.
pub struct Larp {
    pub game: Box<dyn GameActions>,
    /// The rate before slow motion went on.
    before_slow: f64,
}

impl Larp {
    pub fn new(game: Box<dyn GameActions>) -> Larp {
        Larp {
            game,
            before_slow: 1.0,
        }
    }
}

/// The cap of `CAPS[index]`.
fn cap_of(index: usize) -> Cap {
    match CAPS.get(index) {
        Some(&"None") => Cap::Unlimited,
        Some(c) => c.parse().map_or(Cap::Title, Cap::Fps),
        None => Cap::Title,
    }
}

/// Where `cap` is among `CAPS`; a rate that is not offered (set with
/// elsewhere) shows as the nearest that is.
fn cap_index(cap: Cap) -> usize {
    match cap {
        Cap::Title => 0,
        Cap::Unlimited => CAPS.len() - 1,
        Cap::Fps(n) => CAPS
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c.parse::<u32>().ok()?)))
            .min_by_key(|(_, c)| c.abs_diff(n))
            .map_or(0, |(i, _)| i),
    }
}

impl Backend for Larp {
    fn value(&self, id: Id) -> Value {
        match id {
            "display.sharpen" => {
                // Rounded to the item's two decimals: the owner keeps it as
                // a text read as an f32.
                let v = f64::from(knobs::SHARPNESS.get().unwrap_or(0.0));
                Value::Number((v.clamp(0.0, 1.0) * 100.0).round() / 100.0)
            }
            "display.panel" => Value::Bool(knobs::PANEL.get().unwrap_or(false)),
            "misc.record" => Value::Bool(knobs::RECORD.get().unwrap_or(false)),
            "misc.fps_cap" => Value::Index(cap_index(knobs::FPS_CAP.get().unwrap_or(Cap::Title))),
            "menu.scale" => Value::Number(f64::from(knobs::MENU_SCALE.get())),
            id if id.starts_with("mod.") => crate::mods::value(id),
            "world.speed" => Value::Number(knobs::clock::rate()),
            "world.slow_motion" => Value::Bool((knobs::clock::rate() - 1.0 / 3.0).abs() < 1e-6),
            id if id.starts_with("go.") || id == "misc.screenshot" || id == "settings.about" => {
                Value::None
            }
            id => self.game.value(id),
        }
    }

    fn set(&mut self, id: Id, value: Value) -> Result<Option<String>, String> {
        match (id, value) {
            ("display.sharpen", Value::Number(v)) => {
                knobs::SHARPNESS.set((v as f32).clamp(0.0, 1.0))?
            }
            ("display.panel", Value::Bool(on)) => knobs::PANEL.set(on)?,
            ("misc.record", Value::Bool(on)) => {
                knobs::RECORD.set(on)?;
                return Ok(Some(
                    if on {
                        "Recording every frame."
                    } else {
                        "Recording stopped."
                    }
                    .into(),
                ));
            }
            ("misc.fps_cap", Value::Index(i)) => knobs::FPS_CAP.set(cap_of(i))?,
            ("menu.scale", Value::Number(v)) => knobs::MENU_SCALE.set(v as f32),
            ("world.speed", Value::Number(v)) => {
                knobs::clock::set_rate(v, knobs::clock::host_now())
            }
            ("world.slow_motion", Value::Bool(on)) => {
                let rate = if on {
                    self.before_slow = knobs::clock::rate();
                    1.0 / 3.0
                } else {
                    self.before_slow
                };
                knobs::clock::set_rate(rate, knobs::clock::host_now());
            }
            ("misc.screenshot", _) => {
                let folder = knobs::screenshot_folder();
                let path = folder.join(format!("FloridaMan-{}.png", stamp()));
                knobs::ask_screenshot(path.clone());
                return Ok(Some(format!("Saving {}", path.display())));
            }
            ("settings.about", _) => {
                return Ok(Some(format!(
                    "GatorMenu {}. F4 (or RB with d-pad Left) opens and closes it; arrows or the number pad move, Enter or 5 selects, Backspace or 0 goes back. Single player only.",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            (id, value) if id.starts_with("mod.") => return crate::mods::apply(id, value),
            (id, value) if !id.starts_with("go.") => return self.game.apply(id, value),
            _ => {}
        }
        Ok(None)
    }

    fn available(&self, id: Id) -> Result<(), String> {
        match id {
            id if id.starts_with("go.") => Ok(()),
            "menu.scale" | "settings.about" => Ok(()),
            id if id.starts_with("mod.") => Ok(()),
            "display.sharpen" if !knobs::SHARPNESS.there() => Err(NO_SHARPNESS.into()),
            "misc.fps_cap" if !knobs::FPS_CAP.there() => Err(NO_CAP.into()),
            "misc.screenshot" if !knobs::screenshots_there() => Err(NO_SHOT.into()),
            "display.panel" if !knobs::PANEL.there() => Err(NO_PANEL.into()),
            "misc.record" if !knobs::RECORD.there() => Err(NO_RECORD.into()),
            "display.sharpen" | "misc.fps_cap" | "misc.screenshot" | "display.panel"
            | "misc.record" => Ok(()),
            "world.speed" | "world.slow_motion"
                if !knobs::clock::HOOKED.load(Ordering::Relaxed) =>
            {
                Err(NO_CLOCK.into())
            }
            "world.speed" | "world.slow_motion" => Ok(()),
            id => self.game.available(id),
        }
    }
}

/// The local time as `YYYYMMDD-HHMMSS-mmm`, from the system clock (UTC: the
/// standard library has no time zones; good enough to order files).
fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{:03}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        now.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::NotYet;
    use crate::model::{Input, Menu, Right};

    #[test]
    fn every_submenu_points_at_a_page_and_ids_are_unique() {
        let pages = pages();
        let mut ids = std::collections::HashSet::new();
        for p in &pages {
            assert!(!p.title.is_empty() && !p.items.is_empty(), "{}", p.title);
            for item in &p.items {
                assert!(ids.insert(item.id), "{} twice", item.id);
                if let Kind::Submenu(to) = item.kind {
                    assert!(to < pages.len() && to != 0);
                }
            }
        }
        let main: Vec<_> = pages[MAIN].items.iter().map(|i| i.label).collect();
        assert_eq!(
            main,
            [
                "Player", "Vehicle", "Weapons", "World", "Time", "Weather", "Teleport", "Misc",
                "Settings"
            ]
        );
    }

    #[test]
    fn the_mods_page_is_last_and_reachable_from_the_main_menu() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::mods::set_pages(vec![crate::mods::ModPage {
            title: "Mine".into(),
            items: vec![crate::mods::ModItem {
                label: "Go".into(),
                help: String::new(),
                kind: crate::mods::ModKind::Action,
            }],
        }]);
        assert_eq!(with_mods(pages(), false).len(), MODS);
        let all = with_mods(pages(), true);
        assert_eq!(all.len(), MODS + 2);
        assert_eq!(all[MAIN].items.last().unwrap().kind, Kind::Submenu(MODS));
        assert_eq!(all[MODS].title, "Mods");
        assert_eq!(all[MODS + 1].title, "Mine");
        // Through the menu: Mods > Mine > Go reaches the mods' queue.
        let mut b = Larp::new(Box::new(NotYet));
        let mut m = Menu::new(all, 11);
        m.handle(Input::Toggle, &mut b);
        m.handle(Input::Up, &mut b); // Mods, the last item
        m.handle(Input::Select, &mut b);
        assert_eq!(m.view(&b).caption, "MODS");
        m.handle(Input::Down, &mut b);
        m.handle(Input::Select, &mut b);
        assert_eq!(m.view(&b).caption, "MINE");
        crate::mods::take_events();
        m.handle(Input::Select, &mut b);
        let events = crate::mods::take_events();
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].page, events[0].item), (0, 0));
        crate::mods::set_pages(vec![]);
    }

    #[test]
    fn script_features_say_why_they_are_not_there() {
        let mut b = Larp::new(Box::new(NotYet));
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        m.handle(Input::Select, &mut b); // Player
        let v = m.view(&b);
        assert_eq!(v.caption, "PLAYER");
        assert!(!v.rows[0].enabled);
        assert!(v.footer_warns && v.footer.contains("natives"));
        m.handle(Input::Select, &mut b);
        assert!(m.view(&b).footer.starts_with("Not available yet"));
    }

    /// Stand-ins for the renderer's settings: the owned settings are
    /// provided once a process, so every test that needs them asks here.
    mod owner {
        use super::*;
        use std::sync::Mutex;

        pub static SHARPNESS: knobs::F32 = knobs::F32::new(0.0);
        pub static CAP: Mutex<Cap> = Mutex::new(Cap::Title);

        pub fn provide() {
            knobs::SHARPNESS.provide(
                || SHARPNESS.get(),
                |v| {
                    SHARPNESS.set(v);
                    Ok(())
                },
            );
            knobs::FPS_CAP.provide(
                || *CAP.lock().unwrap_or_else(|e| e.into_inner()),
                |cap| {
                    *CAP.lock().unwrap_or_else(|e| e.into_inner()) = cap;
                    Ok(())
                },
            );
        }
    }

    #[test]
    fn runtime_settings_change_for_real() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        owner::provide();
        let mut b = Larp::new(Box::new(NotYet));
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        // Settings > Display > Sharpen.
        for _ in 0..8 {
            m.handle(Input::Down, &mut b);
        }
        m.handle(Input::Select, &mut b);
        m.handle(Input::Select, &mut b);
        owner::SHARPNESS.set(0.4);
        m.handle(Input::Right, &mut b);
        assert!((owner::SHARPNESS.get() - 0.45).abs() < 1e-6);
        m.handle(Input::Left, &mut b);
        m.handle(Input::Left, &mut b);
        assert!((owner::SHARPNESS.get() - 0.35).abs() < 1e-6);
        assert_eq!(m.view(&b).rows[0].right, Right::Value("0.35".into()));
        // The panel is not there in a test: dimmed.
        assert!(!m.view(&b).rows[1].enabled);
    }

    #[test]
    fn the_frame_rate_cap_is_the_renderers() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        owner::provide();
        let cap = || *owner::CAP.lock().unwrap_or_else(|e| e.into_inner());
        let mut b = Larp::new(Box::new(NotYet));
        assert!(b.available("misc.fps_cap").is_ok());
        b.set("misc.fps_cap", Value::Index(3)).unwrap();
        assert_eq!(cap(), Cap::Fps(60));
        assert_eq!(b.value("misc.fps_cap"), Value::Index(3));
        b.set("misc.fps_cap", Value::Index(CAPS.len() - 1)).unwrap();
        assert_eq!(cap(), Cap::Unlimited);
        assert_eq!(b.value("misc.fps_cap"), Value::Index(CAPS.len() - 1));
        b.set("misc.fps_cap", Value::Index(0)).unwrap();
        assert_eq!(cap(), Cap::Title);
        // A rate set elsewhere that is not offered shows as the nearest.
        *owner::CAP.lock().unwrap_or_else(|e| e.into_inner()) = Cap::Fps(80);
        assert_eq!(b.value("misc.fps_cap"), Value::Index(4));
        *owner::CAP.lock().unwrap_or_else(|e| e.into_inner()) = Cap::Title;
    }

    #[test]
    fn caps_map_both_ways() {
        for (i, name) in CAPS.iter().enumerate() {
            assert_eq!(cap_index(cap_of(i)), i, "{name}");
        }
        assert_eq!(cap_of(0), Cap::Title);
        assert_eq!(cap_of(1), Cap::Fps(30));
        assert_eq!(cap_of(7), Cap::Unlimited);
        assert_eq!(cap_index(Cap::Fps(1000)), 6);
    }

    #[test]
    fn what_no_one_provides_says_why() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing provides the panel, the recorder or screenshots in a test.
        let mut b = Larp::new(Box::new(NotYet));
        for id in ["display.panel", "misc.record", "misc.screenshot"] {
            assert!(b.available(id).is_err(), "{id}");
        }
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        for _ in 0..7 {
            m.handle(Input::Down, &mut b);
        }
        m.handle(Input::Select, &mut b); // Misc
        assert_eq!(m.view(&b).caption, "MISC");
        m.handle(Input::Select, &mut b); // Save screenshot
        assert!(m.view(&b).footer_warns);
        assert_eq!(knobs::work() & knobs::SHOT, 0, "nothing was asked for");
    }

    #[test]
    fn stamps_look_like_dates() {
        let s = stamp();
        assert_eq!(s.len(), 19);
        assert!(s.starts_with("20"));
    }
}
