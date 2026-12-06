// SPDX-License-Identifier: GPL-3.0-or-later
//! The SF2 scenario script: a **strict subset** of SF1's scenario line format
//! (`docs/TESTING.md`, "The SF2 scenarios"). One step per line, `#` starts a comment, a `set` line
//! configures the run. An unknown verb, target, setting or operator is a load error that names the
//! file line, never a panic (`AGENTS.md`, "No panics on input").
//!
//! The subset is the design's (`target/sf2-effort/sf2appR/DESIGN.md` section 3): the settings
//! `window`, `windowmode`, `timeout`, `speed`, `campaign`, `seed` (plus `known_failure`); the verbs
//! `wait`, `wait_until`, `expect`, `click`/`rclick`, `move`, `drag`, `wheel`, `key`, `hold`,
//! `capture`, `keep`, `print`, `note`, `quicksave`, `load quick`, `speed` and `handover`; the
//! targets `px`, `frac`, `avatar`, `cell`, `ground`, `ground_near avatar` and `figure tag`.

use sf2_pak::products::Campaign;
use sf_render::LiveKey;

/// The sim's tick rate: `wait 1s` is 10 ticks (the SF2 world's fixed step, `sf2_game::TICK_MS`).
pub const TICKS_PER_SECOND: f64 = 10.0;

/// The window size a scenario that sets none runs at.
pub const DEFAULT_WINDOW: (u32, u32) = (1280, 720);

/// The wall-clock safety net of a scenario that sets no `timeout`, seconds.
pub const DEFAULT_TIMEOUT: f32 = 300.0;

/// What a run is configured with (`set` lines).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The window's size in device pixels.
    pub window: (u32, u32),
    /// Borderless fullscreen over the monitor (a review slice), not a fixed-size window.
    pub borderless: bool,
    /// The run's wall-clock limit, seconds: passing it ends the run with exit 2.
    pub timeout: f32,
    /// Ticks the sim runs per presented frame (the fixed clock; default 1).
    pub speed: u32,
    /// The game runs on the wall clock instead (`set clock real`): a review slice judged by eye.
    pub real_clock: bool,
    /// The campaign the run starts.
    pub campaign: Campaign,
    /// The seed of a new campaign.
    pub seed: u64,
    /// A mark that this scenario fails today because the game is wrong (`set known_failure <why>`).
    pub known_failure: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window: DEFAULT_WINDOW,
            borderless: false,
            timeout: DEFAULT_TIMEOUT,
            speed: 1,
            real_clock: false,
            campaign: Campaign::ShadowWars,
            seed: crate::boot::DEFAULT_SEED,
            known_failure: None,
        }
    }
}

/// How a wait counts time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wait {
    /// Real sim time runs at 10 ticks a second; the driver turns it into ticks.
    Seconds(f32),
    /// Sim ticks.
    Ticks(u64),
    /// Presented frames.
    Frames(u64),
}

/// A comparison operator (`docs/TESTING.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    /// `==` or `=`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// A list or string that holds the value.
    Contains,
    /// A list or string that does not hold it.
    Lacks,
}

impl Cmp {
    /// The operator a word names.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "==" | "=" => Self::Eq,
            "!=" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            "contains" => Self::Contains,
            "lacks" => Self::Lacks,
            _ => return None,
        })
    }

    /// The operator as written in a scenario.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Contains => "contains",
            Self::Lacks => "lacks",
        }
    }
}

/// One side of a comparison. `Var` is a value a `keep` remembered (`%name`); `Null` is what a path
/// reads when the value is not there (`avatar.x` without an avatar).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A number.
    Num(f64),
    /// `true` or `false`.
    Bool(bool),
    /// A word or phrase.
    Str(String),
    /// A `keep`d value, by name.
    Var(String),
    /// A value that is not there.
    Null,
}

impl Value {
    /// The value a scenario word names: a number, `true`/`false`, `%name`, else a string.
    #[must_use]
    pub fn parse(word: &str) -> Self {
        if let Some(name) = word.strip_prefix('%') {
            return Self::Var(name.to_string());
        }
        if let Some(v) = number(word) {
            return Self::Num(v);
        }
        match word {
            "true" => Self::Bool(true),
            "false" => Self::Bool(false),
            _ => Self::Str(word.to_string()),
        }
    }

    /// The value as shown in a message.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Num(v) => format!("{v}"),
            Self::Bool(v) => format!("{v}"),
            Self::Str(v) => v.clone(),
            Self::Var(v) => format!("%{v}"),
            Self::Null => "null".to_string(),
        }
    }
}

/// A polled or checked condition: `<path> <cmp> <value>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cond {
    /// A probe path (`docs/TESTING.md`, "The SF2 scenarios").
    pub path: String,
    /// The operator.
    pub cmp: Cmp,
    /// What it is compared with.
    pub value: Value,
}

impl Cond {
    /// The condition as written in a scenario.
    #[must_use]
    pub fn text(&self) -> String {
        format!("{} {} {}", self.path, self.cmp.word(), self.value.text())
    }
}

