// SPDX-License-Identifier: GPL-3.0-or-later
//! The registry: every tuning key, once, with its kind, default, scope and meaning.
//!
//! # The anatomy of a key
//!
//! A key is a `const` of [`Key`] in one of the section modules below. The `const`'s name is what the
//! code reads (`camera::EASE_SECONDS`), its `key` field is what a config file writes
//! (`camera.ease_seconds`), and its `meaning` is the line the generated reference
//! (`docs/CONFIG-REFERENCE.md`) prints. The default is the value the game shipped with, so a run
//! without a tuning file behaves exactly like the build before the key existed.
//!
//! # The sections
//!
//! One section per owner of the numbers: the camera/view, the input slop, the audio mixer, the
//! weather, and the map-change effect. A key belongs to the section of the **module that reads it**,
//! not to a product feature, so the reference can be read top to bottom beside the code.
//!
//! # Why a scope per key
//!
//! `Scope::Rules` marks a value the simulation reads. Such a key may only come from a **mod**
//! (`docs/MODS.md` 6.2): a replay or save names its mods, and a player's local file must not be able
//! to change the game's rules between two runs of the same replay. `Scope::Presentation` is free for
//! both layers. The check happens in [`crate::resolve`]; a consumer never tests the scope itself.

use std::path::PathBuf;

/// The section a key belongs to; the part before the `.` in a config file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    /// The standard and third-person view.
    Camera,
    /// Mouse and selection slop.
    Input,
    /// The software mixer and the footstep rule.
    Audio,
    /// The weather state machine and the ground's wetness.
    Weather,
    /// The map-change veil.
    Effects,
    /// The final picture's tone and the cast shadow's strength.
    Render,
    /// The battle's search, its aggro and its reach.
    Combat,
    /// The loot roll, the reach and the stack limit.
    Loot,
    /// Bind points, companions and respawn.
    Campaign,
    /// The fog of war's sight eyes and its decay.
    Fog,
    /// The RTS monument, workers and construction.
    Rts,
    /// The simulation's own pacing (regen, sight stride, AI period).
    Sim,
    /// The Modern light's gains and caps.
    Light,
    /// The LAN session's port, discovery, name and sync-check cadence.
    Net,
}

impl Section {
    /// Every section, in reference order.
    pub const ALL: [Section; 14] = [
        Section::Camera,
        Section::Input,
        Section::Audio,
        Section::Weather,
        Section::Effects,
        Section::Render,
        Section::Combat,
        Section::Loot,
        Section::Campaign,
        Section::Fog,
        Section::Rts,
        Section::Sim,
        Section::Light,
        Section::Net,
    ];

    /// The name a config file writes.
    pub fn name(self) -> &'static str {
        match self {
            Section::Camera => "camera",
            Section::Input => "input",
            Section::Audio => "audio",
            Section::Weather => "weather",
            Section::Effects => "effects",
            Section::Render => "render",
            Section::Combat => "combat",
            Section::Loot => "loot",
            Section::Campaign => "campaign",
            Section::Fog => "fog",
            Section::Rts => "rts",
            Section::Sim => "sim",
            Section::Light => "light",
            Section::Net => "net",
        }
    }

    /// The section from a config file's spelling (case-insensitive).
    pub fn parse(text: &str) -> Option<Section> {
        let text = text.trim();
        Section::ALL
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(text))
    }

    /// One line on what the section holds, for the reference's heading.
    pub const fn summary(self) -> &'static str {
        match self {
            Section::Camera => "the standard and third-person view",
            Section::Input => "the mouse press and selection slop",
            Section::Audio => "the software mixer and the footstep rule",
            Section::Weather => "the weather and the ground's wetness",
            Section::Effects => "the map-change veil",
            Section::Render => "the picture's tone and the cast shadow's strength",
            Section::Combat => "the battle's search, its aggro and its reach",
            Section::Loot => "the loot roll, the reach and the stack limit",
            Section::Campaign => "bind points, companions and respawn",
            Section::Fog => "the fog of war's sight eyes and its decay",
            Section::Rts => "the monument, the workers and the construction",
            Section::Sim => "the simulation's own pacing",
            Section::Light => "the Modern light's gains and caps",
            Section::Net => "the LAN session's port, discovery, name and sync-check cadence",
        }
    }
}

