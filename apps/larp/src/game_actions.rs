//! The trainer menu's game actions, done by the title's own code on the title's own thread
//! (`LARP_GAME_ACTIONS=1`; `docs/mod-menu.md`, "Game actions").
//!
//! The title has a cheat system of its own, and the functions its cheats call take plain arguments: a ped and
//! a wanted level, an hour, a weather type. `larp_loader::game_actions` finds them by the patterns of their
//! code and turns the title's once-a-frame call of its cheat input function into a call of [`frame_hook`]. The
//! menu (another thread) only queues a [`Request`]; the hook hands the title's deferred-call queue (the one its
//! own cheats go through) a function of ours, and that function does what was asked where the title would run
//! a cheat. Nothing of the title is called from a thread of ours.
//!
//! - `LARP_GAME_ACTIONS=1` turns it on (off by default until it has been seen to work in the title).
//! - `LARP_GAME_ACTIONS_RUN="<s>:<command>;..."` asks for commands that many seconds after the start, for a
//!   test without the keyboard: `info`, `cheat <n>`, `wanted <n>`, `time <h> [m [s]]`, `hours <+-n>`,
//!   `pause <0|1>`, `weather <n|name|free>`, `nudge <dx> <dy> <dz> [frames]`, `spawn <model name|0x key>` (a
//!   vehicle of any model the title has, made by the spawn its vehicle cheats call), `god <0|1>` (the player
//!   invincible, through the title's natives found by their handlers: `larp_loader::natives`),
//!   `teleport <x> <y> <z>` (the title's own teleport, SET_ENTITY_COORDS, in the world's coordinates; the menu's
//!   Teleport page goes there too), `lift <metres>` (that far above the player's place in the world),
//!   and
//!   `native <0x hash> [slots]` (any native, its results into the log: the arguments are the asker's).
//! - `LARP_GAME_ACTIONS_WARP=1` lets a teleport write the ped's position on the title's thread: an
//!   experiment, the title's own function for moving a ped was not found.
//!
//! What is done is logged to `%TEMP%\larp-actions\log.txt` (addresses of the user's run: never committed).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use larp_loader::game_actions::{self as places, Site, Sites};
use larp_loader::natives::{self, Natives};
use larp_menu::model::Value;

use crate::player::mem;

/// The title's deferred call takes four words: what the function is given, the function, how its argument is
/// copied into the queue and how the copy is dropped (the pattern of `Site::Defer` fills them in that order).
#[repr(C)]
struct Closure {
    data: *mut u32,
    call: unsafe extern "win64" fn(*mut u32),
    copy: unsafe extern "win64" fn(*mut u32, *const u32),
    drop: unsafe extern "win64" fn(*mut u32),
}

/// What the menu (or the test script) asks the title's thread to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// One of the title's own cheats, by its number in the title's table.
    Cheat(u32),
    /// The player's wanted level; 0 clears it.
    Wanted(i32),
    /// The time of day.
    Time { hour: i32, minute: i32, second: i32 },
    /// The hour, the minute kept.
    Hour(i32),
    /// So many hours on (or back).
    Hours(i32),
    /// The clock stopped or running.
    ClockPaused(bool),
    /// The weather type with this index, kept until [`Request::WeatherFree`].
    Weather(u32),
    /// The weather forced to what it is now.
    WeatherFreeze,
    WeatherFree,
    /// The ped's position written for so many frames (`LARP_GAME_ACTIONS_WARP=1`). Relative: added to where
    /// the ped is when the request is taken.
    Warp { to: [f32; 3], relative: bool, frames: u32 },
    /// A vehicle of this model key ([`model_key`]) made by the title's vehicle spawn, as its vehicle cheats make
    /// theirs (ahead of the player; the vehicle the spawn made before goes, as with the cheats).
    Spawn(u64),
    /// The player's ped invincible or not: SET_ENTITY_INVINCIBLE on PLAYER_PED_ID's reference ([`natives`]).
    God(bool),
    /// The player's ped set at a place by the title's own teleport: SET_ENTITY_COORDS on PLAYER_PED_ID's reference.
    Teleport { to: [f32; 3] },
    /// The player's ped set so many metres above (or below) its place in the world (GET_ENTITY_COORDS, then
    /// [`Request::Teleport`]).
    Lift(f32),
    /// A native by its hash with these argument slots, its first four result slots into the log (for tests: the
    /// arguments are the caller's to get right).
    Native { hash: u64, args: Vec<u64> },
    /// A kept toggle ([`KEEPS`], by index) given to the title once, on or off.
    Keep { index: usize, on: bool },
    /// A one-shot action ([`ACTS`]) with its argument (a weapon collection's hash, or nothing).
    Act { id: &'static str, arg: u64 },
    /// What the runtime sees of the title, into the log.
    Info,
}

/// The title's functions, each at the address its pattern gave.
struct Game {
    base: usize,
    size: usize,
    sites: Sites,
    cheats_update: unsafe extern "win64" fn(),
    defer: unsafe extern "win64" fn(u32, *const Closure),
    /// The title's natives by hash ([`natives::scan`]).
    natives: Natives,
}

static GAME: OnceLock<Game> = OnceLock::new();
static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());
/// Times the hook ran (the title's update steps), and times our deferred work ran: inside the hook's own call,
/// and later, at the queue's point of rest.
static FRAMES: AtomicU64 = AtomicU64::new(0);
static RAN_AT_ONCE: AtomicU64 = AtomicU64::new(0);
static RAN_LATER: AtomicU64 = AtomicU64::new(0);
static IN_HOOK: AtomicBool = AtomicBool::new(false);
/// The threads the hook and the work last ran on.
static HOOK_THREAD: AtomicU64 = AtomicU64::new(0);
static WORK_THREAD: AtomicU64 = AtomicU64::new(0);
/// A panic in our work: nothing more is done in the title.
static BROKEN: AtomicBool = AtomicBool::new(false);
/// The wanted level last seen (-1: not yet), and whether the menu wants it read again.
static WANTED: AtomicI32 = AtomicI32::new(-1);
static SAMPLE: AtomicBool = AtomicBool::new(false);
static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
/// God mode as last asked, and the update it was last given to the title at: kept up (a ped made anew, after a
/// death or a switch of character, is not invincible).
static GOD: AtomicBool = AtomicBool::new(false);
static GOD_AT: AtomicU64 = AtomicU64::new(0);
/// Whether the natives that give the player's place in the world were found; that place, and the update it was read
/// at (on the title's thread, every [`WORLD_EVERY`] updates: the menu's thread may not call a native).
static WORLD_ON: AtomicBool = AtomicBool::new(false);
static WORLD: Mutex<Option<[f32; 3]>> = Mutex::new(None);
static WORLD_AT: AtomicU64 = AtomicU64::new(0);
const WORLD_EVERY: u64 = 15;
static CLOCK_SYNC: AtomicBool = AtomicBool::new(false);
/// The kept toggles that are on, a bit each by their index in [`KEEPS`], and the update they were last given at.
static KEEP: AtomicU64 = AtomicU64::new(0);
static KEEP_AT: AtomicU64 = AtomicU64::new(0);
/// The weapon loadout last given from the menu (an index into [`LOADOUTS`]).
static LOADOUT: AtomicUsize = AtomicUsize::new(0);
/// The menu's numbers, as f32 bits: Fast run's move rate (the engine's most, 1.15), the top speed limit (0: none),
/// the colour filter's strength; and the colour filter (an index into [`FILTERS`]).
static MOVE_RATE: AtomicU32 = AtomicU32::new(0x3F93_3333);
static TOP_SPEED: AtomicU32 = AtomicU32::new(0);
static FILTER_STRENGTH: AtomicU32 = AtomicU32::new(0x3F80_0000);
static FILTER: AtomicUsize = AtomicUsize::new(0);
/// Engine power's multiplier (f32 bits; 1.0 is the vehicle's own).
static POWER: AtomicU32 = AtomicU32::new(0x3F80_0000);
/// What a shot does where it lands: an index into [`IMPACTS`].
static IMPACT: AtomicUsize = AtomicUsize::new(0);
/// The update of the last impact (one at most every [`IMPACT_GAP`] updates).
static IMPACT_AT: AtomicU64 = AtomicU64::new(0);
/// The camera's rotation units, learned from its aim: 0 not yet, 1 degrees, 2 radians.
static CAM_UNITS: AtomicU32 = AtomicU32::new(0);
/// World gravity: an index into [`GRAVITIES`].
static GRAVITY: AtomicUsize = AtomicUsize::new(0);
/// The title's wanted-level limit before Never wanted set it to 0.
static MAX_WANTED: AtomicI32 = AtomicI32::new(0);
/// Noclip: what flies (the player, or the vehicle they are in with them as its rider) and where it is kept.
struct Fly {
    ent: [u64; 2],
    rider: Option<[u64; 2]>,
    pos: [f32; 3],
    last: [f32; 3],
    at: std::time::Instant,
}

/// One person ESP marks: their head and feet on the screen, and how far they are.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    top: [f32; 2],
    bottom: [f32; 2],
    metres: f32,
}

/// Where the player was before the last teleport, for Undo teleport.
static LAST_SPOT: Mutex<Option<[f32; 3]>> = Mutex::new(None);
/// Noclip's flight while it is on.
static NOCLIP: Mutex<Option<Fly>> = Mutex::new(None);
/// What noclip let go of, kept invincible until it lands (or the update given passes).
static LANDING: Mutex<Option<([u64; 2], Option<[u64; 2]>, u64)>> = Mutex::new(None);
/// The people ESP marks, found every [`ESP_SCAN_EVERY`] updates.
static NEARBY: Mutex<Vec<[u64; 2]>> = Mutex::new(Vec::new());
/// Where ESP's marks are on the screen (0 to 1 across and down), for the overlay's thread.
static MARKS: Mutex<Vec<Mark>> = Mutex::new(Vec::new());
/// The speed of the vehicle the player drives, in m/s (f32 bits; NaN when on foot).
static SPEED: AtomicU32 = AtomicU32::new(0x7FC0_0000);
/// The position a warp holds, and for how many more frames.
static WARP: Mutex<Option<([f32; 3], u32)>> = Mutex::new(None);
/// The deferred call copies four bytes of this; what they are does not matter.
static TICKET: AtomicU64 = AtomicU64::new(0);