/// Where a pointer step points.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Window pixels.
    Px(f32, f32),
    /// Fractions of the window, `0..1`.
    Frac(f32, f32),
    /// The player's avatar.
    Avatar,
    /// A map cell on the ground; the pointer goes to its centre.
    Cell(u16, u16),
    /// An SF2 world point `(x, z)` on the ground.
    Ground(f32, f32),
    /// An SF2 world point this far from the avatar along `x` and `z`.
    GroundNear(f32, f32),
    /// The first living figure with this script tag.
    FigureTag(String),
}

/// A mouse button a step presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    /// The left button (walks the avatar).
    Left,
    /// The middle button (a camera drag).
    Middle,
    /// The right button.
    Right,
}

impl Btn {
    /// The live event's own button.
    #[must_use]
    pub fn button(self) -> sf_render::LiveButton {
        match self {
            Self::Left => sf_render::LiveButton::Left,
            Self::Middle => sf_render::LiveButton::Middle,
            Self::Right => sf_render::LiveButton::Right,
        }
    }
}

/// What a `hold` keeps pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A key of the keyboard.
    Key(LiveKey),
    /// A mouse button.
    Button(Btn),
}

/// One step of a scenario.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `wait Ns|Nt|Nf`.
    Wait(Wait),
    /// `wait_until <path> <cmp> <v> within S`.
    WaitUntil(Cond, f32),
    /// `expect <path> <cmp> <v>`: a failure ends the run with exit 1.
    Expect(Cond),
    /// `move T`.
    Move(Target),
    /// `click [left|middle|right] T`, `rclick T`.
    Click(Btn, Target),
    /// `drag [left|middle|right] T to T`.
    Drag(Btn, Target, Target),
    /// `wheel N`: positive notches (away from the user) zoom in.
    Wheel(f32),
    /// `key NAME`: a press and a release.
    Key(LiveKey),
    /// `hold NAME [S]`: pressed for a while, then released.
    Hold(Held, f32),
    /// `capture NAME` writes `NN_NAME.png` into the run directory.
    Capture(String),
    /// `keep NAME <path>`: remember a probe value for `%NAME`.
    Keep(String, String),
    /// `print <path>`: write a probe value to the log.
    Print(String),
    /// `note TEXT`.
    Note(String),
    /// `quicksave`.
    QuickSave,
    /// `load quick`.
    LoadQuick,
    /// `handover`: the script stops driving; the window is the player's.
    HandOver,
    /// `speed N`: ticks per frame from here on.
    Speed(u32),
    /// `look X Z`: the camera's target jumps to this SF2 ground point.
    Look(f32, f32),
    /// `orbit DEG S`: the camera turns by `DEG` degrees evenly over `S` seconds.
    Orbit(f32, f32),
}

/// One parsed step, with the line it came from and its text for the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The 1-based line in the file.
    pub line: usize,
    /// The line as written (without the comment).
    pub text: String,
    /// What it does.
    pub op: Op,
}

/// A parsed scenario file.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    /// The file's stem.
    pub name: String,
    /// The `set` lines.
    pub settings: Settings,
    /// The steps, in order.
    pub steps: Vec<Step>,
}

impl Scenario {
    /// Parse a scenario. `name` names it in messages (the file stem).
    ///
    /// # Errors
    ///
    /// A word, setting, target or argument a line does not have, with `name:line` and the line.
    pub fn parse(name: &str, source: &str) -> Result<Self, String> {
        let mut settings = Settings::default();
        let mut steps = Vec::new();
        for (i, raw) in source.lines().enumerate() {
            let line = i + 1;
            let text = raw.split('#').next().unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            // A `set` line configures the run; it is not a step.
            let mut w = Words::new(text);
            if w.next() == Some("set") {
                parse_set(&mut settings, &mut w)
                    .map_err(|e| format!("{name}:{line}: {e}: `{text}`"))?;
                continue;
            }
            let op = parse_line(text).map_err(|e| format!("{name}:{line}: {e}: `{text}`"))?;
            steps.push(Step {
                line,
                text: text.to_string(),
                op,
            });
        }
        if let Some(at) = steps.iter().position(|s| s.op == Op::HandOver) {
            if at + 1 != steps.len() {
                return Err(format!(
                    "{name}:{}: a `handover` ends a scenario file; the step after it has nothing \
                     to drive",
                    steps.get(at).map_or(0, |s| s.line)
                ));
            }
        }
        Ok(Self {
            name: name.to_string(),
            settings,
            steps,
        })
    }
}