/// The type a key's value has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One decimal number.
    F32,
    /// A comma-separated list of decimals, as long as the default.
    F32List,
    /// A whole number.
    Int,
    /// `true`/`false` (`on`/`off`, `1`/`0`).
    Bool,
    /// Quoted text.
    Text,
}

impl Kind {
    /// The kind's spelling in the reference.
    pub fn name(self) -> &'static str {
        match self {
            Kind::F32 => "f32",
            Kind::F32List => "f32 list",
            Kind::Int => "int",
            Kind::Bool => "bool",
            Kind::Text => "text",
        }
    }
}

/// Who may set a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The user file and mods may set it; the simulation never reads it.
    Presentation,
    /// Only a mod may set it: the simulation reads it, so a replay must name the mod that set it.
    Rules,
}

impl Scope {
    /// The scope's spelling in the reference.
    pub fn name(self) -> &'static str {
        match self {
            Scope::Presentation => "presentation",
            Scope::Rules => "rules",
        }
    }
}

/// A key's default value, with the kind it belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DefaultValue {
    /// [`Kind::F32`].
    F32(f32),
    /// [`Kind::F32List`]; the length is part of the contract.
    F32List(&'static [f32]),
    /// [`Kind::Int`].
    Int(i64),
    /// [`Kind::Bool`].
    Bool(bool),
    /// [`Kind::Text`].
    Text(&'static str),
}

impl DefaultValue {
    /// The kind of this default.
    pub fn kind(self) -> Kind {
        match self {
            DefaultValue::F32(_) => Kind::F32,
            DefaultValue::F32List(_) => Kind::F32List,
            DefaultValue::Int(_) => Kind::Int,
            DefaultValue::Bool(_) => Kind::Bool,
            DefaultValue::Text(_) => Kind::Text,
        }
    }
}

/// One tuning key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// The section (the part before the `.`).
    pub section: Section,
    /// The key (the part after the `.`).
    pub key: &'static str,
    /// The value's type.
    pub kind: Kind,
    /// The value the build ships.
    pub default: DefaultValue,
    /// Who may set it.
    pub scope: Scope,
    /// One line: what the value does. Printed by the reference.
    pub meaning: &'static str,
}

impl Key {
    /// `section.key`, as a config file writes it.
    pub fn path(self) -> String {
        format!("{}.{}", self.section.name(), self.key)
    }

    /// The default rendered the way the reference (and a file) writes it.
    pub fn default_text(self) -> String {
        crate::values::render_default(self.default)
    }
}

/// Declare one section's keys: the `const`s, and `ALL` in reference order.
macro_rules! section_keys {
    ($module:ident, $section:ident, [
        $( ($konst:ident, $name:literal, $kind:ident, $default:expr, $scope:ident, $meaning:literal) ),* $(,)?
    ]) => {
        /// The section's keys.
        pub mod $module {
            use super::{DefaultValue, Key, Kind, Scope, Section};

            $(
                #[doc = $meaning]
                pub const $konst: Key = Key {
                    section: Section::$section,
                    key: $name,
                    kind: Kind::$kind,
                    default: DefaultValue::$kind($default),
                    scope: Scope::$scope,
                    meaning: $meaning,
                };
            )*

            /// Every key of the section, in reference order.
            pub const ALL: &[Key] = &[ $( $konst ),* ];
        }
    };
}

// ---------------------------------------------------------------------------------------------
// camera
// ---------------------------------------------------------------------------------------------

