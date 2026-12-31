# Tuning keys

**Generated** from `crates/sf-config/src/keys.rs`; do not edit by hand. Regenerate with
`OPENFORCE_WRITE_REFERENCE=1 cargo test -p sf-config the_reference_is_current` (from `Rust\`).

These are the numbers the game's code used to keep as constants: the camera's easing, the
weather's rates, the mixer's voice count, the mouse's slop. Every key, its default and what
it does is below.

## Where to put a key

| file | who writes it |
|---|---|
| `%LOCALAPPDATA%\OpenForce\tuning.conf` (`--tuning FILE`, `OPENFORCE_TUNING`) | the player |
| `<mod folder>\tuning.conf` | a mod, beside its `sfmod.json` |

Precedence: the default below, then each enabled mod in load order, then the player's file.
A **presentation** key is free for both. A **rules** key is read by the simulation and may
only come from a mod, so a replay stays reproducible; the player's file cannot set it.

A line that is wrong (unknown key, unknown section, wrong kind) is a warning in the run log:
the key keeps its value and the game starts. `#` or `;` starts a comment.

## The settings file (`openforce.cfg`)

The game's own settings are a second, separate file: the options dialog's
`Section.Key = value` lines plus the paths the game remembers. It is not a tuning file -
it takes no key from the sections below - and the original's `config.lua` is never touched.

| file | who writes it |
|---|---|
| `<exe folder>\sf1\openforce.cfg` (`<exe folder>\openforce.cfg` in an install of 0.3.0 or earlier that was not moved) | the game's options dialog, the setup programme |
| `--config FILE`, `OPENFORCE_CONFIG` | a named file; it wins over everything |
| `%USERPROFILE%\Documents\OpenForce\openforce.cfg` | the older layout: read once, then unused |

The file lives in the OpenForce folder so a copy of the game that carries its folder carries its
settings. These are the keys that are not options-dialog rows:

- `Game.Install` - the player's SpellForce installation (also found in the registry and the
Steam libraries).
- `Game.Gamedata` - the curated game folder the setup programme converted into.
- `Game.SaveDir` - where the savegames and the saved characters go. A **portable** copy -
one with a `saves` folder beside the settings file - records that folder here at install time (or
at the first start) and keeps its saves in it; without the key the usual
`Documents\OpenForce\SAVE` is used. A `--save-dir` flag still wins over the file.

A `tuning.conf` beside the settings file is read like the player's tuning file
(`%LOCALAPPDATA%\OpenForce\tuning.conf`), so a portable copy can carry its tuning too.

## camera — the standard and third-person view

```conf
# Eye-to-target distance of each zoom step, world units.
camera.zoom_distance = 15, 30, 45, 45
# Pitch of each zoom step in degrees; negative looks down.
camera.zoom_pitch_degrees = -27, -39, -42, -70
# The zoom step a new camera starts in (0 is closest).
camera.default_zoom_step = 2
# The camera's easing time constant in seconds.
camera.ease_seconds = 0.3
# Auto-north's fastest turn, radians per second.
camera.auto_north_max_rate = 2
# The two scroll speeds at the nearest and the furthest distance.
camera.scroll_speeds = 0.5, 1.5
# A held pan key's Move input per second.
camera.key_pan_input = 25
# A zoom key's one-shot input.
camera.key_zoom_input = 50
# A held rotate key's Rotate input per second.
camera.key_rotate_input = 225
# The mouse wheel's multiplier on a 120-unit notch.
camera.wheel_factor = -0.015
# The pointer-at-the-border scroll speed, the original's config.lua value.
camera.border_scroll_speed = 815
# The border-scroll band in pixels (the default).
camera.border_scroll_area = 1
# The ground clearance the standard camera's eye keeps, world units.
camera.min_clearance = 5
# Eye-probe terrain smoothing: the weight's slope over the view footprint.
camera.terrain_k_slope = -5
# Eye-probe terrain smoothing: the weight at the probe itself.
camera.terrain_k_offset = 2
# Third person: the eye-to-pivot distance.
camera.third_distance = 8
# Third person: the pitch the view starts with, degrees.
camera.third_pitch_degrees = -5
# Third person: the lowest look pitch, radians (-85 degrees).
camera.third_pitch_low = -1.4835298
# Third person: the highest look pitch, radians (+20 degrees).
camera.third_pitch_high = 0.34906584
# Third person: the pivot sits this far above the hero's ground position.
camera.third_pivot_height = 2
# Third person: the pitch's easing time constant in seconds.
camera.third_pitch_ease_seconds = 0.1
# Third person: the least height of the eye above the ground under it.
camera.third_eye_clearance = 0.6
# The standard camera hands over to third person when the hero is closer than this to the target.
camera.handover_range = 8
# The distance the standard camera takes when it comes back from third person.
camera.return_distance = 15
# Look: yaw radians per pixel of mouse travel.
camera.look_yaw_per_pixel = 0.005
# Look in third person: pitch radians per pixel of mouse travel.
camera.third_look_pitch_per_pixel = 0.001
# Drag-scroll: Move input per pixel of mouse travel.
camera.drag_pan_per_pixel = 0.05
# The near clip plane, world units.
camera.near = 0.5
# The far clip plane, world units.
camera.far = 30000
```