/// Jenkins one-at-a-time of the lower-cased name: the title's hash of names (its weather types').
pub fn joaat(name: &str) -> u32 {
    let mut h = 0u32;
    for c in name.to_ascii_lowercase().bytes() {
        h = h.wrapping_add(u32::from(c));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// A model's key in the title: the low 64 bits of MurmurHash3_x64_128 (seed 0) of its ASCII-lower-cased name. The
/// title's vehicle cheats hand their models' keys so (one of them is a model name's key of this hash, checked against
/// the 1.0.2.1 executable); the form is kylepelham/El1xr's finding (`modmenu/names.rs`, GPL-3.0). The hash is
/// Austin Appleby's public-domain algorithm, written here from its definition ([`murmur3_x64_128_low`]).
pub fn model_key(name: &str) -> u64 {
    murmur3_x64_128_low(&name.to_ascii_lowercase().into_bytes())
}

/// The first 64 bits (h1) of MurmurHash3_x64_128 of `data` with seed 0.
fn murmur3_x64_128_low(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    fn fmix(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    }
    let mix1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = data.chunks_exact(16);
    let tail = blocks.remainder();
    for block in blocks {
        let k1 = u64::from_le_bytes(block[..8].try_into().unwrap());
        let k2 = u64::from_le_bytes(block[8..].try_into().unwrap());
        h1 ^= mix1(k1);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= mix2(k2);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let word = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
    if tail.len() > 8 {
        h2 ^= mix2(word(&tail[8..]));
    }
    if !tail.is_empty() {
        h1 ^= mix1(word(&tail[..tail.len().min(8)]));
    }
    h1 ^= data.len() as u64;
    h2 ^= data.len() as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

/// Natives by their hash in modpapi/scripthook-vi's native database (CC BY 4.0, build 1.0.2.1). PLAYER_PED_ID takes
/// nothing and gives the player's ped as a script reference of two slots; SET_ENTITY_INVINCIBLE takes an entity's
/// reference (two slots) and on or off.
const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD9_0347_5A3C_78C9;
/// SET_ENTITY_COORDS: an entity's reference (two slots), a place as four packed floats (two slots), three axis
/// flags, a flag to clear the area, and a float; the database has it go to the title's teleport. CLEAR_PLAYER_WANTED_LEVEL:
/// a ped's reference (two slots); it resets the ped's wanted state.
const SET_ENTITY_COORDS: u64 = 0xF9F5_FD94_F97B_C258;
const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D73_8559_B1B4_6693;
/// GET_ENTITY_COORDS: an entity's reference (two slots) and a flag; its place in the world as four floats (two
/// slots). The title keeps an entity's place at +0x70 relative to an origin of its own, which this native turns into
/// the world's coordinates SET_ENTITY_COORDS takes: a place read at +0x70 and set through the native was elsewhere
/// (run d195, the player in the bay far from the deck the numbers were read on).
const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

/// The trainer's other natives, by the same database; the argument forms are those its reference trainer
/// (samples/trainer) was seen to work with in the title. A ped or vehicle is a reference of two slots, a float its
/// bits in one.
const RESTORE_PED_STAMINA: u64 = 0x7640_5DE0_98A9_7F2F;
const GET_PED_MAX_STAMINA: u64 = 0x49EC_11AA_34BD_501D;
/// Its fourth argument must be true or nothing changes; ability types 0 and 1 are the two characters'.
const CHARGE_SPECIAL_ABILITY: u64 = 0x8C63_A232_9E25_363C;
const SET_ENTITY_VISIBLE: u64 = 0x37B2_7ED0_E86B_4B03;
const SET_PED_CAN_RAGDOLL: u64 = 0xA95A_B1D5_4ED7_C88F;
/// The engine takes 0.2 to 1.15, and only for the frame it is set in.
const SET_PED_MOVE_RATE_OVERRIDE: u64 = 0x5AF5_C62E_F7A4_07F0;
const SET_PED_INFINITE_AMMO_CLIP: u64 = 0x4943_58BE_0455_E1F9;
const REFILL_AMMO_IN_CURRENT_PED_WEAPON: u64 = 0x543F_AA0B_F5D5_4848;
/// Raises a type's count up to its maximum (never lowers it with context 0).
const SET_PED_AMMO_BY_TYPE: u64 = 0xEE18_9281_A02E_1E0F;
const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const SET_VEHICLE_FIXED: u64 = 0x562E_51A9_867E_ED7D;
const SET_VEHICLE_DIRT_LEVEL: u64 = 0x116E_A2F5_8A73_CB9F;
const SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F_80AD_8D9C_CCDA;
/// Percent over the model's top speed; 0 is the model's own.
const MODIFY_VEHICLE_TOP_SPEED: u64 = 0x8B35_3295_CA52_6C73;
const SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE: u64 = 0xE4B8_83B7_859A_CA96;
/// (ped, collection, the "LoadOut" key): replaces what the ped carries with the collection's weapons. Giving
/// single weapons needs the title's asynchronous item native run as a script task, which this hook cannot.
const GIVE_WEAPON_COLLECTION_TO_PED: u64 = 0x338D_A2FB_7665_FB50;
const LOADOUT_KEY: u64 = 0x0665_32DD;
const GET_ENTITY_HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const GET_ENTITY_MAX_HEALTH: u64 = 0x92E8_F3C3_EA28_A89F;
/// (entity, health, the instigator's reference (two slots, none here), false, false).
const SET_ENTITY_HEALTH: u64 = 0x7420_54EA_53D8_9812;
const SET_PED_MAX_HEALTH: u64 = 0xB0CB_E62C_0A09_C873;
const SET_PED_MAX_TIME_UNDERWATER: u64 = 0xD726_1ADD_945B_D73A;
const SET_PED_MAX_TIME_IN_WATER: u64 = 0xF99D_EEC2_BC37_AE96;
const SET_EVERYONE_IGNORE_PLAYER: u64 = 0x76DA_47AD_CB9C_F589;
const SET_POLICE_IGNORE_PLAYER: u64 = 0x3CDC_5451_252F_7504;
const SET_PED_GRAVITY: u64 = 0x4952_69F5_600B_B849;
const FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
const CLEAR_PED_BLOOD_DAMAGE: u64 = 0x5A5B_A7E8_701D_D98A;
const CLEAR_PED_WETNESS: u64 = 0x255B_C181_638D_F889;
const SET_PED_SWEAT: u64 = 0xA69C_82E0_D84F_BFA0;
const STOP_ENTITY_FIRE: u64 = 0x3BF3_E167_7C6F_8AE2;
const VI_GET_SECONDARY_PLAYER_PED: u64 = 0xDA47_D31E_9BE2_9968;
const GET_ENTITY_FORWARD_VECTOR: u64 = 0xA44F_6468_DBED_263F;
const MAKE_PED_DROP_WEAPON: u64 = 0x1AFD_2C98_310B_39A2;
const SET_PED_DROPS_WEAPONS_WHEN_DEAD: u64 = 0xE2E6_2E57_B895_18D3;
const GET_VEHICLE_ENGINE_HEALTH: u64 = 0xBC4D_DF7E_6F24_0053;
const GET_VEHICLE_BODY_HEALTH: u64 = 0x81CC_3E91_BDEE_C47A;
const SET_VEHICLE_ENGINE_ON: u64 = 0x3465_D187_49B3_05EB;
const SET_VEHICLE_FORWARD_SPEED: u64 = 0x60ED_0918_0606_D50B;
const SET_VEHICLE_DOOR_OPEN: u64 = 0x5B98_DBED_AAF3_1C6D;
const SET_VEHICLE_DOORS_SHUT: u64 = 0xA4EE_0DA5_5B00_329B;
const SET_VEHICLE_GRAVITY: u64 = 0x588A_DBCC_60B3_3179;
const SET_VEHICLE_TYRE_BURST: u64 = 0x7EBE_F0D1_E7E8_8C8D;
const SET_VEHICLE_TYRE_FIXED: u64 = 0xE96D_F8FD_94B9_3678;
const SET_ENTITY_MAX_SPEED: u64 = 0x9268_5101_D5F8_B3BF;
const SET_ENTITY_VELOCITY: u64 = 0x9169_2E90_E366_4484;
const SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x03D8_4ECC_9F9C_8B14;
const SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x6F1E_15F3_E06E_2BBB;
const SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0xC729_E2B5_0120_5689;
const SET_PED_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x20E1_0293_D13A_DD21;
const SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x5E3F_C767_85AA_9EBC;
const SET_ALL_RANDOM_PEDS_FLEE_THIS_FRAME: u64 = 0xD0E2_14F5_2A3E_6759;
/// (place (two slots), radius, what to clear): 0x0B5C0583 is the mask the scripts pass most; 0 clears nothing.
const CLEAR_AREA: u64 = 0x1588_2A4E_C477_D569;
const SET_ENTITY_CAN_BE_DAMAGED: u64 = 0x46F1_79E0_F2F9_2ADD;
const SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED: u64 = 0x17EE_ABE3_B407_ECE5;
const SET_VEHICLE_TYRES_CAN_BURST: u64 = 0xCAEF_901A_142F_5B16;
const SET_MAX_WANTED_LEVEL: u64 = 0x11DC_91E6_D75B_42D3;
const GET_MAX_WANTED_LEVEL: u64 = 0x1D48_67B5_2FB3_052E;
/// (the vehicle's reference, a multiplier): held each update.
const SET_VEHICLE_CHEAT_POWER_INCREASE: u64 = 0xAD41_E5E7_3182_066B;
/// (0 normal .. 3 none).
const SET_GRAVITY_LEVEL: u64 = 0x469B_4D71_49A5_CD26;
const FORCE_LIGHTNING_FLASH: u64 = 0xAEF0_5F7F_C962_4A4D;
/// (a place, a radius): blood and scorch marks.
const REMOVE_DECALS_IN_RANGE: u64 = 0xFD6F_D4BF_7921_A605;
/// (a place, a radius, two flags, where the ped's reference is written, four flags): a ped was found.
const GET_CLOSEST_PED: u64 = 0x5880_7E9B_3CC5_4789;
const TASK_FLEE_PED: u64 = 0x9202_8316_02BA_E8A5;
const TASK_COMBAT_PED: u64 = 0xF845_3B7B_0E99_1B7B;
const TASK_HANDS_UP: u64 = 0x8658_06EF_0D15_4CE6;
const TASK_COWER: u64 = 0x716F_71EA_C14E_0161;
const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0x9268_240B_6075_56B2;
const SET_PED_KEEP_TASK: u64 = 0xF043_FD10_68E2_C789;
const SET_ENTITY_AS_MISSION_ENTITY: u64 = 0xF7D1_A791_23E6_3D77;
/// (where the ped's reference is: the native clears it).
const DELETE_PED: u64 = 0x066C_9A3A_33F1_0EBF;
const IS_ENTITY_A_PED: u64 = 0xD225_B15A_307E_896E;
const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;
const GET_GAMEPLAY_CAM_COORD: u64 = 0xF467_A691_A6AC_DFDF;
/// (the rotation order, 2): pitch, roll, yaw.
const GET_GAMEPLAY_CAM_ROT: u64 = 0xA7D6_A859_FDAD_2D4A;
/// (from, to, what it hits, an entity it passes through, options): a probe's handle.
const START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE: u64 = 0x5CE1_AA79_C886_F927;
/// (the handle; where it writes hit, end, normal and the entity hit; a flag): 2 when done.
const GET_SHAPE_TEST_RESULT: u64 = 0xAEF7_04E2_1217_5383;
/// (a place, a type, a size, audible, invisible, camera shake).
const ADD_EXPLOSION: u64 = 0x6256_DACF_8290_A709;
/// (a place, how many flames, a flag, a size, a flag).
const START_SCRIPT_FIRE: u64 = 0xFBAF_C777_947C_9E81;
/// (an entity, collision, physics, a flag).
const SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6;
/// (an entity, a heading in radians).
const SET_ENTITY_HEADING: u64 = 0xBA3B_9AE4_30D4_63F9;
/// (an entity, 0 to 255, a flag).
const SET_ENTITY_ALPHA: u64 = 0xE261_8458_F208_96D4;
const RESET_ENTITY_ALPHA: u64 = 0xB886_2654_8BB4_610B;
const IS_ENTITY_IN_AIR: u64 = 0xB68D_FF49_7791_C813;
const IS_ENTITY_DEAD: u64 = 0x18AF_B445_82A4_E077;
const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;
/// (a place, where x and y are written, 0 to 1 across and down): the place is on the screen.
const GET_SCREEN_COORD_FROM_WORLD_COORD: u64 = 0x3374_F139_34AF_2850;
/// (an entity): metres a second.
const GET_ENTITY_SPEED: u64 = 0x5ACC_207E_0494_5AEF;
const CLEAR_AREA_MASK: u64 = 0x0B5C_0583;
const STOP_FIRE_IN_RANGE: u64 = 0x42BD_E8F7_24C7_0DB8;
const SET_CREATE_RANDOM_COPS: u64 = 0xFDB2_AC92_EFD1_974D;
const SET_RANDOM_TRAINS: u64 = 0x817D_5675_EEA9_3911;
const SET_RANDOM_BOATS: u64 = 0xB1C9_2478_0BB2_BB92;
const STOP_GAMEPLAY_CAM_SHAKING: u64 = 0x6F04_9A06_1F21_BC2D;
/// (the modifier name's [`joaat`], a blend time).
const SET_TRANSITION_TIMECYCLE_MODIFIER: u64 = 0x0B7E_27F3_006D_85F6;
const SET_TIMECYCLE_MODIFIER_STRENGTH: u64 = 0x3AB3_C0C8_0248_B363;
const CLEAR_TIMECYCLE_MODIFIER: u64 = 0x29CB_6E04_F1C0_B50D;
const ANIMPOSTFX_STOP_ALL: u64 = 0xB39B_02DE_99A9_F5F2;
const SKIP_RADIO_FORWARD: u64 = 0x71D1_63DA_9224_4226;
const IS_WAYPOINT_ACTIVE: u64 = 0x3954_A11B_DFD4_E440;
const GET_WAYPOINT_COORDS: u64 = 0x3C08_78C4_D64C_F2F8;
const SET_WAYPOINT_OFF: u64 = 0xFDF2_CBC6_0573_BE17;
/// The weather type Strong wind forces (HURRICANE: 28 m/s of wind, as the reference trainer measured).
const WEATHER_HURRICANE: u32 = 0x320D_0951;

/// The menu's colour filters: the timecycle modifiers the reference trainer gives the patch's presets (the first,
/// Off, clears it).
pub const FILTERS: [&str; 8] = [
    "",
    "MISSION_Prolgue_intro19",
    "TC_MOD_Volume_Test",
    "MISSION_Prolgue_intro24",
    "MISSION_Prolgue_intro18",
    "Game_MeditationEndFail_Dark",
    "Overlay_DroneDesat",
    "EquipmentNightVision_Dark",
];

/// The ammunition types the title's scripts pass (the reference trainer's list): infinite ammo raises them all.
const AMMO_TYPES: [u32; 17] = [
    0x743D_4F54, 0x0D05_319F, 0x6C7D_23B8, 0x9008_3D3B, 0x4C98_087B, 0xF84B_15C2, 0x6435_6159, 0x8328_416B, 0x57BD_498F,
    0x6AA1_343F, 0x6D31_94F3, 0x2144_350E, 0x5633_F9D5, 0x785B_097B, 0x7BCB_8955, 0x7EE6_CAA1, 0x9AAA_64AC,
];

/// The weapon collections the title's scripts give, most used first (the reference trainer's list without the
/// "LoadOut" key itself); the menu's Weapon loadout choice is an index into these. Only a few have names.
const LOADOUTS: [u32; 28] = [
    0xAFEF_2A99, 0x8DB3_5C42, 0xADBC_0C67, 0x9D55_58E1, 0x34C4_B39F, 0x8085_641C, 0xF2B9_74F6, 0x3B8F_078A,
    0x9311_DED4, 0x836B_DE17, 0x6741_638E, 0xA44F_E437, 0x514C_6E15, 0xAD84_84F0, 0xF522_A594, 0x1C4D_8EFB,
    0x7048_5B49, 0x73AE_481A, 0x4260_2354, 0xA0C8_8F2D, 0xB718_0766, 0xD770_8FAD, 0xEDB7_C986, 0x0CA7_21B8,
    0xC2BB_4AFA, 0xA56B_09F2, 0xF739_D07E, 0x8C64_6009,
];
/// "fists_or_knife": what Remove all weapons gives, there being no native that only takes them away.
const FISTS_OR_KNIFE: u32 = 0x9D55_58E1;

/// Menu toggles kept up on the title's thread while on (a bit each in [`KEEP`]), with the natives each needs.
const KEEPS: [(&str, &[u64]); 35] = [
    ("player.stamina", &[RESTORE_PED_STAMINA, GET_PED_MAX_STAMINA]),
    ("player.focus", &[CHARGE_SPECIAL_ABILITY]),
    ("player.invisible", &[SET_ENTITY_VISIBLE]),
    ("player.no_ragdoll", &[SET_PED_CAN_RAGDOLL]),
    ("player.fast_run", &[SET_PED_MOVE_RATE_OVERRIDE]),
    ("weapons.no_reload", &[SET_PED_INFINITE_AMMO_CLIP]),
    ("weapons.infinite_ammo", &[REFILL_AMMO_IN_CURRENT_PED_WEAPON, SET_PED_AMMO_BY_TYPE]),
    ("vehicle.god", &[GET_VEHICLE_PED_IS_USING, SET_ENTITY_INVINCIBLE]),
    ("vehicle.boost", &[GET_VEHICLE_PED_IS_USING, MODIFY_VEHICLE_TOP_SPEED]),
    ("vehicle.seatbelt", &[SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE]),
    ("player.keep_health", &[GET_ENTITY_HEALTH, GET_ENTITY_MAX_HEALTH, SET_ENTITY_HEALTH]),
    ("player.breath", &[SET_PED_MAX_TIME_UNDERWATER, SET_PED_MAX_TIME_IN_WATER]),
    ("player.ignored", &[SET_EVERYONE_IGNORE_PLAYER]),
    ("player.police_ignore", &[SET_POLICE_IGNORE_PLAYER]),
    ("player.no_gravity", &[SET_PED_GRAVITY]),
    ("player.freeze", &[FREEZE_ENTITY_POSITION]),
    ("weapons.keep_on_death", &[SET_PED_DROPS_WEAPONS_WHEN_DEAD]),
    ("vehicle.auto_repair", &[GET_VEHICLE_PED_IS_USING, GET_VEHICLE_ENGINE_HEALTH, GET_VEHICLE_BODY_HEALTH, SET_VEHICLE_FIXED]),
    ("vehicle.no_gravity", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_GRAVITY]),
    ("vehicle.invisible", &[GET_VEHICLE_PED_IS_USING, SET_ENTITY_VISIBLE]),
    ("vehicle.engine_off", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_ENGINE_ON]),
    (
        "world.no_traffic",
        &[
            SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
        ],
    ),
    ("world.no_peds", &[SET_PED_DENSITY_MULTIPLIER_THIS_FRAME, SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME]),
    ("world.no_police", &[SET_CREATE_RANDOM_COPS]),
    ("world.no_trains", &[SET_RANDOM_TRAINS]),
    ("world.no_boats", &[SET_RANDOM_BOATS]),
    ("world.flee", &[SET_ALL_RANDOM_PEDS_FLEE_THIS_FRAME]),
    ("misc.no_shake", &[STOP_GAMEPLAY_CAM_SHAKING]),
    ("misc.filter_keep", &[SET_TRANSITION_TIMECYCLE_MODIFIER, SET_TIMECYCLE_MODIFIER_STRENGTH]),
    ("vehicle.power", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_CHEAT_POWER_INCREASE]),
    (
        "weapons.impact",
        &[
            IS_PED_SHOOTING,
            GET_GAMEPLAY_CAM_COORD,
            GET_GAMEPLAY_CAM_ROT,
            GET_ENTITY_COORDS,
            START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
            GET_SHAPE_TEST_RESULT,
        ],
    ),
    (
        "player.noclip",
        &[
            GET_VEHICLE_PED_IS_USING,
            GET_ENTITY_COORDS,
            SET_ENTITY_COORDS,
            GET_GAMEPLAY_CAM_ROT,
            FREEZE_ENTITY_POSITION,
            SET_ENTITY_COLLISION,
            SET_ENTITY_HEADING,
        ],
    ),
    (
        "visuals.esp",
        &[GET_CLOSEST_PED, GET_ENTITY_COORDS, GET_SCREEN_COORD_FROM_WORLD_COORD, DOES_ENTITY_EXIST, IS_ENTITY_DEAD],
    ),
    ("visuals.speedometer", &[GET_VEHICLE_PED_IS_USING, GET_ENTITY_SPEED]),
    ("visuals.crosshair", &[]),
];
/// Kept toggles not saved in `trainer.ini`: set by a value of their own (a number or a choice, which is not saved),
/// or not to be on at once at a start (noclip).
const UNSAVED: [&str; 3] = ["vehicle.power", "weapons.impact", "player.noclip"];
/// The kept toggles whose natives hold for one frame only: given every update.
const EVERY_FRAME: [&str; 10] = [
    "player.fast_run",
    "world.no_traffic",
    "world.no_peds",
    "world.flee",
    "misc.no_shake",
    "vehicle.power",
    "weapons.impact",
    "player.noclip",
    "visuals.esp",
    "visuals.speedometer",
];

/// The bits of [`EVERY_FRAME`] in [`KEEP`].
fn frame_mask() -> u64 {
    static MASK: OnceLock<u64> = OnceLock::new();
    *MASK.get_or_init(|| EVERY_FRAME.iter().filter_map(|id| keep_index(id)).fold(0, |m, i| m | 1 << i))
}
/// How many updates apart the other kept toggles are given to the title again.
const KEEP_EVERY: u64 = 30;
/// One-shot menu actions done through natives, with the natives each needs.
const ACTS: [(&str, &[u64]); 41] = [
    ("vehicle.repair", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_FIXED]),
    ("vehicle.clean", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_DIRT_LEVEL]),
    ("vehicle.flip", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_ON_GROUND_PROPERLY]),
    ("weapons.loadout", &[GIVE_WEAPON_COLLECTION_TO_PED]),
    ("weapons.remove", &[GIVE_WEAPON_COLLECTION_TO_PED]),
    ("player.max_health", &[SET_PED_MAX_HEALTH, SET_ENTITY_HEALTH]),
    ("player.clean", &[CLEAR_PED_BLOOD_DAMAGE, CLEAR_PED_WETNESS, SET_PED_SWEAT]),
    ("player.extinguish", &[STOP_ENTITY_FIRE]),
    ("player.bring_second", &[VI_GET_SECONDARY_PLAYER_PED, GET_ENTITY_COORDS, GET_ENTITY_FORWARD_VECTOR, SET_ENTITY_COORDS]),
    ("player.move_rate", &[SET_PED_MOVE_RATE_OVERRIDE]),
    ("weapons.refill", &[REFILL_AMMO_IN_CURRENT_PED_WEAPON, SET_PED_AMMO_BY_TYPE]),
    ("weapons.drop", &[MAKE_PED_DROP_WEAPON]),
    ("vehicle.speed_burst", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_FORWARD_SPEED]),
    ("vehicle.stop", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_FORWARD_SPEED]),
    ("vehicle.open_doors", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_DOOR_OPEN]),
    ("vehicle.close_doors", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_DOORS_SHUT]),
    ("vehicle.burst_tyres", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_TYRE_BURST]),
    ("vehicle.fix_tyres", &[GET_VEHICLE_PED_IS_USING, SET_VEHICLE_TYRE_FIXED]),
    ("vehicle.launch", &[GET_VEHICLE_PED_IS_USING, SET_ENTITY_VELOCITY]),
    ("vehicle.extinguish", &[GET_VEHICLE_PED_IS_USING, STOP_ENTITY_FIRE]),
    ("vehicle.top_speed", &[GET_VEHICLE_PED_IS_USING, SET_ENTITY_MAX_SPEED]),
    ("world.clear_area", &[GET_ENTITY_COORDS, CLEAR_AREA]),
    ("world.stop_fires", &[GET_ENTITY_COORDS, STOP_FIRE_IN_RANGE]),
    ("misc.clear_fx", &[ANIMPOSTFX_STOP_ALL, CLEAR_TIMECYCLE_MODIFIER]),
    ("misc.radio_next", &[SKIP_RADIO_FORWARD]),
    ("misc.filter", &[SET_TRANSITION_TIMECYCLE_MODIFIER, SET_TIMECYCLE_MODIFIER_STRENGTH, CLEAR_TIMECYCLE_MODIFIER]),
    ("misc.filter_strength", &[SET_TIMECYCLE_MODIFIER_STRENGTH]),
    ("teleport.waypoint", &[IS_WAYPOINT_ACTIVE, GET_WAYPOINT_COORDS, GET_ENTITY_COORDS, SET_ENTITY_COORDS]),
    ("teleport.clear_waypoint", &[SET_WAYPOINT_OFF]),
    ("teleport.undo", &[GET_ENTITY_COORDS, SET_ENTITY_COORDS]),
    ("world.gravity", &[SET_GRAVITY_LEVEL]),
    ("world.lightning", &[FORCE_LIGHTNING_FLASH]),
    ("world.clean", &[GET_ENTITY_COORDS, REMOVE_DECALS_IN_RANGE]),
    ("npc.flee", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, TASK_FLEE_PED]),
    ("npc.attack", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, TASK_COMBAT_PED]),
    ("npc.hands_up", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, TASK_HANDS_UP]),
    ("npc.cower", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, TASK_COWER]),
    ("npc.freeze", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, FREEZE_ENTITY_POSITION]),
    ("npc.unfreeze", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, FREEZE_ENTITY_POSITION]),
    ("npc.kill", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, SET_ENTITY_HEALTH]),
    ("npc.delete", &[GET_ENTITY_COORDS, GET_CLOSEST_PED, SET_ENTITY_AS_MISSION_ENTITY, DELETE_PED]),
];
/// How far around the player Clear area and Put out fires reach, in metres.
const AREA_RADIUS: f32 = 50.0;
/// How far the Nearby person page looks for someone, in metres.
const NEAR_RADIUS: f32 = 30.0;
/// The fewest updates between two impacts of the impact rounds (an automatic weapon shoots every update).
const IMPACT_GAP: u64 = 6;
/// An explosion or fire no nearer the player than this, in metres.
const IMPACT_CLEAR: f32 = 4.0;
/// Noclip's speed, in metres a second (Shift: four times).
const NOCLIP_SPEED: f32 = 10.0;
/// How far ESP looks, in metres, and how many it marks at most.
const ESP_RANGE: f32 = 120.0;
const ESP_MAX: usize = 32;
/// How many updates apart ESP looks for people again (it moves its marks every other update).
const ESP_SCAN_EVERY: u64 = 15;