section_keys!(camera, Camera, [
    (
        ZOOM_DISTANCE,
        "zoom_distance",
        F32List,
        &[15.0, 30.0, 45.0, 45.0],
        Presentation,
        "Eye-to-target distance of each zoom step, world units."
    ),
    (
        ZOOM_PITCH_DEGREES,
        "zoom_pitch_degrees",
        F32List,
        &[-27.0, -39.0, -42.0, -70.0],
        Presentation,
        "Pitch of each zoom step in degrees; negative looks down."
    ),
    (
        DEFAULT_ZOOM_STEP,
        "default_zoom_step",
        Int,
        2,
        Presentation,
        "The zoom step a new camera starts in (0 is closest)."
    ),
    (
        EASE_SECONDS,
        "ease_seconds",
        F32,
        0.3,
        Presentation,
        "The camera's easing time constant in seconds."
    ),
    (
        AUTO_NORTH_MAX_RATE,
        "auto_north_max_rate",
        F32,
        2.0,
        Presentation,
        "Auto-north's fastest turn, radians per second."
    ),
    (
        SCROLL_SPEEDS,
        "scroll_speeds",
        F32List,
        &[0.5, 1.5],
        Presentation,
        "The two scroll speeds at the nearest and the furthest distance."
    ),
    (
        KEY_PAN_INPUT,
        "key_pan_input",
        F32,
        25.0,
        Presentation,
        "A held pan key's Move input per second."
    ),
    (
        KEY_ZOOM_INPUT,
        "key_zoom_input",
        F32,
        50.0,
        Presentation,
        "A zoom key's one-shot input."
    ),
    (
        KEY_ROTATE_INPUT,
        "key_rotate_input",
        F32,
        225.0,
        Presentation,
        "A held rotate key's Rotate input per second."
    ),
    (
        WHEEL_FACTOR,
        "wheel_factor",
        F32,
        -0.015,
        Presentation,
        "The mouse wheel's multiplier on a 120-unit notch."
    ),
    (
        BORDER_SCROLL_SPEED,
        "border_scroll_speed",
        F32,
        815.0,
        Presentation,
        "The pointer-at-the-border scroll speed, the original's config.lua value."
    ),
    (
        BORDER_SCROLL_AREA,
        "border_scroll_area",
        F32,
        1.0,
        Presentation,
        "The border-scroll band in pixels (the default)."
    ),
    (
        MIN_CLEARANCE,
        "min_clearance",
        F32,
        5.0,
        Presentation,
        "The ground clearance the standard camera's eye keeps, world units."
    ),
    (
        TERRAIN_K_SLOPE,
        "terrain_k_slope",
        F32,
        -5.0,
        Presentation,
        "Eye-probe terrain smoothing: the weight's slope over the view footprint."
    ),
    (
        TERRAIN_K_OFFSET,
        "terrain_k_offset",
        F32,
        2.0,
        Presentation,
        "Eye-probe terrain smoothing: the weight at the probe itself."
    ),
    (
        THIRD_DISTANCE,
        "third_distance",
        F32,
        8.0,
        Presentation,
        "Third person: the eye-to-pivot distance."
    ),
    (
        THIRD_PITCH_DEGREES,
        "third_pitch_degrees",
        F32,
        -5.0,
        Presentation,
        "Third person: the pitch the view starts with, degrees."
    ),
    (
        THIRD_PITCH_LOW,
        "third_pitch_low",
        F32,
        -1.483_529_8,
        Presentation,
        "Third person: the lowest look pitch, radians (-85 degrees)."
    ),
    (
        THIRD_PITCH_HIGH,
        "third_pitch_high",
        F32,
        0.349_065_84,
        Presentation,
        "Third person: the highest look pitch, radians (+20 degrees)."
    ),
    (
        THIRD_PIVOT_HEIGHT,
        "third_pivot_height",
        F32,
        2.0,
        Presentation,
        "Third person: the pivot sits this far above the hero's ground position."
    ),
    (
        THIRD_PITCH_EASE_SECONDS,
        "third_pitch_ease_seconds",
        F32,
        0.1,
        Presentation,
        "Third person: the pitch's easing time constant in seconds."
    ),
    (
        THIRD_EYE_CLEARANCE,
        "third_eye_clearance",
        F32,
        0.6,
        Presentation,
        "Third person: the least height of the eye above the ground under it."
    ),
    (
        HANDOVER_RANGE,
        "handover_range",
        F32,
        8.0,
        Presentation,
        "The standard camera hands over to third person when the hero is closer than this to the target."
    ),
    (
        RETURN_DISTANCE,
        "return_distance",
        F32,
        15.0,
        Presentation,
        "The distance the standard camera takes when it comes back from third person."
    ),
    (
        LOOK_YAW_PER_PIXEL,
        "look_yaw_per_pixel",
        F32,
        0.005,
        Presentation,
        "Look: yaw radians per pixel of mouse travel."
    ),
    (
        THIRD_LOOK_PITCH_PER_PIXEL,
        "third_look_pitch_per_pixel",
        F32,
        0.001,
        Presentation,
        "Look in third person: pitch radians per pixel of mouse travel."
    ),
    (
        DRAG_PAN_PER_PIXEL,
        "drag_pan_per_pixel",
        F32,
        0.05,
        Presentation,
        "Drag-scroll: Move input per pixel of mouse travel."
    ),
    (
        NEAR,
        "near",
        F32,
        0.5,
        Presentation,
        "The near clip plane, world units."
    ),
    (
        FAR,
        "far",
        F32,
        30_000.0,
        Presentation,
        "The far clip plane, world units."
    ),
]);