/// A number, finite.
fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A non-negative duration: `1.5s`, `500ms`, `20t` or `60f`.
fn duration(text: &str) -> Option<Wait> {
    if let Some(count) = text.strip_suffix('t') {
        return count.parse::<u64>().ok().map(Wait::Ticks);
    }
    if let Some(count) = text.strip_suffix('f') {
        return count.parse::<u64>().ok().map(Wait::Frames);
    }
    let (count, scale) = match text.strip_suffix("ms") {
        Some(count) => (count, 0.001),
        None => (text.strip_suffix('s')?, 1.0),
    };
    number(count)
        .map(|v| (v * scale) as f32)
        .filter(|v| *v >= 0.0)
        .map(Wait::Seconds)
}

/// A scenario duration as seconds: `1.5s`, `500ms`, or a bare number of seconds (`set timeout
/// 600`).
fn seconds(text: &str) -> Option<f32> {
    if let Some(Wait::Seconds(v)) = duration(text) {
        return Some(v);
    }
    number(text).map(|v| v as f32).filter(|v| *v >= 0.0)
}

/// A cursor over a line's words.
struct Words<'a> {
    words: std::str::SplitWhitespace<'a>,
}

impl<'a> Words<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            words: text.split_whitespace(),
        }
    }

    fn next(&mut self) -> Option<&'a str> {
        self.words.next()
    }

    fn need(&mut self, what: &str) -> Result<&'a str, String> {
        self.next().ok_or_else(|| format!("{what} is missing"))
    }

    /// The rest of the line, joined by single spaces (it consumes them).
    fn rest(&mut self) -> String {
        self.words.by_ref().collect::<Vec<_>>().join(" ")
    }

    /// No word may follow.
    fn end(&mut self) -> Result<(), String> {
        match self.next() {
            Some(extra) => Err(format!("unexpected `{extra}`")),
            None => Ok(()),
        }
    }
}

fn parse_line(text: &str) -> Result<Op, String> {
    let mut w = Words::new(text);
    let verb = w.need("a step")?;
    match verb {
        "wait" => {
            let word = w.need("a duration")?;
            let wait = duration(word)
                .ok_or_else(|| format!("`{word}` is not a duration (1.5s, 500ms, 20t or 60f)"))?;
            w.end()?;
            Ok(Op::Wait(wait))
        }
        "wait_until" => {
            let cond = parse_cond(&mut w)?;
            let within = match w.next() {
                Some("within") => {
                    let word = w.need("the `within` duration")?;
                    seconds(word).ok_or_else(|| format!("`{word}` is not a duration"))?
                }
                Some(extra) => return Err(format!("unexpected `{extra}` (expected `within S`)")),
                None => 30.0,
            };
            w.end()?;
            Ok(Op::WaitUntil(cond, within))
        }
        "expect" => {
            let cond = parse_cond(&mut w)?;
            w.end()?;
            Ok(Op::Expect(cond))
        }
        "click" => {
            let (btn, target) = optional_button(&mut w)?;
            w.end()?;
            Ok(Op::Click(btn.unwrap_or(Btn::Left), target))
        }
        "rclick" => {
            let target = parse_target(&mut w)?;
            w.end()?;
            Ok(Op::Click(Btn::Right, target))
        }
        "move" => {
            let target = parse_target(&mut w)?;
            w.end()?;
            Ok(Op::Move(target))
        }
        "drag" => {
            let (btn, from) = optional_button(&mut w)?;
            match w.next() {
                Some("to") => {}
                Some(extra) => return Err(format!("unexpected `{extra}` (expected `to`)")),
                None => return Err("`to` is missing".to_string()),
            }
            let to = parse_target(&mut w)?;
            w.end()?;
            Ok(Op::Drag(btn.unwrap_or(Btn::Middle), from, to))
        }
        "wheel" => {
            let word = w.need("the wheel's notches")?;
            let notches = number(word).ok_or_else(|| format!("`{word}` is not a number"))?;
            w.end()?;
            Ok(Op::Wheel(notches as f32))
        }
        "key" => {
            let word = w.need("a key name")?;
            let key = key_named(word).ok_or_else(|| format!("`{word}` is not a key name"))?;
            w.end()?;
            Ok(Op::Key(key))
        }
        "hold" => {
            let word = w.need("a key or `button NAME`")?;
            let held =
                if word == "button" {
                    let name = w.need("a button name")?;
                    Held::Button(button_named(name).ok_or_else(|| {
                        format!("`{name}` is not a button (left, middle or right)")
                    })?)
                } else {
                    Held::Key(key_named(word).ok_or_else(|| format!("`{word}` is not a key name"))?)
                };
            let secs = match w.next() {
                Some(word) => seconds(word).ok_or_else(|| format!("`{word}` is not a duration"))?,
                None => 1.0,
            };
            w.end()?;
            Ok(Op::Hold(held, secs))
        }
        "capture" => {
            let word = w.need("a capture name")?;
            if !word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(format!("`{word}` is not a capture name ([A-Za-z0-9_-])"));
            }
            w.end()?;
            Ok(Op::Capture(word.to_string()))
        }
        "keep" => {
            let name = w.need("the variable's name")?;
            let path = w.need("a probe path")?;
            w.end()?;
            Ok(Op::Keep(name.to_string(), path.to_string()))
        }
        "print" => {
            let path = w.need("a probe path")?;
            w.end()?;
            Ok(Op::Print(path.to_string()))
        }
        "note" => Ok(Op::Note(w.rest())),
        "quicksave" => {
            w.end()?;
            Ok(Op::QuickSave)
        }
        "load" => match w.next() {
            Some("quick") => {
                w.end()?;
                Ok(Op::LoadQuick)
            }
            Some(extra) => Err(format!("unexpected `{extra}` (only `load quick` exists)")),
            None => Err("`load` needs `quick`".to_string()),
        },
        "handover" => {
            w.end()?;
            Ok(Op::HandOver)
        }
        "speed" => {
            let word = w.need("the ticks per frame")?;
            let speed = word
                .parse::<u32>()
                .ok()
                .filter(|v| (1..=64).contains(v))
                .ok_or_else(|| format!("`{word}` is not a speed (1-64 ticks per frame)"))?;
            w.end()?;
            Ok(Op::Speed(speed))
        }
        "look" => {
            let word = w.need("x")?;
            let x = number(word).ok_or_else(|| format!("`{word}` is not a number"))?;
            let word = w.need("z")?;
            let z = number(word).ok_or_else(|| format!("`{word}` is not a number"))?;
            w.end()?;
            Ok(Op::Look(x as f32, z as f32))
        }
        "orbit" => {
            let word = w.need("degrees")?;
            let degrees = number(word).ok_or_else(|| format!("`{word}` is not a number"))?;
            let word = w.need("a duration")?;
            let secs = seconds(word)
                .filter(|v| *v > 0.0)
                .ok_or_else(|| format!("`{word}` is not a positive duration"))?;
            w.end()?;
            Ok(Op::Orbit(degrees as f32, secs))
        }
        other => Err(format!("unknown step `{other}`")),
    }
}