/// The menu's impact rounds: what a shot does where it lands (the first, Off, nothing).
pub const IMPACTS: [&str; 5] = ["Off", "Explosive", "Fire", "Teleport", "One-hit kill"];
/// The menu's world gravity levels, SET_GRAVITY_LEVEL's 0 to 3.
pub const GRAVITIES: [&str; 4] = ["Normal", "Low", "Very low", "None"];

/// A place as a native takes it: four packed floats (the fourth 0) in two slots.
fn vec_slots(v: [f32; 3]) -> [u64; 2] {
    [u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32, u64::from(v[2].to_bits())]
}

/// A place a native gave back in two slots.
fn slots_vec(out: [u64; 4]) -> [f32; 3] {
    [out[0] as u32, (out[0] >> 32) as u32, out[1] as u32].map(f32::from_bits)
}

/// Two slots a native writes through a pointer (an entity's reference, a place), aligned as the title's vectors.
#[derive(Clone, Copy, Default)]
#[repr(C, align(16))]
struct Slots2([u64; 2]);

impl Slots2 {
    /// The address a native is given to write through.
    fn address(&mut self) -> u64 {
        self as *mut Slots2 as u64
    }
}

/// Remembers where the player was before a teleport, for Undo teleport.
fn remember_spot(here: [f32; 3]) {
    *LAST_SPOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(here);
}

/// The direction a camera rotation (pitch, roll, yaw; in degrees or radians) looks along.
fn aim_direction(rot: [f32; 3], degrees: bool) -> [f32; 3] {
    let k = if degrees { std::f32::consts::PI / 180.0 } else { 1.0 };
    let (pitch, yaw) = (rot[0] * k, rot[2] * k);
    [-yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin()]
}

/// Noclip's keys: forward, right and up (each -1, 0 or 1) and fast (1 or 0), with the title's window in front and
/// Alt up (Alt with W, S, A, D moves the menu).
fn noclip_keys() -> [f32; 4] {
    use larp_menu::poll::{down, focused};
    const VK_SHIFT: u8 = 0x10;
    const VK_CONTROL: u8 = 0x11;
    const VK_MENU: u8 = 0x12;
    const VK_SPACE: u8 = 0x20;
    if !focused() || down(VK_MENU) {
        return [0.0; 4];
    }
    let key = |vk: u8| if down(vk) { 1.0 } else { 0.0 };
    let either = |a: u8, b: u8| if down(a) || down(b) { 1.0 } else { 0.0 };
    [
        key(b'W') - key(b'S'),
        key(b'D') - key(b'A'),
        either(VK_SPACE, b'E') - either(VK_CONTROL, b'Q'),
        key(VK_SHIFT),
    ]
}

/// Where noclip goes next: along the camera's aim forward, along its right sideways (level), straight up and down.
fn noclip_step(pos: [f32; 3], aim: [f32; 3], yaw: f32, [fwd, side, up]: [f32; 3], step: f32) -> [f32; 3] {
    let right = [yaw.cos(), yaw.sin(), 0.0];
    [
        pos[0] + (aim[0] * fwd + right[0] * side) * step,
        pos[1] + (aim[1] * fwd + right[1] * side) * step,
        pos[2] + (aim[2] * fwd + up) * step,
    ]
}

/// Where ESP asks for the nearest person, and how far around each: the player's place, eight places 25 m out and
/// twelve 70 m out (each closest-ped call finds one).
fn esp_samples(here: [f32; 3]) -> Vec<([f32; 3], f32)> {
    let ring = |n: usize, out: f32, radius: f32| {
        (0..n).map(move |i| {
            let a = i as f32 * std::f32::consts::TAU / n as f32;
            ([here[0] + a.cos() * out, here[1] + a.sin() * out, here[2]], radius)
        })
    };
    std::iter::once((here, 15.0)).chain(ring(8, 25.0, 15.0)).chain(ring(12, 70.0, 25.0)).collect()
}

/// Starts (once) the thread that draws ESP, the crosshair and the speedometer onto the overlay, twenty times a
/// second while any is on: the painting is that thread's, never the title's.
fn overlay_thread() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("larp-trainer-overlay".into()).spawn(|| {
            let mut shown = false;
            loop {
                std::thread::sleep(Duration::from_millis(50));
                let kept = KEEP.load(Ordering::Relaxed);
                let on = |id: &str| keep_index(id).is_some_and(|i| kept & 1 << i != 0);
                let (esp, crosshair, speed) = (on("visuals.esp"), on("visuals.crosshair"), on("visuals.speedometer"));
                if !(esp || crosshair || speed) {
                    if std::mem::take(&mut shown) {
                        larp_menu::overlay::publish_from(larp_menu::overlay::Source::Trainer, &[]);
                    }
                    continue;
                }
                let width = 1080.0 * larp_menu::poll::window_aspect().unwrap_or(16.0 / 9.0);
                let marks = if esp { MARKS.lock().unwrap_or_else(|e| e.into_inner()).clone() } else { Vec::new() };
                let speed = if speed { f32::from_bits(SPEED.load(Ordering::Relaxed)) } else { f32::NAN };
                larp_menu::overlay::publish_from(
                    larp_menu::overlay::Source::Trainer,
                    &overlay_cmds(width, &marks, crosshair, speed),
                );
                shown = true;
            }
        });
        if let Err(why) = spawned {
            log(&format!("the trainer's overlay thread did not start: {why}"));
        }
    });
}

/// What the trainer draws, in pixels of a 1080-line picture `width` wide: a box and the distance for each ESP mark,
/// a crosshair at the middle, the speed (m/s; NaN for none) at the bottom right.
fn overlay_cmds(width: f32, marks: &[Mark], crosshair: bool, speed: f32) -> Vec<larp_menu::overlay::Cmd> {
    use larp_menu::overlay::Cmd;
    const LINE: [u8; 4] = [255, 214, 64, 230];
    const WHITE: [u8; 4] = [255, 255, 255, 230];
    let mut cmds = Vec::new();
    for m in marks {
        let (top, bottom) = (m.top[1] * 1080.0, m.bottom[1] * 1080.0);
        let h = (bottom - top).abs().max(6.0);
        let w = h * 0.45;
        let (x, y) = ((m.top[0] + m.bottom[0]) * 0.5 * width - w * 0.5, top.min(bottom));
        for (rx, ry, rw, rh) in [(x, y, w, 2.0), (x, y + h - 2.0, w, 2.0), (x, y, 2.0, h), (x + w - 2.0, y, 2.0, h)] {
            cmds.push(Cmd::Rect { x: rx, y: ry, w: rw, h: rh, colour: LINE });
        }
        cmds.push(Cmd::Text { x, y: y + h + 2.0, text: format!("{:.0} m", m.metres), size: 16.0, colour: LINE });
    }
    if crosshair {
        let c = width * 0.5;
        cmds.push(Cmd::Rect { x: c - 9.0, y: 539.0, w: 18.0, h: 2.0, colour: WHITE });
        cmds.push(Cmd::Rect { x: c - 1.0, y: 531.0, w: 2.0, h: 18.0, colour: WHITE });
    }
    if speed.is_finite() {
        cmds.push(Cmd::Text {
            x: width - 300.0,
            y: 960.0,
            text: format!("{:.0} km/h  {:.0} mph", speed * 3.6, speed * 2.237),
            size: 34.0,
            colour: WHITE,
        });
    }
    cmds
}


/// A float a native gave back in its first slot.
fn slot_float(out: [u64; 4]) -> f32 {
    f32::from_bits(out[0] as u32)
}

/// A float argument's slot.
fn float_slot(v: f32) -> u64 {
    u64::from(v.to_bits())
}

/// The most argument slots a native call passes.
const NATIVE_SLOTS: usize = 32;

/// A native's call context as its handler reads it ([`natives`]): the argument slots, where the results go, and the
/// argument count (a negative one sends the handler down its error block); room after it for fields some handlers
/// may use. After kylepelham/El1xr's `modmenu/natives.rs` (GPL-3.0).
#[repr(C)]
struct CallContext {
    args: *mut u64,
    ret: *mut u64,
    count: i32,
    rest: [u32; 23],
}

/// Argument or result slots, 16-byte aligned: a vector is four packed floats in two slots, which a handler may move
/// with aligned loads and stores.
#[repr(C, align(16))]
struct Slots([u64; NATIVE_SLOTS]);

/// Calls the native handler at `entry` with `args` (at most [`NATIVE_SLOTS`]); its first four result slots.
///
/// # Safety
/// `entry` is a native handler of the title ([`natives::scan`]), called on a title thread with the arguments that
/// native takes.
unsafe fn call_native(entry: usize, args: &[u64]) -> [u64; 4] {
    let mut slots = Slots([0; NATIVE_SLOTS]);
    let n = args.len().min(NATIVE_SLOTS);
    slots.0[..n].copy_from_slice(&args[..n]);
    let mut ret = Slots([0; NATIVE_SLOTS]);
    let mut context = CallContext { args: slots.0.as_mut_ptr(), ret: ret.0.as_mut_ptr(), count: n as i32, rest: [0; 23] };
    // SAFETY: the caller's contract: a handler, which takes one call context.
    let handler: unsafe extern "win64" fn(*mut CallContext) = unsafe { std::mem::transmute(entry) };
    // SAFETY: as above; the context and its slots live through the call.
    unsafe { handler(&mut context) };
    [ret.0[0], ret.0[1], ret.0[2], ret.0[3]]
}

/// Where a vehicle cheat's handler at `at` calls, if it is one: `sub rsp, 28h; mov rcx, imm64` (the model's key),
/// then `call rel32` (`code` from `at` on, 19 bytes or more).
fn spawn_call_target(code: &[u8], at: usize) -> Option<usize> {
    let code = code.get(..19)?;
    if code[..6] != [0x48, 0x83, 0xEC, 0x28, 0x48, 0xB9] || code[14] != 0xE8 {
        return None;
    }
    let rel = i32::from_le_bytes(code[15..19].try_into().ok()?);
    (at + 19).checked_add_signed(rel as isize)
}

/// The names the menu's weather choices are looked up by in the title's table of weather types (which holds
/// the hashes of its types' names, loaded from the title's data), in the order of the menu's list.
pub const WEATHER_NAMES: [&str; 9] = [
    "EXTRASUNNY",
    "CLEAR",
    "CLOUDS",
    "OVERCAST",
    "FOGGY",
    "RAIN",
    "THUNDER",
    "SMOG",
    "WINDY",
];

/// The menu's vehicle items, in the order of the title's nine vehicle cheats (7 to 15). Which vehicle each
/// cheat holds is not known: the labels are the menu's, the order is the table's.
const SPAWNS: [&str; 9] = [
    "spawn.sports",
    "spawn.super",
    "spawn.muscle",
    "spawn.suv",
    "spawn.offroad",
    "spawn.bike",
    "spawn.boat",
    "spawn.heli",
    "spawn.plane",
];
/// The title's cheat for health and armour, and the first of its vehicle cheats.
const CHEAT_HEALTH: u32 = 2;
const CHEAT_VEHICLES: u32 = 7;

/// Where an index is in a list of hashes.
fn index_of(hashes: &[u32], hash: u32) -> Option<usize> {
    hashes.iter().position(|h| *h == hash)
}

/// One command of `LARP_GAME_ACTIONS_RUN`. A weather name is given back as text: only the running title has
/// the table it is looked up in.
#[derive(Debug, PartialEq)]
enum Command {
    Do(Request),
    WeatherNamed(String),
}

fn parse_command(text: &str) -> Result<Command, String> {
    let mut words = text.split_whitespace();
    let name = words.next().ok_or("an empty command")?;
    let rest: Vec<&str> = words.collect();
    let int = |i: usize| -> Result<i32, String> {
        let word = rest.get(i).ok_or_else(|| format!("{name}: a number is missing"))?;
        word.parse::<i32>().map_err(|_| format!("{name}: {word} is not a number"))
    };
    let float = |i: usize| -> Result<f32, String> {
        let word = rest.get(i).ok_or_else(|| format!("{name}: a number is missing"))?;
        word.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{name}: {word} is not a number"))
    };
    Ok(Command::Do(match name {
        "info" => Request::Info,
        "cheat" => Request::Cheat(u32::try_from(int(0)?).map_err(|_| "cheat: a number from 0 on")?),
        "wanted" => Request::Wanted(int(0)?),
        "time" => Request::Time {
            hour: int(0)?,
            minute: if rest.len() > 1 { int(1)? } else { 0 },
            second: if rest.len() > 2 { int(2)? } else { 0 },
        },
        "hours" => Request::Hours(int(0)?),
        "pause" => Request::ClockPaused(int(0)? != 0),
        "weather" => match rest.first().copied() {
            Some("free") => Request::WeatherFree,
            Some("freeze") => Request::WeatherFreeze,
            Some(word) => match word.parse::<u32>() {
                Ok(index) => Request::Weather(index),
                Err(_) => return Ok(Command::WeatherNamed(word.to_owned())),
            },
            None => return Err("weather: a type's number or name, or free".into()),
        },
        "nudge" => Request::Warp {
            to: [float(0)?, float(1)?, float(2)?],
            relative: true,
            frames: if rest.len() > 3 { int(3)?.clamp(1, 600) as u32 } else { 30 },
        },
        "spawn" => {
            let word = rest.first().ok_or("spawn: a model's name or 0x key")?;
            Request::Spawn(match word.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).map_err(|_| format!("spawn: {word} is not a key"))?,
                None => model_key(word),
            })
        }
        "god" => Request::God(int(0)? != 0),
        "teleport" => Request::Teleport { to: [float(0)?, float(1)?, float(2)?] },
        "lift" => Request::Lift(float(0)?),
        "native" => {
            let slot = |word: &str| -> Result<u64, String> {
                match word.strip_prefix("0x") {
                    Some(hex) => u64::from_str_radix(hex, 16).ok(),
                    None => word.parse::<i64>().ok().map(|v| v as u64),
                }
                .ok_or_else(|| format!("native: {word} is not a number"))
            };
            let hash = rest.first().ok_or("native: a hash (0x...) and its arguments")?;
            if !hash.starts_with("0x") {
                return Err(format!("native: {hash} is not a 0x hash"));
            }
            let args = rest[1..].iter().map(|w| slot(w)).collect::<Result<Vec<u64>, String>>()?;
            if args.len() > NATIVE_SLOTS {
                return Err(format!("native: at most {NATIVE_SLOTS} arguments"));
            }
            Request::Native { hash: slot(hash)?, args }
        }
        _ => return Err(format!("{name}: not a command")),
    }))
}

/// `LARP_GAME_ACTIONS_RUN`: `<seconds>:<command>` parts between `;`, in the order given.
fn parse_script(text: &str) -> Result<Vec<(f32, Command)>, String> {
    text.split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (at, command) = part.split_once(':').ok_or_else(|| format!("{part}: expected <seconds>:<command>"))?;
            let at = at.trim().parse::<f32>().ok().filter(|s| s.is_finite() && *s >= 0.0);
            Ok((at.ok_or_else(|| format!("{part}: the seconds do not read"))?, parse_command(command)?))
        })
        .collect()
}

fn valid_time(hour: i32, minute: i32, second: i32) -> bool {
    (0..24).contains(&hour) && (0..60).contains(&minute) && (0..60).contains(&second)
}

fn out_dir() -> PathBuf {
    std::env::temp_dir().join("larp-actions")
}

/// A line for the console and the log file.
fn log(line: &str) {
    use std::io::Write as _;
    eprintln!("FloridaMan: game actions: {line}");
    let dir = out_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log.txt")) {
        let _ = writeln!(file, "{line}");
    }
}

fn thread_id() -> u64 {
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: a call without arguments or conditions.
    u64::from(unsafe { GetCurrentThreadId() })
}

/// The PC's local hour, minute and second.
fn local_time() -> (i32, i32, i32) {
    unsafe extern "system" {
        fn GetLocalTime(time: *mut [u16; 8]);
    }
    let mut time = [0u16; 8];
    // SAFETY: fills the eight words of a SYSTEMTIME.
    unsafe { GetLocalTime(&mut time) };
    (i32::from(time[4]), i32::from(time[5]), i32::from(time[6]))
}

fn read_u32(address: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem::read(address, &mut b).then(|| u32::from_le_bytes(b))
}

/// Three floats at `address`, when they are numbers of a place in a world.
fn read_vector(address: usize) -> Option<[f32; 3]> {
    let b = mem::read_vec(address, 12)?;
    let v: [f32; 3] = std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()));
    v.iter().all(|c| c.is_finite() && c.abs() < 1.0e6).then_some(v)
}

/// What the weather state holds.
struct Weather {
    hashes: Vec<u32>,
    prev: u32,
    next: u32,
    forced: u32,
}

const CHEAT_SITES: &[Site] = &[Site::CheatDispatch, Site::CheatTable, Site::PlayerPed];
const WANTED_SITES: &[Site] = &[Site::WantedSet, Site::WantedGet, Site::WantedLevelAt, Site::PlayerPed];
const CLOCK_SITES: &[Site] = &[Site::ClockSet, Site::ClockTime];
const PAUSE_SITES: &[Site] = &[Site::ClockPaused];
const WEATHER_SITES: &[Site] = &[
    Site::WeatherForce,
    Site::WeatherClear,
    Site::Weather,
    Site::WeatherPrev,
    Site::WeatherNext,
    Site::WeatherForced,
    Site::WeatherTypes,
];

impl Game {
    /// The site's address in this run.
    fn at(&self, site: Site) -> Option<usize> {
        self.sites.get(site).map(|rva| self.base + rva)
    }

    /// The player's ped, when there is one.
    fn ped(&self) -> Option<usize> {
        let ped = mem::read_u64(self.at(Site::PlayerPed)?)? as usize;
        (ped > 0x10000).then_some(ped)
    }

    fn position(&self) -> Option<[f32; 3]> {
        read_vector(self.ped()? + places::ENTITY_POSITION_AT)
    }

    fn forward(&self) -> Option<[f32; 3]> {
        read_vector(self.ped()? + places::ENTITY_FORWARD_AT)
    }

    /// Hour, minute, second.
    fn clock(&self) -> Option<(i32, i32, i32)> {
        let b = mem::read_vec(self.at(Site::ClockTime)?, 12)?;
        let n = |i: usize| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        valid_time(n(0), n(1), n(2)).then(|| (n(0), n(1), n(2)))
    }