// ---------------------------------------------------------------------------------------------
// input
// ---------------------------------------------------------------------------------------------

section_keys!(input, Input, [
    (
        CLICK_SECONDS,
        "click_seconds",
        F32,
        0.3,
        Presentation,
        "A right press shorter than this, and moved less than click_travel, is a click, not a drag."
    ),
    (
        CLICK_TRAVEL,
        "click_travel",
        F32,
        10.0,
        Presentation,
        "The travel in pixels under which a right press still counts as a click."
    ),
    (
        SELECT_SLACK,
        "select_slack",
        F32,
        6.0,
        Presentation,
        "A left press and release closer than this, in pixels per axis, is a click select; further is a box."
    ),
    (
        OBJECT_PICK_RADIUS,
        "object_pick_radius",
        Int,
        2,
        Presentation,
        "How far from an object's anchor (map cells, Chebyshev) a right click still picks it."
    ),
    (
        DOUBLE_CLICK_TICKS,
        "double_click_ticks",
        Int,
        4,
        Presentation,
        "The sim ticks between two clicks that still count as one double click (0.4 s at 10 Hz)."
    ),
    (
        DOUBLE_CLICK_RADIUS,
        "double_click_radius",
        Int,
        12,
        Presentation,
        "How many cells around the clicked figure a double click takes its unit from."
    ),
]);

// ---------------------------------------------------------------------------------------------
// audio
// ---------------------------------------------------------------------------------------------

section_keys!(audio, Audio, [
    (
        SAMPLE_RATE,
        "sample_rate",
        Int,
        44_100,
        Presentation,
        "The mixer's sample rate in Hz (a chosen value, not engine-recovered)."
    ),
    (
        MAX_VOICES,
        "max_voices",
        Int,
        64,
        Presentation,
        "The voice cap; the oldest one-shot is stolen beyond it."
    ),
    (
        MAX_FADES_PER_VOICE,
        "max_fades_per_voice",
        Int,
        8,
        Presentation,
        "Fade segments one voice may hold at once."
    ),
    (
        SMOOTH_SECONDS,
        "smooth_seconds",
        F32,
        0.005,
        Presentation,
        "Time constant of the mixer's gain smoother, in seconds."
    ),
    (
        FOOTSTEP_STRIDE,
        "footstep_stride",
        F32,
        1.25,
        Presentation,
        "World units between two footsteps of a walking figure; one cell (5 units) in four steps."
    ),
]);

// ---------------------------------------------------------------------------------------------
// weather
// ---------------------------------------------------------------------------------------------