/// A `set` line.
fn parse_set(settings: &mut Settings, w: &mut Words<'_>) -> Result<(), String> {
    let key = w.need("a setting name")?;
    match key {
        "window" => {
            let width = w.need("the width")?;
            let height = w.need("the height")?;
            let width = width
                .parse::<u32>()
                .ok()
                .filter(|v| (320..=16384).contains(v))
                .ok_or_else(|| format!("`{width}` is not a window width (320-16384)"))?;
            let height = height
                .parse::<u32>()
                .ok()
                .filter(|v| (200..=16384).contains(v))
                .ok_or_else(|| format!("`{height}` is not a window height (200-16384)"))?;
            settings.window = (width, height);
        }
        "windowmode" => {
            let word = w.need("`borderless` or `windowed`")?;
            settings.borderless = match word {
                "borderless" | "fullscreen" => true,
                "windowed" => false,
                other => return Err(format!("`{other}` is not `borderless` or `windowed`")),
            };
        }
        "clock" => {
            let word = w.need("`real` or `fixed`")?;
            settings.real_clock = match word {
                "real" => true,
                "fixed" => false,
                other => return Err(format!("`{other}` is not `real` or `fixed`")),
            };
        }
        "timeout" => {
            let word = w.need("a duration")?;
            let value = seconds(word).ok_or_else(|| format!("`{word}` is not a duration"))?;
            if value <= 0.0 {
                return Err("the timeout must be positive".to_string());
            }
            settings.timeout = value;
        }
        "speed" => {
            let word = w.need("the ticks per frame")?;
            settings.speed = word
                .parse::<u32>()
                .ok()
                .filter(|v| (1..=64).contains(v))
                .ok_or_else(|| format!("`{word}` is not a speed (1-64 ticks per frame)"))?;
        }
        "campaign" => {
            let word = w.need("a campaign name")?;
            settings.campaign = crate::boot::campaign_by_name(word)
                .ok_or_else(|| format!("unknown campaign `{word}` (shadowwars or dragonstorm)"))?;
        }
        "seed" => {
            let word = w.need("the seed")?;
            settings.seed = word
                .parse::<u64>()
                .map_err(|_| format!("`{word}` is not a seed"))?;
        }
        "known_failure" => {
            let why = w.rest();
            if why.is_empty() {
                return Err("`known_failure` needs the reason".to_string());
            }
            settings.known_failure = Some(why);
        }
        other => return Err(format!("unknown setting `{other}`")),
    }
    w.end()
}

/// `<path> <cmp> <value>`.
fn parse_cond(w: &mut Words<'_>) -> Result<Cond, String> {
    let path = w.need("a probe path")?;
    let word = w.need("a comparison")?;
    let cmp = Cmp::parse(word)
        .ok_or_else(|| format!("`{word}` is not a comparison (==, !=, <, <=, >, >=, contains)"))?;
    let value = w.need("a value")?;
    Ok(Cond {
        path: path.to_string(),
        cmp,
        value: Value::parse(value),
    })
}