    fn weather(&self) -> Option<Weather> {
        let count = read_u32(self.at(Site::Weather)?)? as usize;
        let types = mem::read_u64(self.at(Site::WeatherTypes)?)? as usize;
        // A table that is not loaded yet, or is not one.
        if count == 0 || count > 256 || types < 0x10000 {
            return None;
        }
        let hashes = (0..count)
            .map(|i| read_u32(types + i * places::WEATHER_TYPE_STRIDE))
            .collect::<Option<Vec<u32>>>()?;
        Some(Weather {
            hashes,
            prev: read_u32(self.at(Site::WeatherPrev)?)?,
            next: read_u32(self.at(Site::WeatherNext)?)?,
            forced: read_u32(self.at(Site::WeatherForced)?)?,
        })
    }

    /// Whether what `sites` name was found and the title's update runs.
    fn ready(&self, sites: &[Site], needs_player: bool) -> Result<(), String> {
        if BROKEN.load(Ordering::Relaxed) {
            return Err("Stopped: the runtime's own work in the title failed once (see the log).".into());
        }
        if !self.sites.has(sites) {
            return Err("Not in this executable: the title's code for it was not found (another build).".into());
        }
        if FRAMES.load(Ordering::Relaxed) == 0 {
            return Err("Not yet: the title's update has not run (still loading).".into());
        }
        if needs_player && self.ped().is_none() {
            return Err("Not yet: there is no player in the world.".into());
        }
        Ok(())
    }