section_keys!(
    weather,
    Weather,
    [
        (
            TRANSITION_SECONDS,
            "transition_seconds",
            F32,
            12.0,
            Presentation,
            "How long the weather takes to blend from one state to the next, seconds."
        ),
        (
            ORIGINAL_TRANSITION_SECONDS,
            "original_transition_seconds",
            F32,
            30.0,
            Presentation,
            "The original's weather blend time, seconds (the classic look's value)."
        ),
        (
            HOLD_SECONDS,
            "hold_seconds",
            F32,
            3600.0,
            Presentation,
            "How long one weather state holds before the map's own rule may change it, seconds."
        ),
        (
            SNOW_ACCUM_RATE,
            "snow_accum_rate",
            F32,
            0.010,
            Presentation,
            "How fast the weather's snow amount builds, per tick of the weather state machine."
        ),
        (
            SNOW_MELT_RATE,
            "snow_melt_rate",
            F32,
            0.0025,
            Presentation,
            "How fast the weather's snow amount melts, per tick of the weather state machine."
        ),
        (
            SNOW_COVER_MAX,
            "snow_cover_max",
            F32,
            0.45,
            Presentation,
            "The weather's highest snow cover (0..1)."
        ),
        (
            WET_TICK,
            "wet_tick",
            F32,
            0.25,
            Presentation,
            "The wetness field's step, seconds (the ground's wet map advances this often)."
        ),
        (
            WET_FILL_RATE,
            "wet_fill_rate",
            F32,
            1.0 / 18.0,
            Presentation,
            "How fast rain fills the ground's wet map, per wet tick."
        ),
        (
            WET_DRY_RATE,
            "wet_dry_rate",
            F32,
            1.0 / 240.0,
            Presentation,
            "How fast the ground's wet map dries, per wet tick."
        ),
        (
            POOL_RATE,
            "pool_rate",
            F32,
            1.0 / 9.0,
            Presentation,
            "How fast standing water gathers in a hollow, per wet tick."
        ),
        (
            POOL_INFILTRATE,
            "pool_infiltrate",
            F32,
            0.16,
            Presentation,
            "How much of a hollow's standing water sinks into the ground, per wet tick."
        ),
        (
            POOL_DRY_RATE,
            "pool_dry_rate",
            F32,
            1.0 / 90.0,
            Presentation,
            "How fast a hollow's standing water evaporates, per wet tick."
        ),
        (
            FLOW_SHARE,
            "flow_share",
            F32,
            0.22,
            Presentation,
            "The share of the water that runs downhill from a cell, per wet tick."
        ),
        (
            FLOW_FLAT,
            "flow_flat",
            F32,
            0.02,
            Presentation,
            "The water a flat cell passes on, so a plain drains instead of standing."
        ),
        (
            GROUND_SNOW_ACCUM,
            "ground_snow_accum",
            F32,
            0.010,
            Presentation,
            "How fast the ground's snow cover builds from falling snow, per wet tick."
        ),
        (
            GROUND_SNOW_MELT,
            "ground_snow_melt",
            F32,
            0.0025,
            Presentation,
            "How fast the ground's snow cover melts, per wet tick."
        ),
        (
            SNOW_SELF_MELT,
            "snow_self_melt",
            F32,
            0.005,
            Presentation,
            "The extra melt of a snow layer once the weather has stopped snowing, per wet tick."
        ),
        (
            SNOW_SETTLE_T,
            "snow_settle_t",
            F32,
            1.0,
            Presentation,
            "The snow amount above which the ground counts as fully snow-covered."
        ),
        (
            GROUND_SNOW_MAX,
            "ground_snow_max",
            F32,
            0.45,
            Presentation,
            "The ground's highest snow cover (0..1)."
        ),
    ]
);

// ---------------------------------------------------------------------------------------------
// effects
// ---------------------------------------------------------------------------------------------

section_keys!(
    effects,
    Effects,
    [
        (
            VEIL_EASE_SECONDS,
            "veil_ease_seconds",
            F32,
            0.5,
            Presentation,
            "The map-change veil's blend time constant, seconds."
        ),
        (
            VEIL_FADE_SECONDS,
            "veil_fade_seconds",
            F32,
            0.35,
            Presentation,
            "How long the veil takes to fade the whole screen in or out, seconds."
        ),
    ]
);

// ---------------------------------------------------------------------------------------------
// render
// ---------------------------------------------------------------------------------------------

section_keys!(
    render,
    Render,
    [
        (
            CLOTH_SIMPLIFY_SCREEN_SHARE,
            "cloth_simplify_screen_share",
            F32,
            0.028,
            Presentation,
            "Cloth physics: a figure lower on screen than this share of the screen's height moves its cloth with the body (plain skinning); the cloth runs again above it. The switch has a margin of a tenth either way (0.028: below 54 and above 66 pixels at 2160) and blends over a quarter second. 0: every cloth figure on screen runs full cloth."
        ),
        (
            TONE_SATURATION,
            "tone_saturation",
            F32,
            0.96,
            Presentation,
            "How far the final surface colour is pulled towards its own luminance (a luminance-preserving desaturation); 1 leaves it untouched."
        ),
        (
            SHADOW_GAIN,
            "shadow_gain",
            F32,
            1.33,
            Presentation,
            "The multiplier on the ground's shadow cover and the objects' sun visibility; larger is a deeper cast shadow."
        ),
        (
            HDR_PAPER_WHITE_NITS,
            "hdr_paper_white_nits",
            F32,
            200.0,
            Presentation,
            "The luminance SDR white maps to on an HDR display, in nits: the paper-white level of the HDR present pass."
        ),
    ]
);