## input — the mouse press and selection slop

```conf
# A right press shorter than this, and moved less than click_travel, is a click, not a drag.
input.click_seconds = 0.3
# The travel in pixels under which a right press still counts as a click.
input.click_travel = 10
# A left press and release closer than this, in pixels per axis, is a click select; further is a box.
input.select_slack = 6
# How far from an object's anchor (map cells, Chebyshev) a right click still picks it.
input.object_pick_radius = 2
# The sim ticks between two clicks that still count as one double click (0.4 s at 10 Hz).
input.double_click_ticks = 4
# How many cells around the clicked figure a double click takes its unit from.
input.double_click_radius = 12
```

## audio — the software mixer and the footstep rule

```conf
# The mixer's sample rate in Hz (a chosen value, not engine-recovered).
audio.sample_rate = 44100
# The voice cap; the oldest one-shot is stolen beyond it.
audio.max_voices = 64
# Fade segments one voice may hold at once.
audio.max_fades_per_voice = 8
# Time constant of the mixer's gain smoother, in seconds.
audio.smooth_seconds = 0.005
# World units between two footsteps of a walking figure; one cell (5 units) in four steps.
audio.footstep_stride = 1.25
```

## weather — the weather and the ground's wetness

```conf
# How long the weather takes to blend from one state to the next, seconds.
weather.transition_seconds = 12
# The original's weather blend time, seconds (the classic look's value).
weather.original_transition_seconds = 30
# How long one weather state holds before the map's own rule may change it, seconds.
weather.hold_seconds = 3600
# How fast the weather's snow amount builds, per tick of the weather state machine.
weather.snow_accum_rate = 0.01
# How fast the weather's snow amount melts, per tick of the weather state machine.
weather.snow_melt_rate = 0.0025
# The weather's highest snow cover (0..1).
weather.snow_cover_max = 0.45
# The wetness field's step, seconds (the ground's wet map advances this often).
weather.wet_tick = 0.25
# How fast rain fills the ground's wet map, per wet tick.
weather.wet_fill_rate = 0.055555556
# How fast the ground's wet map dries, per wet tick.
weather.wet_dry_rate = 0.004166667
# How fast standing water gathers in a hollow, per wet tick.
weather.pool_rate = 0.11111111
# How much of a hollow's standing water sinks into the ground, per wet tick.
weather.pool_infiltrate = 0.16
# How fast a hollow's standing water evaporates, per wet tick.
weather.pool_dry_rate = 0.011111111
# The share of the water that runs downhill from a cell, per wet tick.
weather.flow_share = 0.22
# The water a flat cell passes on, so a plain drains instead of standing.
weather.flow_flat = 0.02
# How fast the ground's snow cover builds from falling snow, per wet tick.
weather.ground_snow_accum = 0.01
# How fast the ground's snow cover melts, per wet tick.
weather.ground_snow_melt = 0.0025
# The extra melt of a snow layer once the weather has stopped snowing, per wet tick.
weather.snow_self_melt = 0.005
# The snow amount above which the ground counts as fully snow-covered.
weather.snow_settle_t = 1
# The ground's highest snow cover (0..1).
weather.ground_snow_max = 0.45
```

## effects — the map-change veil

```conf
# The map-change veil's blend time constant, seconds.
effects.veil_ease_seconds = 0.5
# How long the veil takes to fade the whole screen in or out, seconds.
effects.veil_fade_seconds = 0.35
```

## render — the picture's tone and the cast shadow's strength

```conf
# Cloth physics: a figure lower on screen than this share of the screen's height moves its cloth with the body (plain skinning); the cloth runs again above it. The switch has a margin of a tenth either way (0.028: below 54 and above 66 pixels at 2160) and blends over a quarter second. 0: every cloth figure on screen runs full cloth.
render.cloth_simplify_screen_share = 0.028
# How far the final surface colour is pulled towards its own luminance (a luminance-preserving desaturation); 1 leaves it untouched.
render.tone_saturation = 0.96
# The multiplier on the ground's shadow cover and the objects' sun visibility; larger is a deeper cast shadow.
render.shadow_gain = 1.33
# The luminance SDR white maps to on an HDR display, in nits: the paper-white level of the HDR present pass.
render.hdr_paper_white_nits = 200
```

## combat — the battle's search, its aggro and its reach