    /// The wanted level of the ped at `ped`.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn wanted_level(&self, ped: usize) -> Option<i32> {
        let get: unsafe extern "win64" fn(u32) -> usize =
            // SAFETY: the address of the title's function, found by its pattern.
            unsafe { std::mem::transmute(self.at(Site::WantedGet)?) };
        let id = read_u32(ped + places::ENTITY_ID_AT)?;
        // SAFETY: the title's own lookup, called as the title's wanted-level function calls it.
        let state = unsafe { get(id) };
        if state < 0x10000 {
            return None;
        }
        read_u32(state + self.sites.get(Site::WantedLevelAt)?).map(|level| level as i32)
    }

    /// Does one request.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn perform(&self, request: &Request, frame: u64) -> Result<String, String> {
        let missing = "the title's code for it was not found";
        match *request {
            Request::Cheat(number) => {
                if number >= places::CHEATS {
                    return Err(format!("cheat {number}: the title's table has {} cheats", places::CHEATS));
                }
                let (Some(dispatch), Some(table)) = (self.at(Site::CheatDispatch), self.at(Site::CheatTable)) else {
                    return Err(missing.into());
                };
                // The table's entry is a function of the title, or the table is not what it was taken for.
                let handler = mem::read_u64(table + number as usize * 8).unwrap_or(0) as usize;
                if !(self.base..self.base + self.size).contains(&handler) {
                    return Err(format!("cheat {number}: the table's entry is not code of the title"));
                }
                let dispatch: unsafe extern "win64" fn(*const u32) =
                    // SAFETY: the address of the title's dispatcher, found by its pattern.
                    unsafe { std::mem::transmute(dispatch) };
                // SAFETY: what the title does with a typed cheat: the dispatcher with the cheat's number.
                unsafe { dispatch(&number) };
                Ok(format!("cheat {number} run by the title"))
            }
            Request::Wanted(level) => {
                let level = level.clamp(0, 6);
                let ped = self.ped().ok_or("no player")?;
                let Some(set) = self.at(Site::WantedSet) else { return Err(missing.into()) };
                // SAFETY: forwarded from this function's contract.
                let now = unsafe { self.wanted_level(ped) }.ok_or("the player has no wanted state")?;
                if now == level {
                    return Ok(format!("wanted level already {level}"));
                }
                let set: unsafe extern "win64" fn(usize, i32, u32, u32, u32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(set) };
                // The flags the title's own two cheats pass: (0, 1, 1) to raise, (1, 1, 1) to lower.
                // SAFETY: the title's function with the player's ped, as its cheats call it.
                unsafe { set(ped, level, u32::from(level < now), 1, 1) };
                // Cleared, the HUD kept its stars (run d179): the native that resets the ped's wanted state too.
                if level == 0 && self.natives.find(CLEAR_PLAYER_WANTED_LEVEL).is_some() {
                    // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments, and
                    // CLEAR_PLAYER_WANTED_LEVEL the reference's two slots.
                    if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                        && me[0] != 0
                    {
                        let _ = unsafe { self.native(CLEAR_PLAYER_WANTED_LEVEL, &[me[0], me[1]]) };
                    }
                }
                // SAFETY: forwarded from this function's contract.
                let after = unsafe { self.wanted_level(ped) }.unwrap_or(-1);
                WANTED.store(after, Ordering::Relaxed);
                Ok(format!("wanted level {now} -> {level} asked, now {after}"))
            }
            Request::Time { hour, minute, second } => {
                if !valid_time(hour, minute, second) {
                    return Err(format!("{hour}:{minute}:{second} is not a time of day"));
                }
                let Some(set) = self.at(Site::ClockSet) else { return Err(missing.into()) };
                let before = self.clock();
                let set: unsafe extern "win64" fn(i32, i32, i32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(set) };
                // SAFETY: the title's own setter of the time of day, three numbers in range.
                unsafe { set(hour, minute, second) };
                Ok(format!("time {before:?} -> {:?}", self.clock()))
            }
            Request::Hour(hour) => {
                let (_, minute, _) = self.clock().ok_or("the clock does not read")?;
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Time { hour, minute, second: 0 }, frame) }
            }
            Request::Hours(by) => {
                let (hour, minute, second) = self.clock().ok_or("the clock does not read")?;
                let hour = (hour + by).rem_euclid(24);
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Time { hour, minute, second }, frame) }
            }
            Request::ClockPaused(paused) => {
                let at = self.at(Site::ClockPaused).ok_or(missing)?;
                // The title's own setter is this one store.
                if !mem::write(at, &[u8::from(paused)]) {
                    return Err("the clock's switch could not be written".into());
                }
                Ok(format!("clock {}", if paused { "stopped" } else { "running" }))
            }
            Request::Weather(index) => {
                let weather = self.weather().ok_or("the weather table does not read")?;
                if index as usize >= weather.hashes.len() {
                    return Err(format!("weather {index}: the title has {} types", weather.hashes.len()));
                }
                let Some(force) = self.at(Site::WeatherForce) else { return Err(missing.into()) };
                let force: unsafe extern "win64" fn(u32, u32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(force) };
                // SAFETY: the title's own function, with a type index below its count and no flag.
                unsafe { force(index, 0) };
                let after = self.weather().map(|w| (w.prev, w.next, w.forced as i32));
                Ok(format!("weather type {index} forced (was {} -> {}), now {after:?}", weather.prev, weather.next))
            }
            Request::WeatherFreeze => {
                let weather = self.weather().ok_or("the weather table does not read")?;
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Weather(weather.next), frame) }
            }
            Request::WeatherFree => {
                let Some(clear) = self.at(Site::WeatherClear) else { return Err(missing.into()) };
                let clear: unsafe extern "win64" fn() =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(clear) };
                // SAFETY: the title's own function, which takes nothing.
                unsafe { clear() };
                Ok("weather runs again".into())
            }
            Request::Warp { to, relative, frames } => {
                if !warp_allowed() {
                    return Err("moving the ped is an experiment: LARP_GAME_ACTIONS_WARP=1 allows it".into());
                }
                let here = self.position().ok_or("no player")?;
                let to = if relative { [here[0] + to[0], here[1] + to[1], here[2] + to[2]] } else { to };
                *WARP.lock().unwrap_or_else(|e| e.into_inner()) = Some((to, frames.max(1)));
                Ok(format!("ped at {here:?}: its position is written as {to:?} for {frames} frames"))
            }
            Request::Spawn(key) => {
                self.ped().ok_or("no player")?;
                let spawn = self.spawn_function()?;
                let call: unsafe extern "win64" fn(u64) =
                    // SAFETY: the function the title's vehicle cheats call, taken from their code.
                    unsafe { std::mem::transmute(spawn) };
                // SAFETY: what the title's vehicle cheats do on this thread: the spawn with a model's key.
                unsafe { call(key) };
                Ok(format!("vehicle {key:#018x} asked of the title's spawn (+{:#x})", spawn - self.base))
            }
            Request::God(on) => {
                GOD.store(on, Ordering::Relaxed);
                GOD_AT.store(frame, Ordering::Relaxed);
                // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // SAFETY: as above; SET_ENTITY_INVINCIBLE with the reference's two slots and on or off.
                unsafe { self.native(SET_ENTITY_INVINCIBLE, &[me[0], me[1], u64::from(on)]) }?;
                // Optional: an executable without it keeps the invincibility alone.
                // SAFETY: as above; the reference and whether it can be damaged.
                let _ = unsafe { self.native(SET_ENTITY_CAN_BE_DAMAGED, &[me[0], me[1], u64::from(!on)]) };
                Ok(format!("god mode {} (the player's reference {:#x} {:#x})", if on { "on" } else { "off" }, me[0], me[1]))
            }
            Request::Teleport { to } => {
                // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                let [x, y, z] = to.map(f32::to_bits);
                let place = [u64::from(x) | u64::from(y) << 32, u64::from(z)];
                // (true, false, false, false, -1.0) as the reference trainer passes them: with the first flag false
                // the native ends the ped's tasks, and repeated quickly that faulted in the title's task teardown.
                // SAFETY: forwarded from this function's contract.
                if let Some(here) = unsafe { self.world_position() } {
                    remember_spot(here);
                }
                // SAFETY: as above; SET_ENTITY_COORDS with its nine slots.
                unsafe { self.native(SET_ENTITY_COORDS, &[me[0], me[1], place[0], place[1], 1, 0, 0, 0, float_slot(-1.0)]) }?;
                // SAFETY: forwarded from this function's contract.
                let world = unsafe { self.world_position() };
                Ok(format!(
                    "the player set at ({:.1}, {:.1}, {:.1}); now at {world:?} in the world ({:?} as the ped keeps it)",
                    to[0],
                    to[1],
                    to[2],
                    self.position()
                ))
            }
            Request::Lift(by) => {
                // SAFETY: forwarded from this function's contract.
                let [x, y, z] = unsafe { self.world_position() }.ok_or("the player's place in the world does not read")?;
                // SAFETY: as above.
                unsafe { self.perform(&Request::Teleport { to: [x, y, z + by] }, frame) }
            }
            Request::Keep { index, on } => {
                // SAFETY: forwarded from this function's contract.
                unsafe { self.keep(index, on) }?;
                Ok(format!("{} {}", KEEPS[index].0, if on { "on" } else { "off" }))
            }
            Request::Act { id, arg } => {
                // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
                let me = unsafe { self.me() }?;
                let car = || -> Result<[u64; 2], String> {
                    // SAFETY: as above.
                    unsafe { self.vehicle(me) }.ok_or_else(|| "the player is not in a vehicle".to_owned())
                };
                // SAFETY (each call): as above, with the native's arguments in the reference trainer's form.
                match id {
                    "vehicle.repair" => unsafe { self.native(SET_VEHICLE_FIXED, &car()?) }?,
                    "vehicle.clean" => {
                        let [a, b] = car()?;
                        unsafe { self.native(SET_VEHICLE_DIRT_LEVEL, &[a, b, float_slot(0.0)]) }?
                    }
                    "vehicle.flip" => {
                        let [a, b] = car()?;
                        unsafe { self.native(SET_VEHICLE_ON_GROUND_PROPERLY, &[a, b, 1, 0, 0]) }?
                    }
                    "weapons.loadout" | "weapons.remove" => unsafe {
                        self.native(GIVE_WEAPON_COLLECTION_TO_PED, &[me[0], me[1], arg, LOADOUT_KEY])
                    }?,
                    "player.max_health" => {
                        unsafe { self.native(SET_PED_MAX_HEALTH, &[me[0], me[1], 200]) }?;
                        unsafe { self.native(SET_ENTITY_HEALTH, &[me[0], me[1], 200, 0, 0, 0, 0]) }?
                    }
                    "player.clean" => {
                        unsafe { self.native(CLEAR_PED_BLOOD_DAMAGE, &me) }?;
                        unsafe { self.native(CLEAR_PED_WETNESS, &me) }?;
                        unsafe { self.native(SET_PED_SWEAT, &[me[0], me[1], float_slot(0.0)]) }?
                    }
                    "player.extinguish" => unsafe { self.native(STOP_ENTITY_FIRE, &[me[0], me[1], 0, 1]) }?,
                    "player.bring_second" => {
                        let other = unsafe { self.native(VI_GET_SECONDARY_PLAYER_PED, &[]) }?;
                        if other[0] == 0 || [other[0], other[1]] == me {
                            return Err("no second character ped".into());
                        }
                        let here = unsafe { self.world_position() }.ok_or("the player's place does not read")?;
                        let ahead = slots_vec(unsafe { self.native(GET_ENTITY_FORWARD_VECTOR, &me) }?);
                        let to = vec_slots([here[0] + ahead[0] * 3.0, here[1] + ahead[1] * 3.0, here[2]]);
                        unsafe { self.native(SET_ENTITY_COORDS, &[other[0], other[1], to[0], to[1], 1, 0, 0, 0, float_slot(-1.0)]) }?
                    }
                    "weapons.refill" => {
                        unsafe { self.keep(keep_index("weapons.infinite_ammo").unwrap_or(0), true) }?;
                        [0; 4]
                    }
                    "weapons.drop" => unsafe { self.native(MAKE_PED_DROP_WEAPON, &[me[0], me[1], 1, 0, 0, 0]) }?,
                    "vehicle.speed_burst" | "vehicle.stop" => {
                        let [a, b] = car()?;
                        let speed = if id == "vehicle.stop" { 0.0 } else { 40.0 };
                        unsafe { self.native(SET_VEHICLE_FORWARD_SPEED, &[a, b, float_slot(speed), 0]) }?
                    }
                    "vehicle.open_doors" => {
                        let [a, b] = car()?;
                        for door in 0..6 {
                            unsafe { self.native(SET_VEHICLE_DOOR_OPEN, &[a, b, door, 0, 1]) }?;
                        }
                        [0; 4]
                    }
                    "vehicle.close_doors" => {
                        let [a, b] = car()?;
                        unsafe { self.native(SET_VEHICLE_DOORS_SHUT, &[a, b, 1]) }?
                    }
                    "vehicle.burst_tyres" | "vehicle.fix_tyres" => {
                        let [a, b] = car()?;
                        for tyre in 0..8 {
                            if id == "vehicle.fix_tyres" {
                                unsafe { self.native(SET_VEHICLE_TYRE_FIXED, &[a, b, tyre]) }?;
                            } else {
                                unsafe { self.native(SET_VEHICLE_TYRE_BURST, &[a, b, tyre, 1, float_slot(1000.0)]) }?;
                            }
                        }
                        [0; 4]
                    }
                    "vehicle.launch" => {
                        let [a, b] = car()?;
                        let up = vec_slots([0.0, 0.0, 25.0]);
                        unsafe { self.native(SET_ENTITY_VELOCITY, &[a, b, up[0], up[1]]) }?
                    }
                    "vehicle.extinguish" => {
                        let [a, b] = car()?;
                        unsafe { self.native(STOP_ENTITY_FIRE, &[a, b, 0, 1]) }?
                    }
                    "vehicle.top_speed" => {
                        let [a, b] = car()?;
                        // 0 on the menu is no limit: a limit no vehicle reaches.
                        let limit = f32::from_bits(arg as u32);
                        let limit = if limit > 0.0 { limit } else { 1000.0 };
                        unsafe { self.native(SET_ENTITY_MAX_SPEED, &[a, b, float_slot(limit)]) }?
                    }
                    "world.clear_area" | "world.stop_fires" => {
                        let here = vec_slots(unsafe { self.world_position() }.ok_or("the player's place does not read")?);
                        if id == "world.clear_area" {
                            unsafe { self.native(CLEAR_AREA, &[here[0], here[1], float_slot(AREA_RADIUS), CLEAR_AREA_MASK]) }?
                        } else {
                            unsafe { self.native(STOP_FIRE_IN_RANGE, &[here[0], here[1], float_slot(AREA_RADIUS)]) }?
                        }
                    }
                    "misc.clear_fx" => {
                        unsafe { self.native(ANIMPOSTFX_STOP_ALL, &[]) }?;
                        unsafe { self.native(CLEAR_TIMECYCLE_MODIFIER, &[]) }?
                    }
                    "misc.radio_next" => unsafe { self.native(SKIP_RADIO_FORWARD, &[]) }?,
                    "misc.filter" | "misc.filter_strength" => {
                        unsafe { self.filter() }?;
                        [0; 4]
                    }
                    "teleport.waypoint" => {
                        if unsafe { self.native(IS_WAYPOINT_ACTIVE, &[]) }?[0] as u32 == 0 {
                            return Err("no waypoint is set on the map".into());
                        }
                        let mut to = slots_vec(unsafe { self.native(GET_WAYPOINT_COORDS, &[]) }?);
                        if to[2] == 0.0 {
                            to[2] = unsafe { self.world_position() }.map_or(0.0, |p| p[2]);
                        }
                        if let Some(here) = unsafe { self.world_position() } {
                            remember_spot(here);
                        }
                        // The vehicle the player is in goes with them.
                        let target = unsafe { self.vehicle(me) }.unwrap_or(me);
                        let place = vec_slots(to);
                        unsafe { self.native(SET_ENTITY_COORDS, &[target[0], target[1], place[0], place[1], 1, 0, 0, 0, float_slot(-1.0)]) }?
                    }
                    "teleport.clear_waypoint" => unsafe { self.native(SET_WAYPOINT_OFF, &[]) }?,
                    "teleport.undo" => {
                        let back = LAST_SPOT.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("no teleport to undo")?;
                        if let Some(here) = unsafe { self.world_position() } {
                            remember_spot(here);
                        }
                        let target = unsafe { self.vehicle(me) }.unwrap_or(me);
                        let place = vec_slots(back);
                        unsafe { self.native(SET_ENTITY_COORDS, &[target[0], target[1], place[0], place[1], 1, 0, 0, 0, float_slot(-1.0)]) }?
                    }
                    "world.gravity" => unsafe { self.native(SET_GRAVITY_LEVEL, &[arg.min(3)]) }?,
                    "world.lightning" => unsafe { self.native(FORCE_LIGHTNING_FLASH, &[]) }?,
                    "world.clean" => {
                        let here = vec_slots(unsafe { self.world_position() }.ok_or("the player's place does not read")?);
                        unsafe { self.native(REMOVE_DECALS_IN_RANGE, &[here[0], here[1], float_slot(AREA_RADIUS)]) }?
                    }
                    "player.max_wanted" => {
                        if arg != 0 {
                            // The title's own limit, read before the first 0 (a limit already 0 was ours).
                            let limit = unsafe { self.native(GET_MAX_WANTED_LEVEL, &[]) }.map_or(0, |out| out[0] as i32);
                            if limit > 0 {
                                MAX_WANTED.store(limit, Ordering::Relaxed);
                            }
                            unsafe { self.native(SET_MAX_WANTED_LEVEL, &[0]) }?
                        } else {
                            let limit = MAX_WANTED.load(Ordering::Relaxed);
                            unsafe { self.native(SET_MAX_WANTED_LEVEL, &[if limit > 0 { limit as u64 } else { 5 }]) }?
                        }
                    }
                    id if id.starts_with("npc.") => {
                        let who = unsafe { self.nearest_person(me) }?;
                        let [p, q] = who;
                        // The task kept: the person does not drop it for what goes on around them.
                        let hold = || -> Result<(), String> {
                            unsafe { self.native(SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[p, q, 1]) }?;
                            unsafe { self.native(SET_PED_KEEP_TASK, &[p, q, 1]) }?;
                            Ok(())
                        };
                        match id {
                            "npc.flee" => {
                                let _ = hold();
                                unsafe { self.native(TASK_FLEE_PED, &[p, q, me[0], me[1], 0, 0]) }?
                            }
                            "npc.attack" => {
                                let _ = hold();
                                unsafe { self.native(TASK_COMBAT_PED, &[p, q, me[0], me[1], 0, 0, 0, 0]) }?
                            }
                            "npc.hands_up" => {
                                let _ = hold();
                                unsafe { self.native(TASK_HANDS_UP, &[p, q, 10_000, me[0], me[1], u64::MAX, 0]) }?
                            }
                            "npc.cower" => {
                                let _ = hold();
                                unsafe { self.native(TASK_COWER, &[p, q, 10_000, me[0], me[1], 0]) }?
                            }
                            "npc.freeze" | "npc.unfreeze" => {
                                unsafe { self.native(FREEZE_ENTITY_POSITION, &[p, q, u64::from(id == "npc.freeze")]) }?
                            }
                            "npc.kill" => unsafe { self.native(SET_ENTITY_HEALTH, &[p, q, 0, me[0], me[1], 0, 0]) }?,
                            "npc.delete" => {
                                unsafe { self.native(SET_ENTITY_AS_MISSION_ENTITY, &[p, q, 1, 1]) }?;
                                let mut gone = Slots2([p, q]);
                                unsafe { self.native(DELETE_PED, &[gone.address()]) }?
                            }
                            _ => return Err(format!("{id}: not an action")),
                        }
                    }
                    _ => return Err(format!("{id}: not an action")),
                };
                Ok(format!("{id} done ({arg:#x})"))
            }
            Request::Native { hash, ref args } => {
                // SAFETY: forwarded from this function's contract; the arguments are the asker's.
                let out = unsafe { self.native(hash, args) }?;
                Ok(format!("native {hash:#018x} {args:x?}: {out:x?}"))
            }
            // SAFETY: forwarded from this function's contract.
            Request::Info => Ok(unsafe { self.info(frame) }),
        }
    }

    /// The player's ped's script reference (PLAYER_PED_ID: two slots).
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn me(&self) -> Result<[u64; 2], String> {
        // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
        let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
        if me[0] == 0 {
            return Err("no player reference".into());
        }
        Ok([me[0], me[1]])
    }

    /// The vehicle the player uses, if any (GET_VEHICLE_PED_IS_USING: two slots, the first 0 when none).
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn vehicle(&self, me: [u64; 2]) -> Option<[u64; 2]> {
        // SAFETY: forwarded from this function's contract; the ped's reference and no fallback.
        let car = unsafe { self.native(GET_VEHICLE_PED_IS_USING, &[me[0], me[1], 0]) }.ok()?;
        (car[0] != 0).then_some([car[0], car[1]])
    }

    /// Gives a kept toggle ([`KEEPS`]) to the title once: what it holds while on, or the title's own state back
    /// when off. Stamina, focus and ammo have nothing to put back.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn keep(&self, index: usize, on: bool) -> Result<(), String> {
        // SAFETY: forwarded from this function's contract.
        let [a, b] = unsafe { self.me() }?;
        let flag = u64::from(on);
        // SAFETY (each call): as above, with the native's arguments in the reference trainer's form.
        match KEEPS[index].0 {
            "player.stamina" if on => {
                let max = unsafe { self.native(GET_PED_MAX_STAMINA, &[a, b]) }?[0] & 0xFFFF_FFFF;
                let max = if f32::from_bits(max as u32) > 0.0 { max } else { float_slot(100.0) };
                unsafe { self.native(RESTORE_PED_STAMINA, &[a, b, max]) }?;
            }
            "player.focus" if on => {
                for kind in 0..2 {
                    unsafe { self.native(CHARGE_SPECIAL_ABILITY, &[a, b, kind, float_slot(1.0), 1, 0]) }?;
                }
            }
            "player.invisible" => _ = unsafe { self.native(SET_ENTITY_VISIBLE, &[a, b, u64::from(!on)]) }?,
            "player.no_ragdoll" => _ = unsafe { self.native(SET_PED_CAN_RAGDOLL, &[a, b, u64::from(!on)]) }?,
            "player.fast_run" => {
                let rate = if on { u64::from(MOVE_RATE.load(Ordering::Relaxed)) } else { float_slot(1.0) };
                unsafe { self.native(SET_PED_MOVE_RATE_OVERRIDE, &[a, b, rate]) }?;
            }
            "weapons.no_reload" => _ = unsafe { self.native(SET_PED_INFINITE_AMMO_CLIP, &[a, b, flag]) }?,
            "weapons.infinite_ammo" if on => {
                unsafe { self.native(REFILL_AMMO_IN_CURRENT_PED_WEAPON, &[a, b]) }?;
                for kind in AMMO_TYPES {
                    unsafe { self.native(SET_PED_AMMO_BY_TYPE, &[a, b, u64::from(kind), 9999, 0]) }?;
                }
            }
            // shortcut: a vehicle left while these are on keeps them; reset them on leaving if that matters.
            "vehicle.god" | "vehicle.boost" => {
                if let Some([va, vb]) = unsafe { self.vehicle([a, b]) } {
                    if KEEPS[index].0 == "vehicle.god" {
                        unsafe { self.native(SET_ENTITY_INVINCIBLE, &[va, vb, flag]) }?;
                        // Optional (an executable without them keeps the invincibility alone): no dents, no
                        // burst tyres, no damage at all.
                        let _ = unsafe { self.native(SET_ENTITY_CAN_BE_DAMAGED, &[va, vb, u64::from(!on)]) };
                        let _ = unsafe { self.native(SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED, &[va, vb, u64::from(!on)]) };
                        let _ = unsafe { self.native(SET_VEHICLE_TYRES_CAN_BURST, &[va, vb, u64::from(!on)]) };
                    } else {
                        let percent = float_slot(if on { 100.0 } else { 0.0 });
                        unsafe { self.native(MODIFY_VEHICLE_TOP_SPEED, &[va, vb, percent]) }?;
                    }
                }
            }
            "vehicle.seatbelt" => _ = unsafe { self.native(SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE, &[a, b, flag]) }?,
            "player.keep_health" if on => {
                let max = unsafe { self.native(GET_ENTITY_MAX_HEALTH, &[a, b, 0]) }?[0] as u32;
                let now = unsafe { self.native(GET_ENTITY_HEALTH, &[a, b]) }?[0] as u32;
                if (now as i32) < (max as i32) {
                    unsafe { self.native(SET_ENTITY_HEALTH, &[a, b, u64::from(max), 0, 0, 0, 0]) }?;
                }
            }
            "player.breath" => {
                // Seconds; the stock limit is not known, so off is the reference trainer's 30.
                let limit = float_slot(if on { 100_000.0 } else { 30.0 });
                unsafe { self.native(SET_PED_MAX_TIME_UNDERWATER, &[a, b, limit]) }?;
                unsafe { self.native(SET_PED_MAX_TIME_IN_WATER, &[a, b, limit]) }?;
            }
            "player.ignored" => _ = unsafe { self.native(SET_EVERYONE_IGNORE_PLAYER, &[a, b, flag]) }?,
            "player.police_ignore" => _ = unsafe { self.native(SET_POLICE_IGNORE_PLAYER, &[a, b, flag]) }?,
            "player.no_gravity" => _ = unsafe { self.native(SET_PED_GRAVITY, &[a, b, u64::from(!on)]) }?,
            "player.freeze" => _ = unsafe { self.native(FREEZE_ENTITY_POSITION, &[a, b, flag]) }?,
            "weapons.keep_on_death" => _ = unsafe { self.native(SET_PED_DROPS_WEAPONS_WHEN_DEAD, &[a, b, 0, u64::from(!on)]) }?,
            "vehicle.auto_repair" | "vehicle.no_gravity" | "vehicle.invisible" | "vehicle.engine_off" => {
                let Some([va, vb]) = (unsafe { self.vehicle([a, b]) }) else { return Ok(()) };
                match KEEPS[index].0 {
                    "vehicle.auto_repair" if on => {
                        let engine = slot_float(unsafe { self.native(GET_VEHICLE_ENGINE_HEALTH, &[va, vb]) }?);
                        let body = slot_float(unsafe { self.native(GET_VEHICLE_BODY_HEALTH, &[va, vb]) }?);
                        if engine < 900.0 || body < 900.0 {
                            unsafe { self.native(SET_VEHICLE_FIXED, &[va, vb]) }?;
                        }
                    }
                    "vehicle.no_gravity" => _ = unsafe { self.native(SET_VEHICLE_GRAVITY, &[va, vb, u64::from(!on)]) }?,
                    "vehicle.invisible" => _ = unsafe { self.native(SET_ENTITY_VISIBLE, &[va, vb, u64::from(!on)]) }?,
                    // Off: the engine on again, and the driver may start it.
                    "vehicle.engine_off" => _ = unsafe { self.native(SET_VEHICLE_ENGINE_ON, &[va, vb, u64::from(!on), 1, flag]) }?,
                    _ => {}
                }
            }
            "world.no_traffic" if on => {
                for hash in KEEPS[index].1 {
                    unsafe { self.native(*hash, &[float_slot(0.0)]) }?;
                }
            }
            "world.no_peds" if on => {
                for hash in KEEPS[index].1 {
                    unsafe { self.native(*hash, &[float_slot(0.0)]) }?;
                }
            }
            "world.no_police" => _ = unsafe { self.native(SET_CREATE_RANDOM_COPS, &[u64::from(!on)]) }?,
            "world.no_trains" => _ = unsafe { self.native(SET_RANDOM_TRAINS, &[u64::from(!on)]) }?,
            "world.no_boats" => _ = unsafe { self.native(SET_RANDOM_BOATS, &[u64::from(!on)]) }?,
            "world.flee" if on => _ = unsafe { self.native(SET_ALL_RANDOM_PEDS_FLEE_THIS_FRAME, &[a, b]) }?,
            "misc.no_shake" if on => _ = unsafe { self.native(STOP_GAMEPLAY_CAM_SHAKING, &[1]) }?,
            // The title's own effects replace the modifier: given again while kept.
            "misc.filter_keep" if on => unsafe { self.filter() }?,
            "vehicle.power" => {
                if let Some([va, vb]) = unsafe { self.vehicle([a, b]) } {
                    let power = if on { u64::from(POWER.load(Ordering::Relaxed)) } else { float_slot(1.0) };
                    unsafe { self.native(SET_VEHICLE_CHEAT_POWER_INCREASE, &[va, vb, power]) }?;
                }
            }
            "weapons.impact" if on => unsafe { self.impact([a, b]) }?,
            "player.noclip" => unsafe { self.noclip([a, b], on) }?,
            "visuals.esp" if on => unsafe { self.esp([a, b]) }?,
            "visuals.esp" => {
                NEARBY.lock().unwrap_or_else(|e| e.into_inner()).clear();
                MARKS.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
            "visuals.speedometer" => {
                let speed = match unsafe { self.vehicle([a, b]) } {
                    Some(v) if on && FRAMES.load(Ordering::Relaxed).is_multiple_of(6) => {
                        f32::from_bits(unsafe { self.native(GET_ENTITY_SPEED, &v) }?[0] as u32)
                    }
                    Some(_) if on => return Ok(()),
                    _ => f32::NAN,
                };
                SPEED.store(speed.to_bits(), Ordering::Relaxed);
            }
            _ => {}
        }
        if KEEPS[index].0.starts_with("visuals.") {
            overlay_thread();
        }
        Ok(())
    }

    /// Whether the camera's rotations are in degrees (learned by [`Self::aim_hit`]; degrees until then).
    fn cam_degrees() -> bool {
        CAM_UNITS.load(Ordering::Relaxed) != 2
    }

    /// Noclip: each update what flies is frozen, without collision, faces the camera and is set where it is kept,
    /// moved by W, S, A, D (where the camera looks), Space or E up, Ctrl or Q down, Shift four times as fast. Off:
    /// let go where it is, invincible until it lands.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn noclip(&self, me: [u64; 2], on: bool) -> Result<(), String> {
        let mut fly = NOCLIP.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY (each call): forwarded from this function's contract, with the native's arguments in its form.
        let coords = |e: [u64; 2]| unsafe { self.native(GET_ENTITY_COORDS, &[e[0], e[1], 1]) }.map(slots_vec);
        let alpha = |e: [u64; 2]| {
            let _ = unsafe { self.native(SET_ENTITY_ALPHA, &[e[0], e[1], 110, 0]) };
            let _ = unsafe { self.native(SET_ENTITY_INVINCIBLE, &[e[0], e[1], 1]) };
        };
        if !on {
            if let Some(f) = fly.take() {
                for e in std::iter::once(f.ent).chain(f.rider) {
                    let _ = unsafe { self.native(RESET_ENTITY_ALPHA, &e) };
                }
                let e = f.ent;
                let _ = unsafe { self.native(SET_ENTITY_COLLISION, &[e[0], e[1], 1, 1, 0]) };
                unsafe { self.native(FREEZE_ENTITY_POSITION, &[e[0], e[1], 0]) }?;
                let still = vec_slots([0.0; 3]);
                let _ = unsafe { self.native(SET_ENTITY_VELOCITY, &[e[0], e[1], still[0], still[1]]) };
                *LANDING.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((f.ent, f.rider, FRAMES.load(Ordering::Relaxed) + 8 * 60));
            }
            return Ok(());
        }
        if fly.is_none() {
            let (ent, rider) = match unsafe { self.vehicle(me) } {
                Some(v) => (v, Some(me)),
                None => (me, None),
            };
            let here = coords(ent)?;
            for e in std::iter::once(ent).chain(rider) {
                alpha(e);
            }
            *fly = Some(Fly { ent, rider, pos: here, last: here, at: std::time::Instant::now() });
        }
        let f = fly.as_mut().ok_or("no flight")?;
        let dt = f.at.elapsed().as_secs_f32().min(0.1);
        f.at = std::time::Instant::now();
        let at = coords(f.ent)?;
        // Moved by something else (a teleport): carry on from there.
        if (0..3).map(|i| (at[i] - f.last[i]).powi(2)).sum::<f32>() > 9.0 {
            f.pos = at;
        }
        let rot = slots_vec(unsafe { self.native(GET_GAMEPLAY_CAM_ROT, &[2]) }?);
        let degrees = Self::cam_degrees();
        let yaw = if degrees { rot[2].to_radians() } else { rot[2] };
        let [fwd, side, up, fast] = noclip_keys();
        let step = NOCLIP_SPEED * (1.0 + 3.0 * fast) * dt;
        f.pos = noclip_step(f.pos, aim_direction(rot, degrees), yaw, [fwd, side, up], step);
        let [a, b] = f.ent;
        let place = vec_slots(f.pos);
        unsafe { self.native(FREEZE_ENTITY_POSITION, &[a, b, 1]) }?;
        unsafe { self.native(SET_ENTITY_COLLISION, &[a, b, 0, 0, 0]) }?;
        unsafe { self.native(SET_ENTITY_COORDS, &[a, b, place[0], place[1], 1, 0, 0, 0, float_slot(-1.0)]) }?;
        unsafe { self.native(SET_ENTITY_HEADING, &[a, b, float_slot(yaw)]) }?;
        f.last = coords(f.ent)?;
        // The title's own scripts can undo these: given again twice a second.
        if FRAMES.load(Ordering::Relaxed).is_multiple_of(30) {
            for e in std::iter::once(f.ent).chain(f.rider) {
                alpha(e);
            }
        }
        Ok(())
    }

    /// ESP: the people about the player (the nearest to 21 places on two rings around them, every [`ESP_SCAN_EVERY`]
    /// updates), and every other update where their heads and feet are on the screen, into [`MARKS`] for the
    /// overlay's thread. Not GET_PED_NEARBY_PEDS: its list is made on the script heap, and this call has no script
    /// context (it faulted in the title on 2026-12-08, reading through a null pointer in that native).
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn esp(&self, me: [u64; 2]) -> Result<(), String> {
        let frame = FRAMES.load(Ordering::Relaxed);
        if !frame.is_multiple_of(2) {
            return Ok(());
        }
        // SAFETY (each call): forwarded from this function's contract, with the native's arguments in its form; the
        // buffers outlive the calls that write them.
        let here = slots_vec(unsafe { self.native(GET_ENTITY_COORDS, &[me[0], me[1], 1]) }?);
        if frame.is_multiple_of(ESP_SCAN_EVERY) {
            let mut people: Vec<[u64; 2]> = Vec::new();
            for (at, radius) in esp_samples(here) {
                let mut found = Slots2::default();
                let place = vec_slots(at);
                let ok = unsafe {
                    self.native(GET_CLOSEST_PED, &[place[0], place[1], float_slot(radius), 1, 1, found.address(), 0, 0, 0, 0])
                }?[0]
                    & 0xFF;
                if ok != 0 && found.0[0] != 0 && found.0 != me && !people.contains(&found.0) {
                    people.push(found.0);
                }
            }
            *NEARBY.lock().unwrap_or_else(|e| e.into_inner()) = people;
        }
        let people = NEARBY.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let screen = |at: [f32; 3]| -> Option<[f32; 2]> {
            let (mut x, mut y) = (Slots2::default(), Slots2::default());
            let place = vec_slots(at);
            let on = unsafe {
                self.native(GET_SCREEN_COORD_FROM_WORLD_COORD, &[place[0], place[1], x.address(), y.address()])
            }
            .ok()?[0]
                & 0xFF;
            let p = [f32::from_bits(x.0[0] as u32), f32::from_bits(y.0[0] as u32)];
            (on != 0 && p.iter().all(|v| (0.0..=1.0).contains(v))).then_some(p)
        };
        let mut marks = Vec::new();
        for p in people {
            if marks.len() >= ESP_MAX {
                break;
            }
            let alive = unsafe { self.native(DOES_ENTITY_EXIST, &p) }.is_ok_and(|o| o[0] & 0xFF != 0)
                && unsafe { self.native(IS_ENTITY_DEAD, &p) }.is_ok_and(|o| o[0] & 0xFF == 0);
            if !alive {
                continue;
            }
            let Ok(out) = (unsafe { self.native(GET_ENTITY_COORDS, &[p[0], p[1], 1]) }) else { continue };
            let at = slots_vec(out);
            let metres = (0..3).map(|i| (at[i] - here[i]).powi(2)).sum::<f32>().sqrt();
            if metres > ESP_RANGE {
                continue;
            }
            if let (Some(top), Some(bottom)) = (screen([at[0], at[1], at[2] + 0.9]), screen([at[0], at[1], at[2] - 1.0])) {
                marks.push(Mark { top, bottom, metres });
            }
        }
        *MARKS.lock().unwrap_or_else(|e| e.into_inner()) = marks;
        Ok(())
    }

    /// The impact rounds ([`IMPACTS`]): while the player shoots, what the shot does where the camera's aim lands.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn impact(&self, me: [u64; 2]) -> Result<(), String> {
        let kind = IMPACT.load(Ordering::Relaxed);
        let frame = FRAMES.load(Ordering::Relaxed);
        if kind == 0 || frame < IMPACT_AT.load(Ordering::Relaxed) + IMPACT_GAP {
            return Ok(());
        }
        // SAFETY (each call): forwarded from this function's contract, with the native's arguments in its form.
        if unsafe { self.native(IS_PED_SHOOTING, &me) }?[0] & 0xFF == 0 {
            return Ok(());
        }
        IMPACT_AT.store(frame, Ordering::Relaxed);
        let Some((at, hit)) = unsafe { self.aim_hit(me) }? else { return Ok(()) };
        let here = unsafe { self.world_position() }.ok_or("the player's place does not read")?;
        let near = (0..3).map(|i| (at[i] - here[i]).powi(2)).sum::<f32>() < IMPACT_CLEAR * IMPACT_CLEAR;
        let place = vec_slots(at);
        match IMPACTS[kind.min(IMPACTS.len() - 1)] {
            "Explosive" if !near => {
                _ = unsafe { self.native(ADD_EXPLOSION, &[place[0], place[1], 0, float_slot(1.0), 1, 0, float_slot(1.0)]) }?
            }
            "Fire" if !near => {
                _ = unsafe { self.native(START_SCRIPT_FIRE, &[place[0], place[1], float_slot(25.0), 0, float_slot(1.0), 0]) }?
            }
            "Teleport" => {
                remember_spot(here);
                let target = unsafe { self.vehicle(me) }.unwrap_or(me);
                let up = vec_slots([at[0], at[1], at[2] + 1.0]);
                _ = unsafe { self.native(SET_ENTITY_COORDS, &[target[0], target[1], up[0], up[1], 1, 0, 0, 0, float_slot(-1.0)]) }?
            }
            "One-hit kill" => {
                if hit[0] != 0
                    && hit != me
                    && self.natives.find(IS_ENTITY_A_PED).is_some()
                    && unsafe { self.native(IS_ENTITY_A_PED, &hit) }?[0] & 0xFF != 0
                {
                    unsafe { self.native(SET_ENTITY_HEALTH, &[hit[0], hit[1], 0, me[0], me[1], 0, 0]) }?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Where the camera's aim (the crosshair's line) meets something within 1 km, and the entity it hit (zeros
    /// for none): a synchronous line probe from the gameplay camera.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn aim_hit(&self, me: [u64; 2]) -> Result<Option<([f32; 3], [u64; 2])>, String> {
        // SAFETY (each call): forwarded from this function's contract, with the native's arguments in its form;
        // the buffers outlive the call that writes them.
        let from = slots_vec(unsafe { self.native(GET_GAMEPLAY_CAM_COORD, &[]) }?);
        let rot = slots_vec(unsafe { self.native(GET_GAMEPLAY_CAM_ROT, &[2]) }?);
        let mut units = CAM_UNITS.load(Ordering::Relaxed);
        if units == 0 {
            // Learned once: whichever reading of the rotation points nearer the player from the camera.
            let Some(p) = (unsafe { self.world_position() }) else { return Ok(None) };
            let to_me = [p[0] - from[0], p[1] - from[1], p[2] + 0.4 - from[2]];
            let length = to_me.iter().map(|c| c * c).sum::<f32>().sqrt();
            if length < 0.5 {
                return Ok(None);
            }
            let dot = |d: [f32; 3]| (0..3).map(|i| d[i] * to_me[i]).sum::<f32>();
            units = if dot(aim_direction(rot, true)) >= dot(aim_direction(rot, false)) { 1 } else { 2 };
            CAM_UNITS.store(units, Ordering::Relaxed);
        }
        let d = aim_direction(rot, units == 1);
        let end = vec_slots([from[0] + d[0] * 1000.0, from[1] + d[1] * 1000.0, from[2] + d[2] * 1000.0]);
        let start = vec_slots(from);
        let probe = unsafe {
            self.native(START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, &[start[0], start[1], end[0], end[1], u64::MAX, me[0], me[1], 7])
        }?[0] as u32;
        let (mut hit, mut at, mut normal, mut entity) = (Slots2::default(), Slots2::default(), Slots2::default(), Slots2::default());
        let done = unsafe {
            self.native(
                GET_SHAPE_TEST_RESULT,
                &[u64::from(probe), hit.address(), at.address(), normal.address(), entity.address(), 0],
            )
        }?[0] as u32;
        if done != 2 || hit.0[0] & 0xFF == 0 {
            return Ok(None);
        }
        Ok(Some((slots_vec([at.0[0], at.0[1], 0, 0]), entity.0)))
    }

    /// The person nearest the player within [`NEAR_RADIUS`] (not the player): GET_CLOSEST_PED at the player's
    /// place, then about it.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn nearest_person(&self, me: [u64; 2]) -> Result<[u64; 2], String> {
        let here = unsafe { self.world_position() }.ok_or("the player's place does not read")?;
        let around = (0..8).map(|i| {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            ([here[0] + a.cos() * 8.0, here[1] + a.sin() * 8.0, here[2]], NEAR_RADIUS / 2.0)
        });
        for (at, radius) in std::iter::once((here, NEAR_RADIUS)).chain(around) {
            let mut found = Slots2::default();
            let place = vec_slots(at);
            // SAFETY: forwarded from this function's contract; the buffer outlives the call that writes it.
            let ok = unsafe {
                self.native(GET_CLOSEST_PED, &[place[0], place[1], float_slot(radius), 1, 1, found.address(), 0, 0, 0, 0])
            }?[0] & 0xFF;
            if ok != 0 && found.0[0] != 0 && found.0 != me {
                return Ok(found.0);
            }
        }
        Err(format!("nobody within {NEAR_RADIUS} m"))
    }

    /// The colour filter the menu has ([`FILTER`], [`FILTER_STRENGTH`]) given to the title: Off clears it.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn filter(&self) -> Result<(), String> {
        let name = FILTERS.get(FILTER.load(Ordering::Relaxed)).copied().unwrap_or("");
        // SAFETY (each call): forwarded from this function's contract; the reference trainer's argument forms.
        if name.is_empty() {
            unsafe { self.native(CLEAR_TIMECYCLE_MODIFIER, &[]) }?;
            return Ok(());
        }
        unsafe { self.native(SET_TRANSITION_TIMECYCLE_MODIFIER, &[u64::from(joaat(name)), float_slot(0.0)]) }?;
        unsafe { self.native(SET_TIMECYCLE_MODIFIER_STRENGTH, &[u64::from(FILTER_STRENGTH.load(Ordering::Relaxed))]) }?;
        Ok(())
    }

    /// The player's place in the world ([`GET_ENTITY_COORDS`] on PLAYER_PED_ID's reference).
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn world_position(&self) -> Option<[f32; 3]> {
        // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
        let me = unsafe { self.native(PLAYER_PED_ID, &[]) }.ok()?;
        if me[0] == 0 {
            return None;
        }
        // SAFETY: as above; GET_ENTITY_COORDS with the reference's two slots and its flag.
        let out = unsafe { self.native(GET_ENTITY_COORDS, &[me[0], me[1], 1]) }.ok()?;
        let place = [out[0] as u32, (out[0] >> 32) as u32, out[1] as u32].map(f32::from_bits);
        place.iter().all(|c| c.is_finite() && c.abs() < 1.0e6).then_some(place)
    }

    /// Calls the native with `hash` ([`call_native`]); its first four result slots.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call, with the arguments that native takes.
    unsafe fn native(&self, hash: u64, args: &[u64]) -> Result<[u64; 4], String> {
        let rva = self.natives.find(hash).ok_or_else(|| format!("native {hash:#018x}: not found in this executable"))?;
        if args.len() > NATIVE_SLOTS {
            return Err(format!("native {hash:#018x}: at most {NATIVE_SLOTS} arguments"));
        }
        // SAFETY: a handler the scan found in the image; the rest is the caller's contract.
        Ok(unsafe { call_native(self.base + rva as usize, args) })
    }

    /// The title's vehicle spawn: the function its vehicle cheats call with their model's key, read from their
    /// code through the cheat table ([`spawn_call_target`]). Every handler of that form must call the same function,
    /// inside the image, and there must be two or more of them, or the table is not what it was taken for.
    fn spawn_function(&self) -> Result<usize, String> {
        let table = self.at(Site::CheatTable).ok_or("the title's cheat table was not found")?;
        let mut target = None;
        let mut seen = 0;
        for slot in 0..places::CHEATS as usize {
            let Some(handler) = mem::read_u64(table + slot * 8).map(|v| v as usize) else { continue };
            if !(self.base..self.base + self.size).contains(&handler) {
                continue;
            }
            let Some(code) = mem::read_vec(handler, 19) else { continue };
            let Some(to) = spawn_call_target(&code, handler) else { continue };
            if target.is_some_and(|t| t != to) {
                return Err("the vehicle cheats call different functions".into());
            }
            target = Some(to);
            seen += 1;
        }
        match target {
            Some(to) if seen >= 2 && (self.base..self.base + self.size).contains(&to) => Ok(to),
            _ => Err(format!("the title's vehicle spawn was not found ({seen} cheats of its form)")),
        }
    }

    /// What the runtime sees of the title now.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn info(&self, frame: u64) -> String {
        use std::fmt::Write as _;
        let mut s = format!(
            "info at update {frame}: hook thread {}, work thread {}, work ran at once {} times and later {} times\n",
            HOOK_THREAD.load(Ordering::Relaxed),
            WORK_THREAD.load(Ordering::Relaxed),
            RAN_AT_ONCE.load(Ordering::Relaxed),
            RAN_LATER.load(Ordering::Relaxed),
        );
        let ped = self.ped();
        // SAFETY: forwarded from this function's contract.
        let world = unsafe { self.world_position() };
        let _ = writeln!(
            s,
            "  player ped {ped:x?}, in the world {world:?}, position as the ped keeps it {:?}, forward {:?}",
            self.position(),
            self.forward()
        );
        // The global that holds the vehicle the player is in, null on foot.
        let vehicle = self.at(Site::PlayerVehicle).and_then(mem::read_u64);
        let _ = writeln!(s, "  player's vehicle {vehicle:x?}");
        // SAFETY: forwarded from this function's contract.
        let wanted = ped.and_then(|ped| unsafe { self.wanted_level(ped) });
        let _ = writeln!(s, "  wanted level {wanted:?}, clock {:?}", self.clock());
        match self.weather() {
            Some(w) => {
                let names: Vec<String> = w
                    .hashes
                    .iter()
                    .map(|h| match WEATHER_NAMES.iter().find(|n| joaat(n) == *h) {
                        Some(name) => (*name).to_owned(),
                        None => format!("{h:08x}"),
                    })
                    .collect();
                let _ = writeln!(
                    s,
                    "  weather: {} types {names:?}, previous {}, next {}, forced {}",
                    w.hashes.len(),
                    w.prev,
                    w.next,
                    w.forced as i32
                );
            }
            None => s.push_str("  weather: the table does not read\n"),
        }
        if let Some(table) = self.at(Site::CheatTable) {
            let entries: Vec<String> = (0..places::CHEATS as usize)
                .map(|i| match mem::read_u64(table + i * 8) {
                    Some(v) if (self.base..self.base + self.size).contains(&(v as usize)) => {
                        format!("{:x}", v as usize - self.base)
                    }
                    Some(v) => format!("?{v:x}"),
                    None => "unreadable".into(),
                })
                .collect();
            let _ = writeln!(s, "  cheat handlers (offsets in the image): {entries:?}");
        }
        s.push_str(&format!("  not found: {:?}", self.sites.missing));
        s
    }

    /// Our work on the title's thread: what was asked, then what is kept up.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn work(&self) {
        let frame = FRAMES.load(Ordering::Relaxed);
        let asked: Vec<Request> = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for request in asked {
            // SAFETY: forwarded from this function's contract.
            match unsafe { self.perform(&request, frame) } {
                Ok(line) => log(&format!("update {frame}: {line}")),
                Err(why) => log(&format!("update {frame}: {request:?} not done: {why}")),
            }
        }
        let never = NEVER_WANTED.load(Ordering::Relaxed);
        if (SAMPLE.swap(false, Ordering::Relaxed) || never)
            && self.sites.has(WANTED_SITES)
            && let Some(ped) = self.ped()
        {
            // SAFETY: forwarded from this function's contract.
            let level = unsafe { self.wanted_level(ped) }.unwrap_or(-1);
            WANTED.store(level, Ordering::Relaxed);
            if never && level > 0 {
                // SAFETY: forwarded from this function's contract.
                if let Err(why) = unsafe { self.perform(&Request::Wanted(0), frame) } {
                    log(&format!("update {frame}: never wanted: {why}"));
                }
            }
        }
        // The title's own wanted limit held at 0 too (missions set it again), so no level shows at all.
        if never && frame.is_multiple_of(30) && self.natives.find(SET_MAX_WANTED_LEVEL).is_some() {
            // SAFETY: forwarded from this function's contract.
            let _ = unsafe { self.perform(&Request::Act { id: "player.max_wanted", arg: 1 }, frame) };
        }
        if WORLD_ON.load(Ordering::Relaxed) && frame >= WORLD_AT.load(Ordering::Relaxed) + WORLD_EVERY {
            WORLD_AT.store(frame, Ordering::Relaxed);
            // SAFETY: forwarded from this function's contract.
            if let Some(place) = unsafe { self.world_position() } {
                *WORLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(place);
            }
        }
        if GOD.load(Ordering::Relaxed) && frame >= GOD_AT.load(Ordering::Relaxed) + GOD_EVERY {
            // SAFETY: forwarded from this function's contract.
            if let Err(why) = unsafe { self.perform(&Request::God(true), frame) } {
                log(&format!("update {frame}: god mode kept up: {why}"));
            }
        }
        // What noclip let go of loses its invincibility once it lands (or 8 seconds on), unless god mode keeps it.
        let landing = *LANDING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ent, rider, until)) = landing
            && frame.is_multiple_of(10)
        {
            // SAFETY: forwarded from this function's contract.
            let flying = unsafe { self.native(IS_ENTITY_IN_AIR, &ent) }.is_ok_and(|o| o[0] & 0xFF != 0);
            if !flying || frame >= until {
                let car_god = keep_index("vehicle.god").is_some_and(|i| KEEP.load(Ordering::Relaxed) & 1 << i != 0);
                for (e, kept_on) in [(Some(ent), rider.is_some() && car_god), (rider, false)] {
                    let Some(e) = e else { continue };
                    let god = kept_on || (rider.is_none() || Some(e) == rider) && GOD.load(Ordering::Relaxed);
                    if !god {
                        // SAFETY: as above.
                        let _ = unsafe { self.native(SET_ENTITY_INVINCIBLE, &[e[0], e[1], 0]) };
                    }
                }
                *LANDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let kept = KEEP.load(Ordering::Relaxed);
        let all_due = frame >= KEEP_AT.load(Ordering::Relaxed) + KEEP_EVERY;
        if kept != 0 && (all_due || kept & frame_mask() != 0) {
            if all_due {
                KEEP_AT.store(frame, Ordering::Relaxed);
            }
            for index in (0..KEEPS.len()).filter(|i| kept & 1 << i != 0 && (all_due || frame_mask() & 1 << i != 0)) {
                // Not logged: before a player exists every one fails, twice a second.
                // SAFETY: forwarded from this function's contract.
                let _ = unsafe { self.keep(index, true) };
            }
        }
        if CLOCK_SYNC.load(Ordering::Relaxed) && self.sites.has(CLOCK_SITES) {
            let (hour, minute, second) = local_time();
            if self.clock().is_some_and(|(h, m, _)| (h, m) != (hour, minute)) {
                // SAFETY: forwarded from this function's contract.
                let _ = unsafe { self.perform(&Request::Time { hour, minute, second }, frame) };
            }
        }
        let mut warp = WARP.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((to, left)) = *warp {
            let mut bytes = [0u8; 12];
            for (i, v) in to.iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            let written = self.ped().is_some_and(|ped| mem::write(ped + places::ENTITY_POSITION_AT, &bytes));
            if left <= 1 || !written {
                log(&format!("update {frame}: position write ended (written {written}); the ped is at {:?}", self.position()));
                *warp = None;
            } else {
                *warp = Some((to, left - 1));
            }
        }
    }
}