// The simulation's own rules (round 47, second pass): the numbers a trace or a replay must
// reproduce. **Only a mod may set them** (`Scope::Rules`, `docs/MODS.md` 6.2): a save or replay
// names its mods, and the user's own file cannot move a rule between two runs. The world reads
// them from its `sf_game::rules::Rules`, built once at creation, never from a global.

section_keys!(
    combat,
    Combat,
    [
        (
            CANDIDATE_RADIUS,
            "candidate_radius",
            Int,
            35,
            Rules,
            "The radius in cells the battle search looks for a target around a figure."
        ),
        (
            CHASE_LIMIT,
            "chase_limit",
            Int,
            40,
            Rules,
            "The heuristic distance beyond which a figure gives up the chase."
        ),
        (
            ENGAGED_AGGRO,
            "engaged_aggro",
            Int,
            10_000,
            Rules,
            "The aggro value at which a figure counts as engaged (hate, defensive reactions, retreat)."
        ),
        (
            PROVOKED_AGGRO,
            "provoked_aggro",
            Int,
            12_000,
            Rules,
            "The aggro a figure is set to when it is struck (the provoked state)."
        ),
        (
            TALK_REACH,
            "talk_reach",
            Int,
            3,
            Rules,
            "How close the avatar must stand to a scripted object to talk to it, cells."
        ),
        (
            DIALOG_DELAY,
            "dialog_delay_ticks",
            Int,
            3,
            Rules,
            "The ticks between reaching a talk target and the dialog opening."
        ),
        (
            CAST_WINDUP_CONSTANT,
            "cast_windup_constant",
            Int,
            6,
            Rules,
            "The engine's cast-windup constant added to a spell's own wind-up time, ticks."
        ),
        (
            FLIGHT_NUMERATOR,
            "missile_flight_numerator",
            Int,
            1400,
            Rules,
            "Missile flight time: distance times this numerator over the denominator, ticks."
        ),
        (
            FLIGHT_DENOMINATOR,
            "missile_flight_denominator",
            Int,
            3000,
            Rules,
            "Missile flight time: the divisor of missile_flight_numerator."
        ),
        (
            SHOOT_FROM,
            "shoot_from",
            Int,
            2,
            Rules,
            "The engine distance from which a manual attack uses the shot instead of the melee blow."
        ),
        (
            FLEE_VIEW,
            "flee_view",
            Int,
            20,
            Rules,
            "The distance at which a frightened creature turns and runs, cells."
        ),
        (
            FLEE_NUDGE,
            "flee_nudge",
            Int,
            2,
            Rules,
            "How far a fleeing creature is nudged away from what frightened it, cells."
        ),
    ]
);

section_keys!(
    loot,
    Loot,
    [
        (
            LOOT_FLAG_DELAY,
            "loot_flag_delay_ticks",
            Int,
            2,
            Rules,
            "The ticks between a corpse's loot flag being set and its drop being rolled."
        ),
        (
            MAX_DROP_ITEMS,
            "max_drop_items",
            Int,
            6,
            Rules,
            "The most items one corpse's drop roll keeps."
        ),
        (
            LOOT_REACH,
            "loot_reach",
            Int,
            3,
            Rules,
            "How close the hero must stand to a lootable object to take from it, cells."
        ),
    ]
);

section_keys!(
    campaign,
    Campaign,
    [
        (
            BIND_SEARCH_RADIUS,
            "bind_search_radius",
            Int,
            10,
            Rules,
            "How far around a bindstone's cell a free standing place is searched for, cells."
        ),
        (
            RESPAWN_HEARTBEAT_TICKS,
            "respawn_heartbeat_ticks",
            Int,
            200,
            Rules,
            "The ticks between a dead hero's respawn heartbeats (the engine's event 7)."
        ),
    ]
);

section_keys!(
    fog,
    Fog,
    [(
        DECAY_PERIOD_TICKS,
        "decay_period_ticks",
        Int,
        60,
        Rules,
        "The ticks explored ground keeps its last seen level before it dims one step."
    ),]
);