/// A click or drag's optional leading button word, then its target. The caller ends the line.
fn optional_button(w: &mut Words<'_>) -> Result<(Option<Btn>, Target), String> {
    let mut peek = Words {
        words: w.words.clone(),
    };
    let btn = peek.next().and_then(button_named);
    if btn.is_some() {
        // Consume the button word from the real cursor.
        let _ = w.next();
    }
    let target = parse_target(w)?;
    Ok((btn, target))
}

/// The button a word names.
fn button_named(word: &str) -> Option<Btn> {
    Some(match word {
        "left" => Btn::Left,
        "middle" => Btn::Middle,
        "right" => Btn::Right,
        _ => return None,
    })
}

fn parse_target(w: &mut Words<'_>) -> Result<Target, String> {
    let head = w.need("a target")?;
    match head {
        "px" => {
            let x = w.need("the pixel `x`")?;
            let y = w.need("the pixel `y`")?;
            Ok(Target::Px(point(x)?, point(y)?))
        }
        "frac" => {
            let x = w.need("the fraction `x`")?;
            let y = w.need("the fraction `y`")?;
            Ok(Target::Frac(point(x)?, point(y)?))
        }
        "avatar" => Ok(Target::Avatar),
        "cell" => {
            let x = w.need("the cell `x`")?;
            let y = w.need("the cell `y`")?;
            let x = x
                .parse::<u16>()
                .map_err(|_| format!("`{x}` is not a cell coordinate"))?;
            let y = y
                .parse::<u16>()
                .map_err(|_| format!("`{y}` is not a cell coordinate"))?;
            Ok(Target::Cell(x, y))
        }
        "ground" => {
            let x = w.need("the world `x`")?;
            let z = w.need("the world `z`")?;
            Ok(Target::Ground(point(x)?, point(z)?))
        }
        "ground_near" => {
            match w.next() {
                Some("avatar") => {}
                Some(extra) => return Err(format!("unexpected `{extra}` (expected `avatar`)")),
                None => return Err("`ground_near` needs `avatar`".to_string()),
            }
            let dx = w.need("the offset along `x`")?;
            let dz = w.need("the offset along `z`")?;
            Ok(Target::GroundNear(point(dx)?, point(dz)?))
        }
        "figure" => {
            match w.next() {
                Some("tag") => {}
                Some(extra) => return Err(format!("unexpected `{extra}` (expected `tag NAME`)")),
                None => return Err("`figure` needs `tag NAME`".to_string()),
            }
            let tag = w.need("the figure's tag")?;
            Ok(Target::FigureTag(tag.to_string()))
        }
        other => Err(format!("unknown target `{other}`")),
    }
}

/// One coordinate as `f32`.
fn point(word: &str) -> Result<f32, String> {
    number(word)
        .map(|v| v as f32)
        .ok_or_else(|| format!("`{word}` is not a number"))
}

/// The key a name stands for (`docs/TESTING.md`: `w a s d q e up down left right pageup pagedown
/// escape space f5 f9 enter backspace`, plus every letter, digit and function key the app reads).
#[must_use]
pub fn key_named(name: &str) -> Option<LiveKey> {
    let lower = name.to_ascii_lowercase();
    if let Some(digit) = lower.strip_prefix("num") {
        return digit
            .parse::<u8>()
            .ok()
            .filter(|d| *d <= 9)
            .map(LiveKey::Numpad);
    }
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_digit() {
            return c
                .to_digit(10)
                .and_then(|d| u8::try_from(d).ok())
                .map(LiveKey::Digit);
        }
    }
    Some(match lower.as_str() {
        "up" => LiveKey::Up,
        "down" => LiveKey::Down,
        "left" => LiveKey::Left,
        "right" => LiveKey::Right,
        "pageup" | "pgup" => LiveKey::PageUp,
        "pagedown" | "pgdn" => LiveKey::PageDown,
        "escape" | "esc" => LiveKey::Escape,
        "space" => LiveKey::Space,
        "enter" | "return" => LiveKey::Enter,
        "backspace" | "back" => LiveKey::Backspace,
        "tab" => LiveKey::Tab,
        "home" => LiveKey::Home,
        "end" => LiveKey::End,
        "delete" | "del" => LiveKey::Delete,
        "insert" => LiveKey::Insert,
        "shift" => LiveKey::Shift,
        "ctrl" | "control" => LiveKey::Ctrl,
        "alt" => LiveKey::Alt,
        "pause" => LiveKey::Pause,
        "f1" => LiveKey::F1,
        "f2" => LiveKey::F2,
        "f3" => LiveKey::F3,
        "f4" => LiveKey::F4,
        "f5" => LiveKey::F5,
        "f6" => LiveKey::F6,
        "f7" => LiveKey::F7,
        "f8" => LiveKey::F8,
        "f9" => LiveKey::F9,
        "f10" => LiveKey::F10,
        "f11" => LiveKey::F11,
        "f12" => LiveKey::F12,
        _ => return letter(&lower),
    })
}