fn warp_allowed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_GAME_ACTIONS_WARP").is_some_and(|v| v == "1"))
}

/// Whether the title's thread has something of ours to do this frame.
fn work_waits(frame: u64) -> bool {
    // Never waits for the menu's thread: a queue it holds now is looked at next frame.
    let asked = QUEUE.try_lock().is_ok_and(|q| !q.is_empty());
    asked
        || SAMPLE.load(Ordering::Relaxed)
        || WARP.try_lock().is_ok_and(|w| w.is_some())
        // What is kept up is looked at twice a second or so.
        || (frame.is_multiple_of(30) && (NEVER_WANTED.load(Ordering::Relaxed) || CLOCK_SYNC.load(Ordering::Relaxed)))
        || (GOD.load(Ordering::Relaxed) && frame >= GOD_AT.load(Ordering::Relaxed) + GOD_EVERY)
        || KEEP.load(Ordering::Relaxed) & frame_mask() != 0
        || (KEEP.load(Ordering::Relaxed) != 0 && frame >= KEEP_AT.load(Ordering::Relaxed) + KEEP_EVERY)
        || (WORLD_ON.load(Ordering::Relaxed) && frame >= WORLD_AT.load(Ordering::Relaxed) + WORLD_EVERY)
        || (frame.is_multiple_of(10) && LANDING.try_lock().is_ok_and(|l| l.is_some()))
        || frame.is_multiple_of(3000)
}

