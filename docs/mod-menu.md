# The trainer menu (F4)

Larp has an in-game trainer menu, drawn by the runtime over the presented picture. It is on by default;
`LARP_MODMENU=0` turns it off (no thread, no clock override, nothing drawn). Single player only: nothing in it
touches other players, money or anything online.

It is a hand port of the "Mandy" fork's trainer (its `leonida-menu`, `leonida-lua`, `host/trainer.rs` and game
actions; no shared history, so not a merge). The switches are renamed for this tree: Mandy's `LEONIDA_MENU*` are
`LARP_MODMENU*` here, because `LARP_MENU_*` belongs to the F1 settings menu.

It is one of the things the runtime lays over the picture, each on its own key:

| Key | What | Code (`crates/larp-gpu/src/`) | Builds |
|---|---|---|---|
| F1 | the settings menu | `overlay.rs`, `overlay/f1.rs` | all |
| F3, F9 | the stats panel, the performance panel | `overlay/stats.rs`, `overlay/perf.rs` | all |
| F4 | the trainer menu, this document | `host/trainer.rs`, and the crate `crates/larp-menu` | all |

Status: ported to the CNF line (from the older Larp line's port) and built; **not yet run on this line**. What
Mandy observed in its own runs is noted as such below.

Code: `crates/larp-menu` (model, pages, input, run-time settings, CPU painter, a PNG encoder for the previews) and
`crates/larp-gpu/src/host/trainer.rs` (the overlay drawn at present, what the renderer lends the menu, the
screenshot request); `crates/larp-hle/src/modules/gameinput.rs` (`trainer_input`) and `gameinput/mnk.rs` keep the
menu's keys from the title and `modules/clock.rs` serves the title's clock.

Lua mods (`docs/lua-modding.md`) add pages to this menu: the last item of the main menu, Mods, has "Reload Lua mods"
and a page for each page a mod made. They are drawn and moved by this code (`larp_menu::mods`), and a mod's
callbacks run on the mods' own thread, never on the menu's.

## Controls

| Key | Pad | Does |
|---|---|---|
| F4 | RB + d-pad Left | open / close |
| Up, Down or numpad 8, 2 | d-pad Up, Down | move (repeats while held, wraps round) |
| Left, Right or numpad 4, 6 | d-pad Left, Right | change a number or an option |
| Enter or numpad 5 | A | select: open a page, flip a toggle, run an action |
| Backspace or numpad 0 | B | back; on the first page, close |
| Page Up, Page Down | | ten items up or down |
| Alt with W, S, A, D | | move, as the arrows (W, S, A, D alone still walk while the menu is open, and the mouse still turns the camera) |

The menu reads the keys only while one of the runtime's windows is in front, and the pads through XInput. While it is
open those keys are kept from the title (`gameinput.rs`, and so from the stand-in pad the keyboard drives in
`gameinput/mnk.rs`, which also gets no mouse clicks then), and the d-pad, A and B are kept from every pad the title
sees (the menu itself reads XInput pads only); a key still
held when the menu closes stays kept until it is let go, so the Enter or Backspace that closed it does not reach the
game. Closed, the title sees everything as before.

Beside the F1 menu: while the F1 menu is shown it has the keyboard, and the trainer reads the pads only, so the
arrows move one menu and not two.

A thread of its own samples the keys and pads and paints the menu on the CPU only when it changes. A present asks one
word what there is to do for the menu (`larp_menu::work()`: a bit while the menu is open, a bit while a screenshot
is asked for, a bit while a Lua mod draws), so a present with the menu closed pays one atomic load; the thread is
started and the picture's height told when the presenter is made.

`LARP_MODMENU_OPEN=1` starts the menu open on its first page, for a test that cannot press F4. It stays open until
F4, Backspace or B closes it.

## Look

The classic single-player trainer layout, drawn by the runtime's own code: a blue gradient banner with the title in a
script face, a black bar with the page's caption and `n / N`, dark translucent rows with white text, the selected
row light with dark text, `>` on rows that open a page, on/off boxes for toggles, `< value >` for numbers and
options on the selected row, and a box with the selected item's help (amber when the item cannot work). 432 x 108 px
banner, 36 px rows, 11 rows at once, 28 px from the top-left corner, all at a 1080-line picture and scaled with the
picture's height (and with Settings, Menu, Menu size). While a panel is shown in the top-left corner (F9's, or F3's)
the menu starts 8 px below it (`overlay::top_left_bottom`). The highlight slides from row to row: two layers are painted (all
rows unselected, all rows selected) and the shader shows the second inside the band.

Where it is drawn: one blended quad onto the swap chain's buffer, after the title's picture is there and before
`Present`, in the same list and right after the layer's panels, on both the plain present and frame generation's
own shows (`dlssfg.rs`), so a generated frame has it too. Screenshots are read back before the overlays are drawn and show the title's picture alone.

Fonts: the system's own, rasterised at run time by GDI (`GetGlyphOutlineW`): Segoe Script Bold for the banner,
Segoe UI and Segoe UI Semibold for the rows. Nothing of a font is in the repository or the build. Off Windows (and in
the model's tests) a built-in 5x7 dot font is used. No asset of any game is used: the look was reproduced from
scratch, as Mandy records (the ScriptHookV NativeTrainer sample has no licence that allows reuse).

## What works

| Page, item | What it does | Where |
|---|---|---|
| Settings, Display, Sharpen strength | the renderer's sharpening of the upscaled picture, 0 to 1 in steps of 0.05: the same setting as the F1 menu's Sharpening (`crate::sharpen`), changed live. The F1 menu shows its own saved value until it is reopened; the trainer does not save. | `knobs::SHARPNESS`, `host/trainer.rs` |
| Settings, Display, FPS panel | shows and hides the stats panel (F3 does the same) | `knobs::PANEL`, `overlay/stats.rs` |
| Settings, Menu, Menu size | 0.6x to 1.6x | `knobs::MENU_SCALE` |
| Misc, Save screenshot | the next presented frame, without the menus or the panel, as a PNG in `LARP_SCREENSHOTS`, else the title's screenshots folder beside its saves (as `XAppCaptureTakeScreenshot`'s are, through `crate::screenshot`). A folder inside this repository is refused. | `host/trainer.rs`, `screenshot.rs` |
| World, Game speed / Slow motion | the rate of the title's `QueryPerformanceCounter` (0.1x to 2x; slow motion: one third) | `larp-hle/src/modules/clock.rs` |
| Settings, About | the controls | |

Dimmed, with the reason in the help box:

- **Misc, Frame-rate cap**: this tree's cap is the F1 menu's FRAME RATE CAP (`LARP_MENU_FPS`), applied at the next
  start; nothing changes it while running yet, so `knobs::FPS_CAP` has no owner.
- **Misc, Frame recording**: the recorder (`LARP_RECORD=<folder>`) is set at start, not switched while running.

Game speed is experimental: the runtime serves the title's `QueryPerformanceCounter` import (from
`api-ms-win-core-profile-*`; nothing else in `larp-hle` served it) and scales it continuously, so the title's time
never jumps. Mandy counted the executable reading the processor's time-stamp counter directly too (`rdtsc`), which no
import reaches; what the title times that way keeps its pace. Until the rate is first changed, the host's count is
passed through unchanged. With `LARP_MODMENU=0` the import is not served.