/// A single letter key.
fn letter(word: &str) -> Option<LiveKey> {
    Some(match word {
        "a" => LiveKey::A,
        "b" => LiveKey::B,
        "c" => LiveKey::C,
        "d" => LiveKey::D,
        "e" => LiveKey::E,
        "f" => LiveKey::F,
        "g" => LiveKey::G,
        "h" => LiveKey::H,
        "i" => LiveKey::I,
        "j" => LiveKey::J,
        "k" => LiveKey::K,
        "l" => LiveKey::L,
        "m" => LiveKey::M,
        "n" => LiveKey::N,
        "o" => LiveKey::O,
        "p" => LiveKey::P,
        "q" => LiveKey::Q,
        "r" => LiveKey::R,
        "s" => LiveKey::S,
        "t" => LiveKey::T,
        "u" => LiveKey::U,
        "v" => LiveKey::V,
        "w" => LiveKey::W,
        "x" => LiveKey::X,
        "y" => LiveKey::Y,
        "z" => LiveKey::Z,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn one(text: &str) -> Op {
        Scenario::parse("t", text)
            .unwrap()
            .steps
            .first()
            .unwrap()
            .op
            .clone()
    }

    #[test]
    fn every_setting_is_read() {
        let s = Scenario::parse(
            "t",
            "set window 1920 1080\nset windowmode borderless\nset timeout 600\nset speed 3\n\
             set campaign dragonstorm\nset seed 7\nset known_failure the map is not drawn yet\n",
        )
        .unwrap();
        assert_eq!(s.settings.window, (1920, 1080));
        assert!(s.settings.borderless);
        assert!((s.settings.timeout - 600.0).abs() < 1e-3);
        assert_eq!(s.settings.speed, 3);
        assert_eq!(s.settings.campaign, Campaign::DragonStorm);
        assert_eq!(s.settings.seed, 7);
        assert_eq!(
            s.settings.known_failure.as_deref(),
            Some("the map is not drawn yet")
        );
        assert!(s.steps.is_empty(), "a `set` line is not a step");
        // Bare numbers are seconds; `500ms` is half a second.
        let ms = Scenario::parse("t", "set timeout 500ms\n").unwrap();
        assert!((ms.settings.timeout - 0.5).abs() < 1e-3);
        let d = Scenario::parse("t", "set timeout 2s\nset windowmode windowed\n").unwrap();
        assert!((d.settings.timeout - 2.0).abs() < 1e-3);
        assert!(!d.settings.borderless);
    }

    #[test]
    fn every_wait_counts_its_unit() {
        assert_eq!(one("wait 5s"), Op::Wait(Wait::Seconds(5.0)));
        assert_eq!(one("wait 20t"), Op::Wait(Wait::Ticks(20)));
        assert_eq!(one("wait 60f"), Op::Wait(Wait::Frames(60)));
        assert_eq!(one("wait 500ms"), Op::Wait(Wait::Seconds(0.5)));
        assert!(Scenario::parse("t", "wait 5\n").is_err(), "no unit");
        assert!(Scenario::parse("t", "wait -1s\n").is_err());
        assert!(Scenario::parse("t", "wait\n").is_err());
    }

    #[test]
    fn a_condition_is_path_operator_and_value() {
        assert_eq!(
            one("expect script.build_failures == 0"),
            Op::Expect(Cond {
                path: "script.build_failures".to_string(),
                cmp: Cmp::Eq,
                value: Value::Num(0.0),
            })
        );
        assert_eq!(
            one("expect map contains P301_Iron_Fields"),
            Op::Expect(Cond {
                path: "map".to_string(),
                cmp: Cmp::Contains,
                value: Value::Str("P301_Iron_Fields".to_string()),
            })
        );
        assert_eq!(
            one("expect script.cutscene == false"),
            Op::Expect(Cond {
                path: "script.cutscene".to_string(),
                cmp: Cmp::Eq,
                value: Value::Bool(false),
            })
        );
        assert_eq!(
            one("expect camera.x != %c"),
            Op::Expect(Cond {
                path: "camera.x".to_string(),
                cmp: Cmp::Ne,
                value: Value::Var("c".to_string()),
            })
        );
        let until = one("wait_until phase == InGame within 240s");
        assert_eq!(
            until,
            Op::WaitUntil(
                Cond {
                    path: "phase".to_string(),
                    cmp: Cmp::Eq,
                    value: Value::Str("InGame".to_string()),
                },
                240.0
            )
        );
        // `within` is optional and 30 s when absent.
        assert_eq!(
            one("wait_until tick > 5"),
            Op::WaitUntil(
                Cond {
                    path: "tick".to_string(),
                    cmp: Cmp::Gt,
                    value: Value::Num(5.0),
                },
                30.0
            )
        );
        for bad in [
            "expect",
            "expect tick",
            "expect tick ==",
            "expect tick ~~ 1",
            "expect tick == 1 extra",
            "wait_until tick == 1 within",
            "wait_until tick == 1 after 5s",
        ] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_target_is_read() {
        assert_eq!(one("move px 100 50"), Op::Move(Target::Px(100.0, 50.0)));
        assert_eq!(one("move frac 0.5 0.25"), Op::Move(Target::Frac(0.5, 0.25)));
        assert_eq!(one("move avatar"), Op::Move(Target::Avatar));
        assert_eq!(one("move cell 12 34"), Op::Move(Target::Cell(12, 34)));
        assert_eq!(
            one("move ground 171.5 318"),
            Op::Move(Target::Ground(171.5, 318.0))
        );
        assert_eq!(
            one("click ground_near avatar 8 0"),
            Op::Click(Btn::Left, Target::GroundNear(8.0, 0.0))
        );
        assert_eq!(
            one("move figure tag pl_HumanAvatar"),
            Op::Move(Target::FigureTag("pl_HumanAvatar".to_string()))
        );
        for bad in [
            "move",
            "move nowhere",
            "move px 1",
            "move px a b",
            "move cell -1 2",
            "move ground_near hero 1 2",
            "move figure 3",
            "move avatar extra",
        ] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_click_and_drag_button_is_read() {
        assert_eq!(
            one("click px 1 2"),
            Op::Click(Btn::Left, Target::Px(1.0, 2.0))
        );
        assert_eq!(
            one("click right px 1 2"),
            Op::Click(Btn::Right, Target::Px(1.0, 2.0))
        );
        assert_eq!(
            one("click middle avatar"),
            Op::Click(Btn::Middle, Target::Avatar)
        );
        assert_eq!(one("rclick avatar"), Op::Click(Btn::Right, Target::Avatar));
        assert_eq!(
            one("drag px 10 10 to px 100 100"),
            Op::Drag(
                Btn::Middle,
                Target::Px(10.0, 10.0),
                Target::Px(100.0, 100.0)
            )
        );
        assert_eq!(
            one("drag left avatar to ground 175 320"),
            Op::Drag(Btn::Left, Target::Avatar, Target::Ground(175.0, 320.0))
        );
        for bad in [
            "click",
            "click sideways avatar",
            "drag avatar",
            "drag avatar px 1 2",
            "rclick",
        ] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn wheel_keys_and_holds_are_read() {
        assert_eq!(one("wheel 2"), Op::Wheel(2.0));
        assert_eq!(one("wheel -1.5"), Op::Wheel(-1.5));
        assert_eq!(one("key e"), Op::Key(LiveKey::E));
        assert_eq!(one("key ESC"), Op::Key(LiveKey::Escape));
        assert_eq!(one("key 3"), Op::Key(LiveKey::Digit(3)));
        assert_eq!(one("key num7"), Op::Key(LiveKey::Numpad(7)));
        assert_eq!(
            one("hold right 1s"),
            Op::Hold(Held::Key(LiveKey::Right), 1.0)
        );
        assert_eq!(
            one("hold button left 500ms"),
            Op::Hold(Held::Button(Btn::Left), 0.5)
        );
        assert_eq!(one("hold w"), Op::Hold(Held::Key(LiveKey::W), 1.0));
        for bad in [
            "wheel",
            "wheel x",
            "key",
            "key nosuchkey",
            "hold",
            "hold nosuchkey",
            "hold button nil",
        ] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_remaining_steps_are_read() {
        assert_eq!(one("capture 01_start"), Op::Capture("01_start".to_string()));
        assert_eq!(
            one("keep p avatar.x"),
            Op::Keep("p".to_string(), "avatar.x".to_string())
        );
        assert_eq!(one("print camera.x"), Op::Print("camera.x".to_string()));
        assert_eq!(
            one("note the opening cutscene runs"),
            Op::Note("the opening cutscene runs".to_string())
        );
        assert_eq!(one("quicksave"), Op::QuickSave);
        assert_eq!(one("load quick"), Op::LoadQuick);
        assert_eq!(one("speed 4"), Op::Speed(4));
        assert_eq!(one("handover"), Op::HandOver);
        for bad in [
            "capture",
            "capture a/b",
            "keep p",
            "print",
            "load",
            "load fast",
            "speed 0",
            "speed 99",
            "handover now",
        ] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn handover_ends_the_file() {
        let ok = Scenario::parse("t", "wait 1s\nhandover\n").unwrap();
        assert_eq!(ok.steps.last().map(|s| &s.op), Some(&Op::HandOver));
        assert!(Scenario::parse("t", "handover\nwait 1s\n").is_err());
    }

    #[test]
    fn the_review_words_are_read() {
        assert_eq!(one("look 355 605"), Op::Look(355.0, 605.0));
        assert_eq!(one("orbit 360 40s"), Op::Orbit(360.0, 40.0));
        let real = Scenario::parse("t", "set clock real\n").unwrap();
        assert!(real.settings.real_clock);
        assert!(
            !Scenario::parse("t", "set clock fixed\n")
                .unwrap()
                .settings
                .real_clock
        );
        for bad in ["set clock slow", "look 1", "orbit 90", "orbit 90 0s"] {
            assert!(Scenario::parse("t", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn comments_and_blank_lines_are_skipped_and_an_error_names_its_line() {
        let s = Scenario::parse(
            "demo",
            "# a comment\n\n  wait 1s   # trailing\n\t# another\n",
        )
        .unwrap();
        assert_eq!(s.steps.len(), 1);
        assert_eq!(s.steps.first().map(|s| s.line), Some(3));
        assert_eq!(s.steps.first().map(|s| s.text.as_str()), Some("wait 1s"));

        let err = Scenario::parse("demo", "wait 1s\nfly to the moon\n").unwrap_err();
        assert!(err.starts_with("demo:2:"), "{err}");
        assert!(err.contains("unknown step `fly`"), "{err}");
        assert!(err.contains("fly to the moon"), "{err}");
    }

    /// Every line a scenario may carry, and a pile of garbage, parse or fail without panicking.
    #[test]
    fn no_line_panics_whatever_it_holds() {
        let good = [
            "set window 1280 720",
            "set windowmode borderless",
            "set timeout 600",
            "set speed 1",
            "set campaign shadowwars",
            "set seed 1",
            "set known_failure why",
            "wait 5s",
            "wait_until phase == InGame within 240s",
            "expect errors == 0",
            "move avatar",
            "click ground_near avatar 8 0",
            "rclick px 3 4",
            "drag px 1 1 to px 2 2",
            "wheel 2",
            "key e",
            "hold right 1s",
            "capture 01_start",
            "keep c camera.x",
            "print tick",
            "note hello world",
            "quicksave",
            "load quick",
            "speed 2",
            "handover",
        ];
        for line in good {
            assert!(Scenario::parse("t", line).is_ok(), "{line}");
        }
        let garbage = [
            "",
            " ",
            "#",
            "###",
            "set",
            "set window",
            "set window 1 2",
            "set window 1280 720 1",
            "set timeout -1",
            "set timeout 0",
            "set speed 0",
            "set campaign nope",
            "set seed x",
            "set known_failure",
            "wait 1x",
            "wait 999999999999999999999t",
            "expect a ~~ b",
            "expect a == \u{1F600}",
            "click 1 2 3",
            "move px NaN NaN",
            "move px inf inf",
            "drag to",
            "key \u{0}",
            "hold",
            "capture name with spaces",
            "\u{FEFF}wait 1s",
            "wait_until",
            "wait_until a == b within -5s",
            "speed 1000000",
            "handover\nhandover",
        ];
        for line in garbage {
            let _ = Scenario::parse("t", line);
        }
        // A very long line of words is a load error, not a stack overflow.
        let long = format!("wait {}", "1".repeat(4096));
        assert!(Scenario::parse("t", &long).is_err());
    }

    #[test]
    fn the_key_names_cover_the_shortcuts() {
        for (word, key) in [
            ("w", LiveKey::W),
            ("a", LiveKey::A),
            ("s", LiveKey::S),
            ("d", LiveKey::D),
            ("q", LiveKey::Q),
            ("e", LiveKey::E),
            ("up", LiveKey::Up),
            ("down", LiveKey::Down),
            ("left", LiveKey::Left),
            ("right", LiveKey::Right),
            ("pageup", LiveKey::PageUp),
            ("pagedown", LiveKey::PageDown),
            ("escape", LiveKey::Escape),
            ("space", LiveKey::Space),
            ("f5", LiveKey::F5),
            ("f9", LiveKey::F9),
            ("enter", LiveKey::Enter),
            ("backspace", LiveKey::Backspace),
            ("p", LiveKey::P),
            ("0", LiveKey::Digit(0)),
            ("9", LiveKey::Digit(9)),
        ] {
            assert_eq!(key_named(word), Some(key), "{word}");
        }
        assert_eq!(key_named("num0"), Some(LiveKey::Numpad(0)));
        assert_eq!(key_named("num10"), None);
        assert_eq!(key_named("zz"), None);
        assert_eq!(key_named(""), None);
        assert_eq!(key_named("10"), None, "a two-digit name is no digit key");
    }

    #[test]
    fn a_value_is_a_number_a_bool_a_variable_or_a_word() {
        assert_eq!(Value::parse("175"), Value::Num(175.0));
        assert_eq!(Value::parse("-1.5"), Value::Num(-1.5));
        assert_eq!(Value::parse("true"), Value::Bool(true));
        assert_eq!(Value::parse("false"), Value::Bool(false));
        assert_eq!(Value::parse("%c"), Value::Var("c".to_string()));
        assert_eq!(Value::parse("Goto"), Value::Str("Goto".to_string()));
        assert_eq!(Value::parse("NaN"), Value::Str("NaN".to_string()));
        assert_eq!(Value::Num(2.0).text(), "2");
        assert_eq!(Value::Var("c".to_string()).text(), "%c");
    }
}