/// How many of the title's updates apart god mode is given to the player again while it is on.
const GOD_EVERY: u64 = 60;

/// The title's update step calls this in place of its cheat input function.
extern "win64" fn frame_hook() {
    let Some(game) = GAME.get() else { return };
    // SAFETY: the title's own function, called where the title called it, with what it takes: nothing.
    unsafe { (game.cheats_update)() };
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if BROKEN.load(Ordering::Relaxed) || !work_waits(frame) {
        return;
    }
    HOOK_THREAD.store(thread_id(), Ordering::Relaxed);
    let closure = Closure {
        data: TICKET.as_ptr().cast(),
        call: deferred,
        copy: copy_ticket,
        drop: drop_ticket,
    };
    IN_HOOK.store(true, Ordering::Relaxed);
    // SAFETY: the title's deferred call, as its cheat input function calls it for a typed cheat: the cheats'
    // queue and a closure of four words, which it copies before it returns.
    unsafe { (game.defer)(places::CHEAT_QUEUE, &closure) };
    IN_HOOK.store(false, Ordering::Relaxed);
}

/// What the title's queue calls: at once when the thread is not inside a parallel update, else at the queue's
/// next point of rest.
unsafe extern "win64" fn deferred(_ticket: *mut u32) {
    let Some(game) = GAME.get() else { return };
    if IN_HOOK.load(Ordering::Relaxed) {
        RAN_AT_ONCE.fetch_add(1, Ordering::Relaxed);
    } else {
        RAN_LATER.fetch_add(1, Ordering::Relaxed);
    }
    WORK_THREAD.store(thread_id(), Ordering::Relaxed);
    // SAFETY: this is the deferred call, on the title's thread.
    if catch_unwind(AssertUnwindSafe(|| unsafe { game.work() })).is_err() {
        BROKEN.store(true, Ordering::Relaxed);
        eprintln!("FloridaMan: game actions: the runtime's work in the title failed; nothing more is done there");
    }
}

/// Copies the closure's argument into the title's queue.
unsafe extern "win64" fn copy_ticket(to: *mut u32, from: *const u32) {
    if !to.is_null() && !from.is_null() {
        // SAFETY: the queue's storage for one entry and our ticket: four bytes each.
        unsafe { to.write_unaligned(from.read_unaligned()) };
    }
}

unsafe extern "win64" fn drop_ticket(_ticket: *mut u32) {}

fn ask(request: Request) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(request);
}

/// Where the player's ped is, when the game actions are on and there is one: its place in the world when the natives
/// for it were found (read on the title's thread, the last one read; `None` until then), as the teleport takes it;
/// else the place as the ped keeps it (the title's own global, which its own position function reads). Never one of
/// them for the other.
pub fn position() -> Option<[f32; 3]> {
    let game = GAME.get()?;
    if WORLD_ON.load(Ordering::Relaxed) {
        return *WORLD.lock().unwrap_or_else(|e| e.into_inner());
    }
    game.position()
}

/// The horizontal direction the ped faces, as a unit vector.
pub fn heading() -> Option<[f32; 2]> {
    let v = GAME.get()?.forward()?;
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    (len > 1.0e-3).then(|| [v[0] / len, v[1] / len])
}

/// A teleport through the game actions: the title's own (SET_ENTITY_COORDS) when its natives were found, else the
/// experiment of writing the ped's position (`LARP_GAME_ACTIONS_WARP=1`); `None` when neither can be done.
pub fn warp(to: [f32; 3], hold_ms: u32) -> Option<Result<String, String>> {
    let game = GAME.get()?;
    if [PLAYER_PED_ID, SET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()) {
        return Some(game.ready(&[], true).map(|()| {
            ask(Request::Teleport { to });
            format!("asked the title to set the player at ({:.1}, {:.1}, {:.1})", to[0], to[1], to[2])
        }));
    }
    if !warp_allowed() {
        return None;
    }
    Some(game.ready(&[Site::PlayerPed], true).map(|()| {
        // About 30 updates a second.
        ask(Request::Warp { to, relative: false, frames: (hold_ms / 33).clamp(1, 600) });
        format!("asked the title's thread to write the ped's position ({:.1}, {:.1}, {:.1}); an experiment", to[0], to[1], to[2])
    }))
}

/// Whether the game actions run in this process (the title's code was found and its update step hooked).
pub fn on() -> bool {
    GAME.get().is_some()
}

fn available(id: &str) -> Option<Result<(), String>> {
    let game = GAME.get()?;
    Some(match id {
        "player.heal" => game.ready(CHEAT_SITES, true),
        "player.god" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_INVINCIBLE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: the title's natives for it were not found.".to_owned())
        }),
        id if SPAWNS.contains(&id) => game.ready(CHEAT_SITES, true),
        id if let Some(needs) = needs(id) => game.ready(&[], true).and_then(|()| {
            needs
                .iter()
                .chain(&[PLAYER_PED_ID])
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: the title's natives for it were not found.".to_owned())
        }),
        "player.wanted" | "player.clear_wanted" | "player.never_wanted" => game.ready(WANTED_SITES, true),
        "time.hour" | "time.forward" | "time.back" | "time.system" => game.ready(CLOCK_SITES, false),
        "time.paused" => game.ready(PAUSE_SITES, false),
        "weather.type" | "weather.freeze" | "weather.wind" => game.ready(WEATHER_SITES, false).and_then(|()| {
            game.weather().map(|_| ()).ok_or_else(|| "Not yet: the title's weather types are not loaded.".to_owned())
        }),
        _ => return None,
    })
}

fn value(id: &str) -> Option<Value> {
    let game = GAME.get()?;
    Some(match id {
        "player.wanted" => {
            // Read on the title's thread at its next update; shown from then on.
            SAMPLE.store(true, Ordering::Relaxed);
            Value::Number(f64::from(WANTED.load(Ordering::Relaxed).max(0)))
        }
        "player.never_wanted" => Value::Bool(NEVER_WANTED.load(Ordering::Relaxed)),
        "player.god" => Value::Bool(GOD.load(Ordering::Relaxed)),
        id if let Some(index) = keep_index(id) => Value::Bool(KEEP.load(Ordering::Relaxed) & 1 << index != 0),
        "weapons.loadout" => Value::Index(LOADOUT.load(Ordering::Relaxed)),
        "player.move_rate" => Value::Number(rounded(f32::from_bits(MOVE_RATE.load(Ordering::Relaxed)))),
        "vehicle.top_speed" => Value::Number(rounded(f32::from_bits(TOP_SPEED.load(Ordering::Relaxed)))),
        "misc.filter" => Value::Index(FILTER.load(Ordering::Relaxed)),
        "vehicle.power" => Value::Number(rounded(f32::from_bits(POWER.load(Ordering::Relaxed)))),
        "weapons.impact" => Value::Index(IMPACT.load(Ordering::Relaxed)),
        "world.gravity" => Value::Index(GRAVITY.load(Ordering::Relaxed)),
        "misc.filter_strength" => Value::Number(rounded(f32::from_bits(FILTER_STRENGTH.load(Ordering::Relaxed)))),
        "weather.wind" => Value::Bool(game.weather().is_some_and(|w| w.hashes.get(w.next as usize) == Some(&WEATHER_HURRICANE))),
        "time.hour" => Value::Number(f64::from(game.clock().map_or(0, |(hour, _, _)| hour))),
        "time.paused" => {
            let paused = game.at(Site::ClockPaused).and_then(|at| mem::read_vec(at, 1));
            Value::Bool(paused.is_some_and(|b| b[0] != 0))
        }
        "time.system" => Value::Bool(CLOCK_SYNC.load(Ordering::Relaxed)),
        "weather.type" => {
            let shown = game.weather().and_then(|w| {
                let hash = *w.hashes.get(w.next as usize)?;
                WEATHER_NAMES.iter().position(|name| joaat(name) == hash)
            });
            Value::Index(shown.unwrap_or(0))
        }
        "weather.freeze" => Value::Bool(game.weather().is_some_and(|w| w.forced != u32::MAX)),
        _ => return None,
    })
}