## Game actions: the title's own cheat system

`LARP_GAME_ACTIONS=1` (off by default) makes these items real. They are done by the title's own code, on the
title's own thread, at the place where the title runs its own cheats; a thread of ours only queues what was asked.

| Page, item | What is asked of the title |
|---|---|
| Player, Wanted level / Clear wanted level | its function that sets a ped's wanted level, with the flags its own two wanted cheats pass; a clear also calls CLEAR_PLAYER_WANTED_LEVEL |
| Player, Never wanted | the same, to 0, whenever the level is above 0 |
| Player, Heal and armour | cheat 2 of its table, through its dispatcher |
| Player, God mode | SET_ENTITY_INVINCIBLE on PLAYER_PED_ID's reference (natives, below), kept up after a respawn |
| Time, Hour / Hour forward / Hour back / Sync with system | its function that sets the time of day |
| Time, Clock paused | the byte its clock's rate function tests |
| Weather, Weather / Freeze weather | its function that forces a weather type by index (looked up by the type's name), and the one that lets it run again |
| Vehicle, Spawn vehicle, nine items | cheats 7 to 15 of its table; which vehicle each holds is not known: the labels are the menu's |
| Teleport (and `larp.teleport`) | SET_ENTITY_COORDS on the player, in the world's coordinates |
| Teleport, Save position (and `larp.player_position()`) | GET_ENTITY_COORDS on the player, read on the title's thread a few times a second |
| Player, Unlimited stamina / Unlimited focus | _RESTORE_PED_STAMINA to _GET_PED_MAX_STAMINA; VI_CHARGE_SPECIAL_ABILITY for ability types 0 and 1 (fourth argument true), twice a second |
| Player, Fast run / Invisible / No ragdoll | SET_PED_MOVE_RATE_OVERRIDE 1.15 every update (the engine's limit); SET_ENTITY_VISIBLE; SET_PED_CAN_RAGDOLL |
| Weapons, Infinite ammo / No reload | _REFILL_AMMO_IN_CURRENT_PED_WEAPON and SET_PED_AMMO_BY_TYPE 9999 for the 17 ammo types the scripts pass; SET_PED_INFINITE_AMMO_CLIP |
| Weapons, Weapon loadout / Remove all weapons | _GIVE_WEAPON_COLLECTION_TO_PED with one of the scripts' 28 collections (it replaces what is carried); "fists_or_knife" |
| Vehicle, Repair / Clean / Flip upright | SET_VEHICLE_FIXED, SET_VEHICLE_DIRT_LEVEL 0, SET_VEHICLE_ON_GROUND_PROPERLY on GET_VEHICLE_PED_IS_USING's vehicle |
| Vehicle, Indestructible / Speed boost / Seatbelt | SET_ENTITY_INVINCIBLE and MODIFY_VEHICLE_TOP_SPEED 100 on the vehicle in use; SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE |
| Player, Keep health / Max health 200 / Unlimited breath / Ignored / Police ignore / No gravity / Freeze / Clean up / Put out fire / Bring other character | GET/SET_ENTITY_HEALTH, SET_PED_MAX_HEALTH, SET_PED_MAX_TIME_UNDERWATER and _IN_WATER, SET_EVERYONE_IGNORE_PLAYER, SET_POLICE_IGNORE_PLAYER, SET_PED_GRAVITY, FREEZE_ENTITY_POSITION, CLEAR_PED_BLOOD_DAMAGE/WETNESS and SET_PED_SWEAT, STOP_ENTITY_FIRE, VI_GET_SECONDARY_PLAYER_PED and SET_ENTITY_COORDS |
| Weapons, Refill / Drop / Keep weapons on death | the infinite-ammo calls once; MAKE_PED_DROP_WEAPON; SET_PED_DROPS_WEAPONS_WHEN_DEAD |
| Vehicle, Auto repair / Engine off / Speed burst / Stop / Top speed limit / Doors / Tyres / Invisible / No gravity / Launch / Put out fire | SET_VEHICLE_FIXED below 900 health, SET_VEHICLE_ENGINE_ON, SET_VEHICLE_FORWARD_SPEED, SET_ENTITY_MAX_SPEED, SET_VEHICLE_DOOR_OPEN / DOORS_SHUT, SET_VEHICLE_TYRE_BURST / FIXED, SET_ENTITY_VISIBLE, SET_VEHICLE_GRAVITY, SET_ENTITY_VELOCITY, STOP_ENTITY_FIRE |
| World, No traffic / No pedestrians (every update) / No police, trains, boats / Everyone flees / Clear area / Put out fires | the density multipliers at 0, SET_CREATE_RANDOM_COPS, SET_RANDOM_TRAINS / BOATS, SET_ALL_RANDOM_PEDS_FLEE_THIS_FRAME, CLEAR_AREA (50 m, the scripts' mask), STOP_FIRE_IN_RANGE |
| Weather, Strong wind | the title's HURRICANE type, forced as Weather forces one |
| Teleport, To waypoint / Remove waypoint | IS_WAYPOINT_ACTIVE, _GET_WAYPOINT_COORDS, SET_ENTITY_COORDS (the vehicle too); SET_WAYPOINT_OFF |
| Misc, No camera shake / Colour filter (+ strength, keep) / Clear screen effects / Next radio station | STOP_GAMEPLAY_CAM_SHAKING, SET_TRANSITION_TIMECYCLE_MODIFIER with the patch presets' modifiers, ANIMPOSTFX_STOP_ALL and CLEAR_TIMECYCLE_MODIFIER, SKIP_RADIO_FORWARD |
| Player, God mode / Never wanted (more) / Vehicle, Indestructible (more) | also SET_ENTITY_CAN_BE_DAMAGED; SET_MAX_WANTED_LEVEL 0 (the title's own limit put back when off); SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED and SET_VEHICLE_TYRES_CAN_BURST |
| Player, Noclip | each update: FREEZE_ENTITY_POSITION, SET_ENTITY_COLLISION off, SET_ENTITY_COORDS where the keys moved it along GET_GAMEPLAY_CAM_ROT, SET_ENTITY_HEADING; SET_ENTITY_ALPHA see-through; invincible until it lands after |
| Vehicle, Engine power / Speedometer | SET_VEHICLE_CHEAT_POWER_INCREASE each update; GET_ENTITY_SPEED on the overlay |
| Weapons, Impact rounds | IS_PED_SHOOTING, a line probe along the camera's aim (START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, GET_SHAPE_TEST_RESULT), then ADD_EXPLOSION, START_SCRIPT_FIRE, SET_ENTITY_COORDS or SET_ENTITY_HEALTH 0 there |
| World, Gravity / Lightning strike / Clean up blood | SET_GRAVITY_LEVEL 0 to 3; FORCE_LIGHTNING_FLASH; REMOVE_DECALS_IN_RANGE 50 m |
| World, Nearby person (page) | GET_CLOSEST_PED within 30 m, then TASK_FLEE_PED, TASK_COMBAT_PED, TASK_HANDS_UP, TASK_COWER (with SET_BLOCKING_OF_NON_TEMPORARY_EVENTS and SET_PED_KEEP_TASK), FREEZE_ENTITY_POSITION, SET_ENTITY_HEALTH 0, or SET_ENTITY_AS_MISSION_ENTITY and DELETE_PED |
| Teleport, Undo teleport | the place before the last teleport, back through SET_ENTITY_COORDS |
| Misc, ESP / Crosshair | GET_CLOSEST_PED at 21 places around the player every 15 updates (not GET_PED_NEARBY_PEDS: it needs a script context this hook lacks, and faulted), GET_SCREEN_COORD_FROM_WORLD_COORD for each head and feet every other; drawn on the overlay by a thread of ours, twenty times a second while on |

The teleports pass SET_ENTITY_COORDS (true, false, false, false, -1) as the reference trainer does: with the first
flag false the native ends the ped's tasks, and repeated quickly that faulted in the title.

The toggles (god mode, never wanted, sync with system and the kept ones above) are saved to `trainer.ini` in
`LARP_DATA_DIR` (else beside `FloridaMan.exe`) whenever one changes, and are on again at the next start, given to the
player once there is one. The argument forms are modpapi/scripthook-vi's reference trainer's, which it saw work in
the title; this runtime has not yet been seen running each one.

`crates/larp-loader/src/game_actions.rs` has the places and the hook, `crates/larp-loader/src/natives.rs` the
natives, `apps/larp/src/game_actions.rs` the work, and `knobs::GameHook` lends it to the menu.

How it works (Mandy's findings on the 1.0.2.1 executable, read locally, nothing of it copied):

- The title's cheat input function is called once a frame from one place in its update graph. That one `call` is
  rewritten to call ours, which calls the title's function and then hands the title's own deferred-call queue (the
  one its typed cheats go through) a closure of ours. So our work runs exactly where a cheat of the title's would,
  never on a thread of ours.
- Every place is named by a short pattern of its bytes (`??` for what another build changes) that must be in the
  image's code exactly once; what a place gives (a function, a global, a number) is read from the mapped image. The
  hook's call is checked byte for byte before it is written (`crates/larp-loader/src/pattern.rs`). A place that is
  not found leaves its items saying so; the hook and the deferred call must be found or nothing is changed.
- The script natives are found by their handlers' shape: each checks its argument count first and, on a negative one,
  stores its own 64-bit hash where the result goes. `natives::scan` reads that hash from every handler, so a native
  is called by its hash (the hashes of modpapi/scripthook-vi's native database, CC BY 4.0; the shape, the call
  context and the model key's form are kylepelham/El1xr's findings, GPL-3.0).
- `spawn` calls the function the vehicle cheats call with another model's key (the low 64 bits of
  MurmurHash3_x64_128 of the lower-cased name).

Mandy saw these work in its runs (weather, time, wanted level, health, spawns, god mode, the native teleport). It also
saw the title stop when the time of day was set while it was still loading: scripts set the time once the world is
there. A panic in our own work stops the work, not the title.

### Trying it without the keyboard

`LARP_GAME_ACTIONS_RUN="<seconds>:<command>;..."` asks for commands that many seconds after the start: `info`,
`cheat <n>`, `wanted <n>`, `time <h> [m [s]]`, `hours <n>`, `pause <0|1>`, `weather <index|NAME|freeze|free>`,
`nudge <dx> <dy> <dz> [frames]`, `spawn <model name|0x key>`, `god <0|1>`, `teleport <x> <y> <z>`,
`lift <metres>` and `native <0x hash> [slots]`. Everything asked and done is written to
`%TEMP%\larp-actions\log.txt` (addresses of the run: never for the repository).
`LARP_GAME_ACTIONS_WARP=1` lets a teleport write the ped's position on the title's thread instead (an experiment).

## Teleport by memory

Without the game actions, the Teleport page and `larp.teleport` write the player's position into the title's
memory (`apps/larp/src/player.rs`): every transform listed in a paths file (`%TEMP%\larp-player\paths.txt`, or
`LARP_PLAYER_PATHS=<file>`; pointer chains from the image, for one build only) is moved and held for a few seconds.
Mandy's finder that writes such a file (`LARP_FIND_PLAYER`, `player_find.rs`) and its script-table scan
(`LARP_NATIVE_SCAN`, `native_scan.rs`) are diagnostics research tools reachable from neither the menu nor Lua and
are not ported; Mandy found the memory route unreliable anyway (it moved a camera copy). Use the game actions.

`LARP_TELEPORT=<delay s>,x,y,z[,hold ms]` teleports once; `LARP_TELEPORT_LIFT=<m>` is added to z;
`LARP_VICE_CITY=x,y,z` (or `vice.txt` beside the paths) is the target of "To Vice City".

## What is not there yet

Items the game actions do not reach say why and show dimmed (`GameActions`, `actions.rs`).

Not possible through natives at all (none found in the database, or the engine refuses): giving single weapons or
items (drugs, marked bills) and suppressors (the async item native needs a script task this hook cannot make), cash
(SET_PED_MONEY is loot a ped drops, not the balance), recoil, bullet spread, fire or explosive ammo, super jump,
noise, vehicle paint, hair, muscle and body fat, consumables that are never used up, moon gravity, blackout, hiding
the HUD and the mobile radio. Nearby-entity actions (kill or launch nearby peds and vehicles) need an entity list the
hook does not have; switching the story character needs a script call; free camera and playing as other models are
untried even by the reference trainer. Mandy's `player_context.rs` (what the player is in, for the keyboard and mouse layout) is not ported: this
tree's `gameinput` has no player context to tell.

## Tests

- `cargo test -p larp-menu`: the model, key repeat and debounce, which keys are kept from the title, the clock's
  continuity, the pages, settings lent by an owner, the painter's layout, the PNG encoder, GDI glyphs (Windows).
- `cargo test -p larp-gpu --lib host::trainer`: draws the menu with the overlay's own pipeline onto an offscreen
  D3D12 texture, reads it back and saves a PNG (`LARP_MODMENU_PREVIEW=<path>`, else `larp-menu-preview.png` in
  the temporary folder). Skipped without a D3D12 device.
- `cargo test -p larp-hle --lib clock`: the title's clock.
- `cargo test -p larp-loader --lib game_actions pattern natives`: the places on made-up code and the hook on
  made-up code that runs; with `LARP_GAME_DIR` set, every place once in the retail executable.
- `cargo test -p larp game_actions`: the script's commands, the weather names and their hashes, the model keys.
- `cargo run -p larp-menu --example preview -- <out.png> [height] [main|player|display]`: the menu painted on the
  CPU alone.

None of these runs the title.