```conf
# The radius in cells the battle search looks for a target around a figure.
combat.candidate_radius = 35
# The heuristic distance beyond which a figure gives up the chase.
combat.chase_limit = 40
# The aggro value at which a figure counts as engaged (hate, defensive reactions, retreat).
combat.engaged_aggro = 10000
# The aggro a figure is set to when it is struck (the provoked state).
combat.provoked_aggro = 12000
# How close the avatar must stand to a scripted object to talk to it, cells.
combat.talk_reach = 3
# The ticks between reaching a talk target and the dialog opening.
combat.dialog_delay_ticks = 3
# The engine's cast-windup constant added to a spell's own wind-up time, ticks.
combat.cast_windup_constant = 6
# Missile flight time: distance times this numerator over the denominator, ticks.
combat.missile_flight_numerator = 1400
# Missile flight time: the divisor of missile_flight_numerator.
combat.missile_flight_denominator = 3000
# The engine distance from which a manual attack uses the shot instead of the melee blow.
combat.shoot_from = 2
# The distance at which a frightened creature turns and runs, cells.
combat.flee_view = 20
# How far a fleeing creature is nudged away from what frightened it, cells.
combat.flee_nudge = 2
```

## loot — the loot roll, the reach and the stack limit

```conf
# The ticks between a corpse's loot flag being set and its drop being rolled.
loot.loot_flag_delay_ticks = 2
# The most items one corpse's drop roll keeps.
loot.max_drop_items = 6
# How close the hero must stand to a lootable object to take from it, cells.
loot.loot_reach = 3
```

## campaign — bind points, companions and respawn

```conf
# How far around a bindstone's cell a free standing place is searched for, cells.
campaign.bind_search_radius = 10
# The ticks between a dead hero's respawn heartbeats (the engine's event 7).
campaign.respawn_heartbeat_ticks = 200
```

## fog — the fog of war's sight eyes and its decay

```conf
# The ticks explored ground keeps its last seen level before it dims one step.
fog.decay_period_ticks = 60
```

## rts — the monument, the workers and the construction

```conf
# The work a gathering stroke must accumulate before the worker takes from the object.
rts.work_needed = 1000
# How close the avatar must stand to a monument to claim it, cells.
rts.claim_range = 10
# The ticks between a monument's power regeneration steps.
rts.power_regen_period = 60
# The ticks a monument's summon slot takes.
rts.slot_timer = 60
```

## sim — the simulation's own pacing

```conf
# The food one regen pulse costs an owned figure (0x1C71 = 7281, the engine's fraction).
sim.food_per_pulse = 7281
# The ticks between two sight updates of one figure (the stride spreads the cost).
sim.sight_stride = 16
# The ticks a blocked figure waits before it tries another way round.
sim.collision_wait_ticks = 4
# The ticks between the computer player's decisions.
sim.ai_period = 10
# What a computer player knows of the enemy: 0 fair (its own fog of war), 1 faithful (the engine's global influence layer).
sim.ai_knowledge = 0
# Whether a friendly aura also reaches allied figures (the AllyAuras mod by Somka; 0 = the original's pick for its own figures only).
sim.allied_auras = 0
```

## light — the Modern light's gains and caps

```conf
# The Modern light's sun gain (the Classic light keeps the calibrated tables).
light.sun_gain = 2
# The Modern light's moon gain.
light.moon_gain = 2
# The Modern light's night gain: how much of the sun's light a moonlit night keeps.
light.night_gain = 0.5
# The share of the sun's light the Modern light bounces back from the ground (ambient fill).
light.bounce = 0.3
# The ground's albedo the Modern light's bounce is computed from.
light.ground_albedo = 0.35
# The Modern light's falloff exponent between the sunlit and the shaded side.
light.exponent = 1.35
# The brightest a lit object may read in the Modern light (the HDR cap before the tonemap).
light.object_cap = 2.7
# The brightest the ground's light map may read in the Modern light.
light.map_cap = 2
# A correction of the Modern light's ground: 0 off, 1 (the default) bright ground rolls off below white instead of clipping, 2 also holds flat sunlit ground to the original's brightness at that hour.
light.ground_tone = 1
# How much of the light the Modern light's shadowed ground loses (the light map's shadow term).
light.shadow_strength = 0.96
# The Modern light's night emission: how much of an object's own colour a dark scene keeps.
light.night_emission = 1.2
```

## net — the LAN session's port, discovery, name and sync-check cadence

```conf
# The UDP port the LAN session binds and answers discovery on (ours; the engine's DirectPlay port allocation is not ours).
net.port = 25000
# Whether the lobby answers LAN broadcast discovery (off: direct IP joins only).
net.discovery = true
# The player name the lobby shows; the shipped value asks the engine's PlayerNameLAN, else the machine's user.
net.name = "player"
# How many ticks between two world-hash comparisons in a LAN session (a power of two; the engine's default is 32, ours is 16 to find a divergence sooner).
net.sync_check_steps = 16
# Whether the session's host maps its port on the router with UPnP IGD (internet play in v1; off, or when the router refuses, the join code still works through STUN's hole punch - a symmetric NAT passes neither, and the UI says so).
net.upnp = true
# The STUN servers (host:port, comma-separated) the session asks what the internet sees as its address (RFC 5389; the defaults are Google's public endpoints, which need no account).
net.stun_servers = "stun.l.google.com:19302,stun1.l.google.com:19302,stun2.l.google.com:19302"
```