section_keys!(
    rts,
    Rts,
    [
        (
            WORK_NEEDED,
            "work_needed",
            Int,
            1000,
            Rules,
            "The work a gathering stroke must accumulate before the worker takes from the object."
        ),
        (
            CLAIM_RANGE,
            "claim_range",
            Int,
            10,
            Rules,
            "How close the avatar must stand to a monument to claim it, cells."
        ),
        (
            POWER_REGEN_PERIOD,
            "power_regen_period",
            Int,
            60,
            Rules,
            "The ticks between a monument's power regeneration steps."
        ),
        (
            SLOT_TIMER,
            "slot_timer",
            Int,
            60,
            Rules,
            "The ticks a monument's summon slot takes."
        ),
    ]
);

section_keys!(
    sim,
    Sim,
    [
        (
            FOOD_PER_PULSE,
            "food_per_pulse",
            Int,
            0x1C71,
            Rules,
            "The food one regen pulse costs an owned figure (0x1C71 = 7281, the engine's fraction)."
        ),
        (
            SIGHT_STRIDE,
            "sight_stride",
            Int,
            16,
            Rules,
            "The ticks between two sight updates of one figure (the stride spreads the cost)."
        ),
        (
            WAIT_TICKS,
            "collision_wait_ticks",
            Int,
            4,
            Rules,
            "The ticks a blocked figure waits before it tries another way round."
        ),
        (
            AI_PERIOD,
            "ai_period",
            Int,
            10,
            Rules,
            "The ticks between the computer player's decisions."
        ),
        (
            AI_KNOWLEDGE,
            "ai_knowledge",
            Int,
            0,
            Rules,
            "What a computer player knows of the enemy: 0 fair (its own fog of war), 1 faithful (the engine's global influence layer)."
        ),
        (
            ALLIED_AURAS,
            "allied_auras",
            Int,
            0,
            Rules,
            "Whether a friendly aura also reaches allied figures (the AllyAuras mod by Somka; 0 = the original's pick for its own figures only)."
        ),
    ]
);

// ---------------------------------------------------------------------------------------------
// net
// ---------------------------------------------------------------------------------------------

section_keys!(
    net,
    Net,
    [
        (
            PORT,
            "port",
            Int,
            25000,
            Presentation,
            "The UDP port the LAN session binds and answers discovery on (ours; the engine's DirectPlay port allocation is not ours)."
        ),
        (
            DISCOVERY,
            "discovery",
            Bool,
            true,
            Presentation,
            "Whether the lobby answers LAN broadcast discovery (off: direct IP joins only)."
        ),
        (
            NAME,
            "name",
            Text,
            "player",
            Presentation,
            "The player name the lobby shows; the shipped value asks the engine's PlayerNameLAN, else the machine's user."
        ),
        (
            SYNC_CHECK_STEPS,
            "sync_check_steps",
            Int,
            16,
            Presentation,
            "How many ticks between two world-hash comparisons in a LAN session (a power of two; the engine's default is 32, ours is 16 to find a divergence sooner)."
        ),
        (
            UPNP,
            "upnp",
            Bool,
            true,
            Presentation,
            "Whether the session's host maps its port on the router with UPnP IGD (internet play in v1; off, or when the router refuses, the join code still works through STUN's hole punch - a symmetric NAT passes neither, and the UI says so)."
        ),
        (
            STUN_SERVERS,
            "stun_servers",
            Text,
            "stun.l.google.com:19302,stun1.l.google.com:19302,stun2.l.google.com:19302",
            Presentation,
            "The STUN servers (host:port, comma-separated) the session asks what the internet sees as its address (RFC 5389; the defaults are Google's public endpoints, which need no account)."
        ),
    ]
);

// ---------------------------------------------------------------------------------------------
// light
// ---------------------------------------------------------------------------------------------