fn apply(id: &str, value: Value) -> Option<Result<Option<String>, String>> {
    let game = GAME.get()?;
    let asked = |request: Request, line: String| -> Result<Option<String>, String> {
        ask(request);
        Ok(Some(line))
    };
    Some(match (id, value) {
        ("player.heal", _) => asked(
            Request::Cheat(CHEAT_HEALTH),
            "Asked the title for its own health cheat.".into(),
        ),
        (id, _) if SPAWNS.contains(&id) => {
            let number = CHEAT_VEHICLES + SPAWNS.iter().position(|s| *s == id).unwrap_or(0) as u32;
            asked(
                Request::Cheat(number),
                format!("Asked the title for its vehicle cheat {number}. Which vehicle each of the nine holds is not known yet."),
            )
        }
        ("player.wanted", Value::Number(level)) => {
            let level = level.round().clamp(0.0, 6.0) as i32;
            // Shown at once; the title's answer replaces it at its next update.
            WANTED.store(level, Ordering::Relaxed);
            asked(Request::Wanted(level), format!("Asked for wanted level {level}."))
        }
        ("player.clear_wanted", _) => asked(Request::Wanted(0), "Asked for the wanted level to be cleared.".into()),
        (id, Value::Bool(on)) if let Some(index) = keep_index(id) => {
            if on {
                KEEP.fetch_or(1 << index, Ordering::Relaxed);
            } else {
                KEEP.fetch_and(!(1 << index), Ordering::Relaxed);
            }
            save();
            asked(Request::Keep { index, on }, format!("{} (kept between starts).", if on { "On" } else { "Off" }))
        }
        ("weapons.loadout", Value::Index(choice)) => {
            let Some(&hash) = LOADOUTS.get(choice) else { return Some(Err("No such loadout.".into())) };
            LOADOUT.store(choice, Ordering::Relaxed);
            asked(
                Request::Act { id: "weapons.loadout", arg: u64::from(hash) },
                format!("Asked for loadout {} ({hash:#010x}); it replaces the weapons carried.", choice + 1),
            )
        }
        ("weapons.remove", _) => asked(
            Request::Act { id: "weapons.remove", arg: u64::from(FISTS_OR_KNIFE) },
            "Asked for fists (or a knife) only.".into(),
        ),
        ("vehicle.power", Value::Number(times)) => {
            let times = (times as f32).clamp(1.0, 50.0);
            POWER.store(times.to_bits(), Ordering::Relaxed);
            let on = times > 1.0;
            set_kept("vehicle.power", on);
            asked(
                Request::Keep { index: keep_index("vehicle.power").unwrap_or(0), on },
                if on { format!("Engine power x{times:.0} while you drive.") } else { "Engine power back to the vehicle's own.".into() },
            )
        }
        ("weapons.impact", Value::Index(choice)) => {
            let choice = choice.min(IMPACTS.len() - 1);
            IMPACT.store(choice, Ordering::Relaxed);
            set_kept("weapons.impact", choice != 0);
            Ok(Some(format!("Impact rounds: {}.", IMPACTS[choice])))
        }
        ("world.gravity", Value::Index(choice)) => {
            let choice = choice.min(GRAVITIES.len() - 1);
            GRAVITY.store(choice, Ordering::Relaxed);
            asked(Request::Act { id: "world.gravity", arg: choice as u64 }, format!("Gravity: {}.", GRAVITIES[choice]))
        }
        ("player.move_rate", Value::Number(rate)) => {
            MOVE_RATE.store((rate as f32).clamp(0.2, 1.15).to_bits(), Ordering::Relaxed);
            Ok(Some("Fast run uses this rate while it is on.".into()))
        }
        ("vehicle.top_speed", Value::Number(limit)) => {
            let bits = (limit as f32).max(0.0).to_bits();
            TOP_SPEED.store(bits, Ordering::Relaxed);
            asked(Request::Act { id: "vehicle.top_speed", arg: u64::from(bits) }, "Asked; it needs the player in a vehicle.".into())
        }
        ("misc.filter", Value::Index(choice)) => {
            FILTER.store(choice.min(FILTERS.len() - 1), Ordering::Relaxed);
            asked(Request::Act { id: "misc.filter", arg: 0 }, "Asked for the colour filter.".into())
        }
        ("misc.filter_strength", Value::Number(strength)) => {
            FILTER_STRENGTH.store((strength as f32).clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
            asked(Request::Act { id: "misc.filter_strength", arg: 0 }, "Asked for the colour filter's strength.".into())
        }
        ("weather.wind", Value::Bool(on)) => match game.weather().map(|w| index_of(&w.hashes, WEATHER_HURRICANE)) {
            _ if !on => asked(Request::WeatherFree, "Asked for the weather to run again.".into()),
            Some(Some(index)) => asked(Request::Weather(index as u32), "Asked for hurricane weather (the strongest wind).".into()),
            Some(None) => Err("The title has no hurricane weather type.".into()),
            None => Err("The title's weather types are not loaded.".into()),
        },
        (id, _) if let Some((id, _)) = ACTS.iter().find(|(act, _)| *act == id) => {
            asked(Request::Act { id, arg: 0 }, "Asked of the title.".into())
        }
        ("player.god", Value::Bool(on)) => {
            // Shown at once; kept up on the title's thread while on.
            GOD.store(on, Ordering::Relaxed);
            save();
            asked(
                Request::God(on),
                if on { "God mode: the title is asked to make the player invincible." } else { "God mode off." }.into(),
            )
        }
        ("player.never_wanted", Value::Bool(on)) => {
            NEVER_WANTED.store(on, Ordering::Relaxed);
            save();
            if game.natives.find(SET_MAX_WANTED_LEVEL).is_some() {
                ask(Request::Act { id: "player.max_wanted", arg: u64::from(on) });
            }
            Ok(Some(if on { "The wanted level is cleared whenever it rises." } else { "The wanted level is the title's again." }.into()))
        }
        ("time.hour", Value::Number(hour)) => {
            let hour = (hour.round() as i32).rem_euclid(24);
            asked(Request::Hour(hour), format!("Asked for {hour}:00."))
        }
        ("time.forward", _) => asked(Request::Hours(1), "Asked for an hour on.".into()),
        ("time.back", _) => asked(Request::Hours(-1), "Asked for an hour back.".into()),
        ("time.paused", Value::Bool(on)) => asked(
            Request::ClockPaused(on),
            if on { "Asked for the clock to stop." } else { "Asked for the clock to run." }.into(),
        ),
        ("time.system", Value::Bool(on)) => {
            CLOCK_SYNC.store(on, Ordering::Relaxed);
            save();
            Ok(Some(if on { "The time of day follows the PC's clock." } else { "The time of day is the title's again." }.into()))
        }
        ("weather.type", Value::Index(choice)) => {
            let Some(name) = WEATHER_NAMES.get(choice) else { return Some(Err("No such weather.".into())) };
            match game.weather().map(|w| (index_of(&w.hashes, joaat(name)), w.hashes.len())) {
                Some((Some(index), _)) => asked(Request::Weather(index as u32), format!("Asked for {name}.")),
                Some((None, count)) => Err(format!("The title has no weather type named {name} (it has {count} types).")),
                None => Err("The title's weather types are not loaded.".into()),
            }
        }
        ("weather.freeze", Value::Bool(on)) => asked(
            if on { Request::WeatherFreeze } else { Request::WeatherFree },
            if on { "Asked for the weather to stay as it is." } else { "Asked for the weather to run again." }.into(),
        ),
        _ => return None,
    })
}

/// A menu number to two decimals (an f32 shown as the f64 the menu keeps).
fn rounded(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// Sets a kept toggle's bit in [`KEEP`] (no save: see [`UNSAVED`]).
fn set_kept(id: &str, on: bool) {
    if let Some(index) = keep_index(id) {
        if on {
            KEEP.fetch_or(1 << index, Ordering::Relaxed);
        } else {
            KEEP.fetch_and(!(1 << index), Ordering::Relaxed);
        }
    }
}

/// Where a kept toggle is in [`KEEPS`].
fn keep_index(id: &str) -> Option<usize> {
    KEEPS.iter().position(|(keep, _)| *keep == id)
}

/// The natives a kept toggle or an action needs.
fn needs(id: &str) -> Option<&'static [u64]> {
    KEEPS.iter().chain(&ACTS).find(|(item, _)| *item == id).map(|(_, needs)| *needs)
}

/// The trainer's toggles kept between starts, in `trainer.ini` in `LARP_DATA_DIR` (else beside the executable).
fn saved_path() -> PathBuf {
    let dir = std::env::var_os("LARP_DATA_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = dir.or_else(|| std::env::current_exe().ok()?.parent().map(PathBuf::from));
    dir.unwrap_or_default().join("trainer.ini")
}

/// The toggles that are on now, as `trainer.ini` keeps them.
fn toggles_now() -> Vec<(&'static str, bool)> {
    let kept = KEEP.load(Ordering::Relaxed);
    [
        ("player.god", GOD.load(Ordering::Relaxed)),
        ("player.never_wanted", NEVER_WANTED.load(Ordering::Relaxed)),
        ("time.system", CLOCK_SYNC.load(Ordering::Relaxed)),
    ]
    .into_iter()
    .chain(KEEPS.iter().enumerate().filter(|(_, (id, _))| !UNSAVED.contains(id)).map(|(i, (id, _))| (*id, kept & 1 << i != 0)))
    .collect()
}

/// The ids a `trainer.ini` has on (`id=1`; `;` and `#` start comments).
fn saved_on(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with([';', '#']))
        .filter_map(|line| line.split_once('='))
        .filter(|(_, on)| on.trim() == "1")
        .map(|(id, _)| id.trim())
        .collect()
}

fn save() {
    let mut text = String::from("; GatorMenu (F4): the toggles turned on again at the next start. 1 on, 0 off.\r\n");
    for (id, on) in toggles_now() {
        text.push_str(&format!("{id}={}\r\n", u8::from(on)));
    }
    let path = saved_path();
    if let Err(why) = std::fs::write(&path, text) {
        log(&format!("{} not saved: {why}", path.display()));
    }
}

/// Turns on what `trainer.ini` has on; the title's thread gives each to the player once there is one.
fn restore() {
    let Ok(text) = std::fs::read_to_string(saved_path()) else { return };
    let on = saved_on(&text);
    for id in &on {
        match *id {
            "player.god" => GOD.store(true, Ordering::Relaxed),
            "player.never_wanted" => NEVER_WANTED.store(true, Ordering::Relaxed),
            "time.system" => CLOCK_SYNC.store(true, Ordering::Relaxed),
            id => {
                if let Some(index) = keep_index(id).filter(|_| !UNSAVED.contains(&id)) {
                    KEEP.fetch_or(1 << index, Ordering::Relaxed);
                }
            }
        }
    }
    println!("game actions   trainer toggles on from {}: {on:?}", saved_path().display());
}

/// Runs `LARP_GAME_ACTIONS_RUN` on a thread of its own, which only queues.
fn run_script(script: Vec<(f32, Command)>) {
    let spawned = std::thread::Builder::new().name("larp-game-actions".into()).spawn(move || {
        let start = std::time::Instant::now();
        for (at, command) in script {
            let wait = Duration::from_secs_f32(at).saturating_sub(start.elapsed());
            std::thread::sleep(wait);
            let request = match command {
                Command::Do(request) => request,
                Command::WeatherNamed(name) => {
                    let found = GAME.get().and_then(Game::weather).and_then(|w| index_of(&w.hashes, joaat(&name)));
                    match found {
                        Some(index) => Request::Weather(index as u32),
                        None => {
                            log(&format!("at {at} s: the title has no weather type named {name}"));
                            continue;
                        }
                    }
                }
            };
            log(&format!("at {at} s: asking {request:?} (updates so far: {})", FRAMES.load(Ordering::Relaxed)));
            ask(request);
        }
    });
    if spawned.is_err() {
        log("the script's thread could not be started");
    }
}

/// With `LARP_GAME_ACTIONS=1`: finds the title's code in the image just mapped, hooks its cheat update and
/// lends the menu the actions. Nothing is changed in the title otherwise.
///
/// # Safety
/// `base` is the title's executable `info` describes, mapped, and none of its code runs yet.
pub unsafe fn install(base: usize, info: &larp_pe::ImageInfo) {
    if !places::wanted() {
        return;
    }
    // SAFETY: forwarded from this function's contract; the hook is a function of this program.
    let (sites, hooked) = unsafe { places::install(base, info, frame_hook as extern "win64" fn() as usize) };
    start(base, info, sites, hooked);
}

/// The rest of [`install`]: the actions, when the hook is in.
fn start(base: usize, info: &larp_pe::ImageInfo, sites: Sites, hooked: Result<(), String>) {
    for line in &sites.missing {
        println!("game actions   not found: {line}");
    }
    if let Err(why) = hooked {
        println!("game actions   off: {why}");
        return;
    }
    let (Some(update), Some(defer)) = (sites.get(Site::CheatsUpdate), sites.get(Site::Defer)) else {
        return;
    };
    let game = Game {
        base,
        size: info.size_of_image as usize,
        // SAFETY: the addresses of the title's functions, found by their patterns.
        cheats_update: unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn()>(base + update) },
        // SAFETY: as above.
        defer: unsafe {
            std::mem::transmute::<usize, unsafe extern "win64" fn(u32, *const Closure)>(base + defer)
        },
        sites,
        // SAFETY: `install`'s contract (the only caller): the mapped image, none of its code running yet.
        natives: unsafe { natives::find(base, info) },
    };
    println!(
        "game actions   natives: {} found by their handlers ({} hashes at two handlers, {} shapes outside a function)",
        game.natives.len(),
        game.natives.repeated,
        game.natives.unplaced
    );
    WORLD_ON.store(
        [PLAYER_PED_ID, GET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()),
        Ordering::Relaxed,
    );
    println!(
        "game actions   on ({}=1): the title's cheat update is hooked; {} of {} things found; log in {}",
        places::ENV,
        game.sites.count(),
        places::SITES,
        out_dir().display()
    );
    if GAME.set(game).is_err() {
        return;
    }
    larp_menu::knobs::provide_game(larp_menu::knobs::GameHook { available, value, apply });
    restore();
    if let Ok(text) = std::env::var("LARP_GAME_ACTIONS_RUN") {
        match parse_script(&text) {
            Ok(script) => run_script(script),
            Err(why) => println!("game actions   LARP_GAME_ACTIONS_RUN not used: {why}"),
        }
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::{CallContext, call_native, model_key, murmur3_x64_128_low, spawn_call_target};

    /// Writes the sum of its arguments, their count and whether both slot arrays are 16-byte aligned (0) into
    /// its first three result slots, as a native handler writes its results.
    unsafe extern "win64" fn adder(context: *mut CallContext) {
        // SAFETY: `call_native`'s context and slots, alive through the call.
        unsafe {
            let c = &*context;
            let args = std::slice::from_raw_parts(c.args, c.count as usize);
            *c.ret = args.iter().sum();
            *c.ret.add(1) = c.count as u64;
            *c.ret.add(2) = (c.args as usize % 16 + c.ret as usize % 16) as u64;
        }
    }

    #[test]
    fn a_native_call_hands_its_handler_the_slots_and_the_count() {
        // SAFETY: a handler of this test's, which takes one call context.
        let out = unsafe { call_native(adder as unsafe extern "win64" fn(*mut CallContext) as usize, &[1, 2, 3]) };
        assert_eq!(out, [6, 3, 0, 0]);
        // SAFETY: as above.
        let none = unsafe { call_native(adder as unsafe extern "win64" fn(*mut CallContext) as usize, &[]) };
        assert_eq!(none, [0, 0, 0, 0]);
    }

    #[test]
    fn model_keys_are_murmur3_x64_128_of_the_lower_cased_name() {
        // The algorithm's published vectors (seed 0, h1): no tail, a tail of five, two blocks and a tail of 11.
        assert_eq!(murmur3_x64_128_low(b""), 0);
        assert_eq!(murmur3_x64_128_low(b"hello"), 0xcbd8_a7b3_41bd_9b02);
        assert_eq!(murmur3_x64_128_low(b"The quick brown fox jumps over the lazy dog"), 0xe34b_bc7b_bc07_1b6c);
        // A block and a tail of three.
        assert_eq!(murmur3_x64_128_low(b"0123456789abcdefXYZ"), 0x99d3_7502_6c4a_901d);
        assert_eq!(model_key("The quick brown fox jumps over the lazy dog"), 0xbce4_e9fe_e2ad_86b3);
        assert_eq!(model_key("SANCHEZ"), model_key("sanchez"));
    }

    #[test]
    fn a_vehicle_cheat_gives_the_spawn_it_calls() {
        // sub rsp, 28h; mov rcx, imm64; call rel32 (+0x40), from a handler at 0x1000.
        let mut code = vec![0x48, 0x83, 0xEC, 0x28, 0x48, 0xB9, 1, 2, 3, 4, 5, 6, 7, 8, 0xE8];
        code.extend_from_slice(&0x40i32.to_le_bytes());
        assert_eq!(spawn_call_target(&code, 0x1000), Some(0x1000 + 19 + 0x40));
        // A call backwards.
        code[15..19].copy_from_slice(&(-0x200i32).to_le_bytes());
        assert_eq!(spawn_call_target(&code, 0x1000), Some(0x1000 + 19 - 0x200));
        // Not the form: another register, a jump in place of the call, or too few bytes.
        let mut other = code.clone();
        other[5] = 0xBA;
        assert_eq!(spawn_call_target(&other, 0x1000), None);
        let mut jump = code.clone();
        jump[14] = 0xE9;
        assert_eq!(spawn_call_target(&jump, 0x1000), None);
        assert_eq!(spawn_call_target(&code[..18], 0x1000), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noclip_moves_along_the_aim_and_up() {
        // Looking north (yaw 0, level): forward is +y, right is +x.
        let aim = aim_direction([0.0, 0.0, 0.0], true);
        let p = noclip_step([0.0; 3], aim, 0.0, [1.0, 1.0, 1.0], 2.0);
        assert!((p[0] - 2.0).abs() < 1e-5 && (p[1] - 2.0).abs() < 1e-5 && (p[2] - 2.0).abs() < 1e-5, "{p:?}");
        assert_eq!(noclip_step([1.0, 2.0, 3.0], aim, 0.0, [0.0; 3], 5.0), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn esp_asks_about_the_player_and_two_rings_within_its_range() {
        let samples = esp_samples([10.0, 20.0, 5.0]);
        assert_eq!(samples.len(), 21);
        assert_eq!(samples[0].0, [10.0, 20.0, 5.0]);
        for (at, radius) in samples {
            let out = ((at[0] - 10.0).powi(2) + (at[1] - 20.0).powi(2)).sqrt();
            assert!(out + radius <= ESP_RANGE, "{out} + {radius}");
        }
    }

    #[test]
    fn the_overlay_draws_a_box_per_mark_and_only_what_is_on() {
        use larp_menu::overlay::Cmd;
        assert!(overlay_cmds(1920.0, &[], false, f32::NAN).is_empty());
        let mark = Mark { top: [0.5, 0.4], bottom: [0.5, 0.6], metres: 12.0 };
        let cmds = overlay_cmds(1920.0, &[mark], true, 10.0);
        let rects = cmds.iter().filter(|c| matches!(c, Cmd::Rect { .. })).count();
        assert_eq!(rects, 4 + 2, "four sides and the crosshair's two bars");
        let texts: Vec<&str> = cmds.iter().filter_map(|c| if let Cmd::Text { text, .. } = c { Some(text.as_str()) } else { None }).collect();
        assert_eq!(texts, ["12 m", "36 km/h  22 mph"]);
    }

    #[test]
    fn names_hash_as_the_title_hashes_them() {
        assert_eq!(joaat("a"), 0xca2e9442);
        // The two weather names the title's own code asks for by hash.
        assert_eq!(joaat("RAIN"), 0x54a69840);
        assert_eq!(joaat("rain"), joaat("RAIN"));
        assert_eq!(joaat("SNOW"), 0xefb6eff6);
        // The menu's nine choices have nine different names.
        let mut hashes: Vec<u32> = WEATHER_NAMES.iter().map(|n| joaat(n)).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), WEATHER_NAMES.len());
    }

    #[test]
    fn a_weather_choice_is_found_by_its_name_in_the_titles_table() {
        let table = [joaat("CLEAR"), 0x1234_5678, joaat("RAIN"), joaat("THUNDER")];
        assert_eq!(index_of(&table, joaat("RAIN")), Some(2));
        assert_eq!(index_of(&table, joaat("Thunder")), Some(3));
        assert_eq!(index_of(&table, joaat("SMOG")), None);
        assert_eq!(index_of(&[], joaat("RAIN")), None);
    }

    #[test]
    fn the_spawn_items_are_the_nine_vehicle_cheats() {
        assert_eq!(SPAWNS.len() as u32, places::CHEATS - CHEAT_VEHICLES);
        const { assert!(CHEAT_HEALTH < CHEAT_VEHICLES) };
        // The menu's own ids, each once.
        let pages = larp_menu::tree::pages();
        let ids: Vec<&str> = pages.iter().flat_map(|p| p.items.iter().map(|i| i.id)).collect();
        for id in SPAWNS {
            assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "{id}");
        }
        for id in [
            "player.heal",
            "player.wanted",
            "player.clear_wanted",
            "player.never_wanted",
            "time.hour",
            "time.forward",
            "time.back",
            "time.paused",
            "time.system",
            "weather.type",
            "weather.freeze",
        ] {
            assert!(ids.contains(&id), "{id}");
        }
    }

    #[test]
    fn script_commands_read() {
        let d = |r| Ok(Command::Do(r));
        assert_eq!(parse_command("info"), d(Request::Info));
        assert_eq!(parse_command(" cheat 2 "), d(Request::Cheat(2)));
        assert_eq!(parse_command("wanted 3"), d(Request::Wanted(3)));
        assert_eq!(parse_command("time 12"), d(Request::Time { hour: 12, minute: 0, second: 0 }));
        assert_eq!(parse_command("time 7 30 15"), d(Request::Time { hour: 7, minute: 30, second: 15 }));
        assert_eq!(parse_command("hours -2"), d(Request::Hours(-2)));
        assert_eq!(parse_command("pause 1"), d(Request::ClockPaused(true)));
        assert_eq!(parse_command("pause 0"), d(Request::ClockPaused(false)));
        assert_eq!(parse_command("weather 4"), d(Request::Weather(4)));
        assert_eq!(parse_command("weather free"), d(Request::WeatherFree));
        assert_eq!(parse_command("weather freeze"), d(Request::WeatherFreeze));
        assert_eq!(parse_command("weather RAIN"), Ok(Command::WeatherNamed("RAIN".into())));
        assert_eq!(
            parse_command("nudge 0 0 1.5"),
            d(Request::Warp { to: [0.0, 0.0, 1.5], relative: true, frames: 30 })
        );
        assert_eq!(
            parse_command("nudge 1 2 3 5000"),
            d(Request::Warp { to: [1.0, 2.0, 3.0], relative: true, frames: 600 })
        );
        assert_eq!(parse_command("spawn Sanchez"), d(Request::Spawn(model_key("sanchez"))));
        assert_eq!(parse_command("spawn 0x10d3"), d(Request::Spawn(0x10d3)));
        assert_eq!(parse_command("god 1"), d(Request::God(true)));
        assert_eq!(parse_command("god 0"), d(Request::God(false)));
        assert_eq!(parse_command("teleport 1 2.5 -3"), d(Request::Teleport { to: [1.0, 2.5, -3.0] }));
        assert_eq!(parse_command("lift 4"), d(Request::Lift(4.0)));
        assert_eq!(parse_command("native 0x6471F11FF69D8A77"), d(Request::Native { hash: 0x6471_F11F_F69D_8A77, args: vec![] }));
        assert_eq!(
            parse_command("native 0x10 1 -1 0xff"),
            d(Request::Native { hash: 0x10, args: vec![1, u64::MAX, 0xff] })
        );
        for wrong in [
            "", "fly", "cheat", "cheat x", "cheat -1", "wanted", "time", "weather", "nudge 1 2", "nudge 1 2 nan", "spawn",
            "spawn 0xzz", "god", "native", "native 10", "native 0x10 x", "teleport 1 2", "teleport 1 2 inf",
        ] {
            assert!(parse_command(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_script_is_times_and_commands() {
        let script = parse_script("90:info; 95.5: time 12 0 0 ;100:weather RAIN;").unwrap();
        assert_eq!(script.len(), 3);
        assert_eq!(script[0], (90.0, Command::Do(Request::Info)));
        assert_eq!(script[1].0, 95.5);
        assert_eq!(script[2].1, Command::WeatherNamed("RAIN".into()));
        assert!(parse_script("").unwrap().is_empty());
        for wrong in ["info", "x:info", "-1:info", "5:fly", "5"] {
            assert!(parse_script(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn times_of_day_are_checked() {
        assert!(valid_time(0, 0, 0) && valid_time(23, 59, 59));
        assert!(!valid_time(24, 0, 0) && !valid_time(-1, 0, 0) && !valid_time(0, 60, 0) && !valid_time(0, 0, 60));
        let (hour, minute, second) = local_time();
        assert!(valid_time(hour, minute, second));
    }

    /// The deferred call's three functions as the title's queue uses them: the argument copied into storage
    /// of the queue's, and the work a no-op while no title is there.
    #[test]
    fn the_closure_copies_its_ticket_and_does_nothing_without_a_title() {
        let closure = Closure {
            data: TICKET.as_ptr().cast(),
            call: deferred,
            copy: copy_ticket,
            drop: drop_ticket,
        };
        assert_eq!(std::mem::size_of::<Closure>(), 32);
        TICKET.store(0x1122_3344, Ordering::Relaxed);
        let mut storage = [0u32; 4];
        // SAFETY: our own functions on our own memory, as the queue calls them.
        unsafe {
            (closure.copy)(storage.as_mut_ptr(), closure.data);
            (closure.copy)(std::ptr::null_mut(), closure.data);
            if GAME.get().is_none() {
                (closure.call)(storage.as_mut_ptr());
            }
            (closure.drop)(storage.as_mut_ptr());
        }
        assert_eq!(storage[0], 0x1122_3344);
        assert!(available("player.wanted").is_none() || on());
    }

    #[test]
    fn trainer_ini_reads_what_is_on_and_skips_comments() {
        let text = "; header\r\nplayer.god=1\r\nplayer.stamina = 1\r\nweapons.no_reload=0\r\n# vehicle.god=1\r\nnonsense\r\n";
        assert_eq!(saved_on(text), ["player.god", "player.stamina"]);
        let saved: Vec<&str> = toggles_now().iter().map(|(id, _)| *id).collect();
        assert!(saved.contains(&"player.god") && saved.contains(&"vehicle.seatbelt"));
    }

    #[test]
    fn every_trainer_id_here_is_a_menu_item_and_the_loadouts_line_up() {
        let pages = larp_menu::tree::pages();
        let items: Vec<&larp_menu::model::Item> = pages.iter().flat_map(|p| &p.items).collect();
        for (id, _) in KEEPS.iter().chain(&ACTS) {
            assert!(items.iter().any(|item| item.id == *id), "{id} is not in the menu");
        }
        let loadout = items.iter().find(|item| item.id == "weapons.loadout").unwrap();
        assert!(matches!(loadout.kind, larp_menu::model::Kind::Choice(names) if names.len() == LOADOUTS.len()));
        assert!(LOADOUTS.contains(&FISTS_OR_KNIFE));
        let filter = items.iter().find(|item| item.id == "misc.filter").unwrap();
        assert!(matches!(filter.kind, larp_menu::model::Kind::Choice(names) if names.len() == FILTERS.len()));
        // Every id held each update is a kept toggle, and the bits fit the mask.
        assert_eq!(frame_mask().count_ones() as usize, EVERY_FRAME.len());
        assert!(KEEPS.len() <= 64);
        let mut ids: Vec<&str> = KEEPS.iter().chain(&ACTS).map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), KEEPS.len() + ACTS.len(), "an id is both kept and an action");
    }
}