section_keys!(
    light,
    Light,
    [
        (
            SUN_GAIN,
            "sun_gain",
            F32,
            2.0,
            Presentation,
            "The Modern light's sun gain (the Classic light keeps the calibrated tables)."
        ),
        (
            MOON_GAIN,
            "moon_gain",
            F32,
            2.0,
            Presentation,
            "The Modern light's moon gain."
        ),
        (
            NIGHT_GAIN,
            "night_gain",
            F32,
            0.5,
            Presentation,
            "The Modern light's night gain: how much of the sun's light a moonlit night keeps."
        ),
        (
            BOUNCE,
            "bounce",
            F32,
            0.3,
            Presentation,
            "The share of the sun's light the Modern light bounces back from the ground (ambient fill)."
        ),
        (
            GROUND_ALBEDO,
            "ground_albedo",
            F32,
            0.35,
            Presentation,
            "The ground's albedo the Modern light's bounce is computed from."
        ),
        (
            EXPONENT,
            "exponent",
            F32,
            1.35,
            Presentation,
            "The Modern light's falloff exponent between the sunlit and the shaded side."
        ),
        (
            OBJECT_CAP,
            "object_cap",
            F32,
            2.7,
            Presentation,
            "The brightest a lit object may read in the Modern light (the HDR cap before the tonemap)."
        ),
        (
            MAP_CAP,
            "map_cap",
            F32,
            2.0,
            Presentation,
            "The brightest the ground's light map may read in the Modern light."
        ),
        (
            GROUND_TONE,
            "ground_tone",
            Int,
            1,
            Presentation,
            "A correction of the Modern light's ground: 0 off, 1 (the default) bright ground rolls off below white instead of clipping, 2 also holds flat sunlit ground to the original's brightness at that hour."
        ),
        (
            SHADOW_STRENGTH,
            "shadow_strength",
            F32,
            0.96,
            Presentation,
            "How much of the light the Modern light's shadowed ground loses (the light map's shadow term)."
        ),
        (
            NIGHT_EMISSION,
            "night_emission",
            F32,
            1.2,
            Presentation,
            "The Modern light's night emission: how much of an object's own colour a dark scene keeps."
        ),
    ]
);

/// Every section, with its summary and keys, in reference order.
pub const SECTIONS: &[(Section, &str, &[Key])] = &[
    (Section::Camera, Section::Camera.summary(), camera::ALL),
    (Section::Input, Section::Input.summary(), input::ALL),
    (Section::Audio, Section::Audio.summary(), audio::ALL),
    (Section::Weather, Section::Weather.summary(), weather::ALL),
    (Section::Effects, Section::Effects.summary(), effects::ALL),
    (Section::Render, Section::Render.summary(), render::ALL),
    (Section::Combat, Section::Combat.summary(), combat::ALL),
    (Section::Loot, Section::Loot.summary(), loot::ALL),
    (
        Section::Campaign,
        Section::Campaign.summary(),
        campaign::ALL,
    ),
    (Section::Fog, Section::Fog.summary(), fog::ALL),
    (Section::Rts, Section::Rts.summary(), rts::ALL),
    (Section::Sim, Section::Sim.summary(), sim::ALL),
    (Section::Light, Section::Light.summary(), light::ALL),
    (Section::Net, Section::Net.summary(), net::ALL),
];

/// The registry's key slices, in reference order: what a parser searches.
pub const KEY_SLICES: &[&[Key]] = &[
    camera::ALL,
    input::ALL,
    audio::ALL,
    weather::ALL,
    effects::ALL,
    render::ALL,
    combat::ALL,
    loot::ALL,
    campaign::ALL,
    fog::ALL,
    rts::ALL,
    sim::ALL,
    light::ALL,
    net::ALL,
];

/// Every key, in reference order.
pub fn all() -> impl Iterator<Item = Key> {
    SECTIONS
        .iter()
        .flat_map(|(_, _, keys)| keys.iter().copied())
}

/// The number of keys.
pub fn count() -> usize {
    SECTIONS.iter().map(|(_, _, keys)| keys.len()).sum()
}

/// The key `section.key` names, if the registry has it.
pub fn find(section: Section, key: &str) -> Option<Key> {
    find_in(KEY_SLICES, section, key)
}

/// [`find`] over any key slices (a test's small registry, the real one).
pub fn find_in(sections: &[&[Key]], section: Section, key: &str) -> Option<Key> {
    sections
        .iter()
        .flat_map(|keys| keys.iter())
        .find(|k| k.section == section && k.key == key)
        .copied()
}

/// Why this module exists, in one line (carried into the reference and the reports).
pub const REGISTRY_RULE: &str =
    "one const Key per tunable value: the default is the shipped value, and a run without \
a tuning file behaves exactly like the build before the key existed";

/// The file a mod may carry beside its `sfmod.json`, and the user file's name.
pub const FILE_NAME: &str = "tuning.conf";

/// The user file's folder under `%LOCALAPPDATA%`.
pub fn user_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(local).join("OpenForce").join(FILE_NAME))
}
