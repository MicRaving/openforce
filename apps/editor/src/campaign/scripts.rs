// SPDX-License-Identifier: GPL-3.0-or-later
//! What a map's scripts say: its quests, its dialogs and its quest rewards.
//!
//! The map platform's Lua (`script/p<platform>/`, `CAMPAIGN-MAPS` §1) is the only place a dialog
//! and a quest step exist; the *text* they show and the *definitions* are data
//! (`crate::campaign::data`). The dialog DSL (`docs/spec/DIALOG-01.md` -01/-02) is a flat list of
//! calls in a state-machine script:
//!
//! ```text
//! OnBeginDialog { Conditions, Actions }          an entry point
//! OnAnswer { N; Conditions, Actions }            the handler for answer N
//! OnEndDialog { OnlyOnce, Conditions, Actions }  runs when the dialog ends
//! Say { Tag, String, Color }                     an NPC line (Tag is the speech/text key)
//! OfferAnswer { Tag, String, AnswerId, Color }   a player choice
//! Answer { Tag, String, AnswerId, Color }        a forced continuation
//! EndDialog()                                    ends the dialog here
//! ```
//!
//! and the quest steps are `QuestBegin`/`QuestSolve`/`QuestChangeState`/`QuestState` with a
//! `QuestId` field (`QUEST-01-4`, `DIALOG-01-13`). A quest's reward is a flag the script sets
//! (`SetRewardFlagTrue{Name=…}`) and `GdsQuestRewards.lua` pays for
//! (`QuestRewardsP<platform> = { Flag = { XP = {n}, Items = {…}, Money = {…} } }`, `DIALOG-01-13`).
//!
//! The scan reads tokens, not raw text, so a `Say` inside a comment or a string is never a
//! handler; it is a **view-level** reader: it reports what the scripts name, it does not run them.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use sf_lua::{Lexed, Token};

use crate::campaign::data::CampaignData;
use crate::script::sources::lua_files;

/// The calls that name a quest and carry its id (`QUEST-01-4`).
pub const QUEST_CALLS: [&str; 4] = ["QuestBegin", "QuestSolve", "QuestChangeState", "QuestState"];

/// The handler kinds of the dialog DSL (`DIALOG-01-02`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HandlerKind {
    Begin,
    Answer,
    EndDialog,
}

impl HandlerKind {
    pub fn label(self) -> &'static str {
        match self {
            HandlerKind::Begin => "OnBeginDialog",
            HandlerKind::Answer => "OnAnswer",
            HandlerKind::EndDialog => "OnEndDialog",
        }
    }
}

/// Which of the three line calls a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Say,
    Offer,
    Answer,
}

impl LineKind {
    pub fn label(self) -> &'static str {
        match self {
            LineKind::Say => "Say",
            LineKind::Offer => "OfferAnswer",
            LineKind::Answer => "Answer",
        }
    }
}

/// One line of a dialog handler, as the script declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptLine {
    pub kind: LineKind,
    /// The speech/text key; the text table's `Tag` column carries it (`DIALOG-01-15`).
    pub tag: String,
    /// The script's own (German) fallback text.
    pub text: String,
    /// The chosen answer id of an `OfferAnswer`, or the continuation of an `Answer`.
    pub answer_id: Option<u32>,
    /// The colour name the script wrote (`ColorWhite` when it wrote none).
    pub colour: String,
    pub line: usize,
}

/// One quest step a handler runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestStep {
    /// The call's name (`QuestBegin`, `QuestSolve`, …).
    pub call: String,
    pub quest: u32,
}

/// One handler of an NPC's dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogHandler {
    pub kind: HandlerKind,
    /// The answer id of an `OnAnswer{N; …}` handler.
    pub answer: Option<u32>,
    pub line: usize,
    pub lines: Vec<ScriptLine>,
    pub quests: Vec<QuestStep>,
    /// The handler runs `EndDialog()`.
    pub ends: bool,
}

/// One NPC's dialogs (`n<id>.lua`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpcDialog {
    pub npc: u32,
    pub file: String,
    pub handlers: Vec<DialogHandler>,
}

impl NpcDialog {
    /// How many lines the NPC's handlers show, counting every handler.
    pub fn line_count(&self) -> usize {
        self.handlers.iter().map(|h| h.lines.len()).sum()
    }

    /// The quests any handler of this NPC begins or solves.
    pub fn quests(&self) -> BTreeSet<u32> {
        self.handlers
            .iter()
            .flat_map(|h| h.quests.iter().map(|s| s.quest))
            .collect()
    }
}

/// One reward `GdsQuestRewards.lua` pays for a flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reward {
    pub flag: String,
    pub xp: u32,
    pub items: Vec<u16>,
    /// `(Gold | Silver | Copper, pieces)`.
    pub money: Vec<(String, u32)>,
}

impl Reward {
    /// A one-line summary for the view.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.xp != 0 {
            parts.push(format!("{} XP", self.xp));
        }
        if !self.items.is_empty() {
            let ids: Vec<String> = self.items.iter().map(|i| i.to_string()).collect();
            parts.push(format!("items {}", ids.join(", ")));
        }
        for (kind, amount) in &self.money {
            parts.push(format!("{amount} {kind}"));
        }
        if parts.is_empty() {
            "no reward".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// What one source file declares (the pieces a [`MapScripts`] collects).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceScan {
    pub quests: BTreeSet<u32>,
    /// The flags the file rewards (`SetRewardFlagTrue`).
    pub reward_flags: Vec<String>,
    pub handlers: Vec<DialogHandler>,
    /// The file is not Lua 4.0: it is named, not scanned.
    pub error: Option<String>,
}

/// Everything the platform's scripts say, read once per platform.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapScripts {
    pub platform: u32,
    pub files: usize,
    /// Every quest id a script of the platform names.
    pub quests: BTreeSet<u32>,
    /// The NPCs with a dialog, ascending by npc id.
    pub dialogs: Vec<NpcDialog>,
    /// Reward flag -> the script files that set it.
    pub reward_flags: BTreeMap<String, Vec<String>>,
    /// The rewards the platform's own `QuestRewards` table defines.
    pub rewards: Vec<Reward>,
    pub errors: Vec<String>,
}

impl MapScripts {
    pub fn npc(&self, npc: u32) -> Option<&NpcDialog> {
        self.dialogs.iter().find(|d| d.npc == npc)
    }

    /// The reward for a flag, when the table has one.
    pub fn reward(&self, flag: &str) -> Option<&Reward> {
        self.rewards.iter().find(|r| r.flag == flag)
    }

    /// The quests of the map that are top-level steps (`ParentQuestID` 0), in ascending id.
    pub fn top_quests(&self, data: &CampaignData) -> Vec<u32> {
        self.quests
            .iter()
            .copied()
            .filter(|id| data.quests.get(id).is_some_and(|q| q.parent == 0))
            .collect()
    }

    /// The steps of a quest that the map names (its children, ascending).
    pub fn steps_of(&self, data: &CampaignData, quest: u32) -> Vec<u32> {
        self.quests
            .iter()
            .copied()
            .filter(|id| data.quests.get(id).is_some_and(|q| q.parent == quest))
            .collect()
    }
}

/// The scripts of a platform: the install's `script/p<platform>/`, with the project's overlay
/// copy of a file shadowing it (`docs/MODS.md` §4: a mod's `script/<path>.lua` shadows the base
/// copy), plus the platform's reward table from `script/GdsQuestRewards.lua`.
pub fn scan_platform(data: &CampaignData, platform: u32) -> MapScripts {
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for path in lua_files(&data.script_dir(platform)) {
        if let Some(name) = path.file_name() {
            files.insert(name.to_string_lossy().to_lowercase(), path);
        }
    }
    if let Some(mod_dir) = data.mod_script_dir(platform) {
        for path in lua_files(&mod_dir) {
            if let Some(name) = path.file_name() {
                files.insert(name.to_string_lossy().to_lowercase(), path);
            }
        }
    }
    let mut scripts = MapScripts {
        platform,
        ..MapScripts::default()
    };
    let mut by_npc: BTreeMap<u32, NpcDialog> = BTreeMap::new();
    for path in files.values() {
        let Some(bytes) = crate::staged::read(path) else {
            scripts
                .errors
                .push(format!("{}: unreadable", path.display()));
            continue;
        };
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let scan = scan_source(&file, &bytes);
        scripts.files += 1;
        scripts.quests.extend(scan.quests);
        if let Some(error) = scan.error {
            scripts.errors.push(error);
        }
        for flag in scan.reward_flags {
            scripts
                .reward_flags
                .entry(flag)
                .or_default()
                .push(file.clone());
        }
        if let Some(npc) = npc_of_file(&file) {
            if !scan.handlers.is_empty() {
                by_npc
                    .entry(npc)
                    .or_insert_with(|| NpcDialog {
                        npc,
                        file: file.clone(),
                        handlers: Vec::new(),
                    })
                    .handlers
                    .extend(scan.handlers);
            }
        }
    }
    scripts.dialogs = by_npc.into_values().collect();
    match data.reward_table() {
        Some(bytes) => scripts.rewards = parse_rewards(&bytes, platform),
        None => scripts
            .errors
            .push("script/GdsQuestRewards.lua is not there".to_string()),
    }
    scripts
}

/// The NPC id a script file names: `n3260.lua` is npc 3260. `None` for every other file.
pub fn npc_of_file(file: &str) -> Option<u32> {
    let stem = file.strip_suffix(".lua").unwrap_or(file);
    let digits = stem.strip_prefix('n')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Scan one Lua source: its quest ids, its reward flags and its dialog handlers.
pub fn scan_source(file: &str, src: &[u8]) -> SourceScan {
    let mut out = SourceScan::default();
    let tokens = match sf_lua::lex(src) {
        Ok(tokens) => tokens,
        Err(e) => {
            out.error = Some(format!("{file}: not Lua 4.0 ({e})"));
            return out;
        }
    };
    for index in 0..tokens.len() {
        if let Some((_, quest)) = quest_at(&tokens, index) {
            out.quests.insert(quest);
        }
        if let Some(flag) = reward_flag_at(&tokens, index) {
            out.reward_flags.push(flag);
        }
        let Some(name) = name_of(&tokens, index) else {
            continue;
        };
        let kind = match name {
            "OnBeginDialog" => HandlerKind::Begin,
            "OnAnswer" => HandlerKind::Answer,
            "OnEndDialog" => HandlerKind::EndDialog,
            _ => continue,
        };
        let Some(handler) = handler_at(&tokens, index, kind) else {
            continue;
        };
        out.handlers.push(handler);
    }
    out.reward_flags.sort();
    out.reward_flags.dedup();
    out
}

/// Parse a `QuestRewardsP<platform>` table: `{ Flag = { XP = {n}, Items = {…}, Money = {…} } }`
/// (`GdsQuestRewards.lua`). A table for another platform yields none.
pub fn parse_rewards(src: &[u8], platform: u32) -> Vec<Reward> {
    let Ok(tokens) = sf_lua::lex(src) else {
        return Vec::new();
    };
    let wanted = format!("QuestRewardsP{platform}");
    let mut out = Vec::new();
    for index in 0..tokens.len() {
        let Some(name) = name_of(&tokens, index) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(&wanted) || !is_assign(&tokens, index + 1) {
            continue;
        }
        let open = index + 2;
        if !is_lbrace(&tokens, open) {
            continue;
        }
        let Some(end) = brace_end(&tokens, open) else {
            continue;
        };
        out = rewards_in(&tokens, open + 1..end);
        break;
    }
    out
}

/// The reward entries of one `QuestRewards` body.
fn rewards_in(tokens: &[Lexed], body: Range<usize>) -> Vec<Reward> {
    let mut out = Vec::new();
    let mut i = body.start;
    while i < body.end {
        let (Some(flag), Some(table)) = (name_of(tokens, i), tokens.get(i + 1)) else {
            i += 1;
            continue;
        };
        if !matches!(table.token, Token::Eq) || !is_lbrace(tokens, i + 2) {
            i += 1;
            continue;
        }
        let Some(close) = brace_end(tokens, i + 2) else {
            break;
        };
        let inner = i + 3..close;
        let mut reward = Reward {
            flag: flag.to_string(),
            xp: 0,
            items: Vec::new(),
            money: Vec::new(),
        };
        reward.xp = numbers_after_key(tokens, inner.clone(), "XP")
            .first()
            .copied()
            .unwrap_or(0);
        reward.items = numbers_after_key(tokens, inner.clone(), "Items")
            .into_iter()
            .filter_map(|n| u16::try_from(n).ok())
            .collect();
        reward.money = money_after_key(tokens, inner, "Money");
        out.push(reward);
        i = close + 1;
    }
    out
}

/// The integer values of `key = { a, b, … }` inside `body`.
fn numbers_after_key(tokens: &[Lexed], body: Range<usize>, key: &str) -> Vec<u32> {
    let Some(open) = field_at(tokens, body, key) else {
        return Vec::new();
    };
    let Some(close) = brace_end(tokens, open) else {
        return Vec::new();
    };
    (open + 1..close)
        .filter_map(|i| number_of(tokens.get(i).map(|t| &t.token)))
        .collect()
}

/// The `{Gold = 2, Silver = 3}` pairs of `key = { … }` inside `body`.
fn money_after_key(tokens: &[Lexed], body: Range<usize>, key: &str) -> Vec<(String, u32)> {
    let Some(at) = field_at(tokens, body, key) else {
        return Vec::new();
    };
    let Some(close) = brace_end(tokens, at) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut i = at + 1;
    while i < close {
        if let (Some(kind), Some(value)) = (name_of(tokens, i), tokens.get(i + 2)) {
            if matches!(tokens.get(i + 1).map(|t| &t.token), Some(Token::Eq)) {
                if let Some(amount) = number_of(Some(&value.token)) {
                    out.push((kind.to_string(), amount));
                }
            }
        }
        i += 1;
    }
    out
}

/// `key = {` inside `body`; returns the index of the `{`.
fn field_at(tokens: &[Lexed], body: Range<usize>, key: &str) -> Option<usize> {
    for i in body {
        if name_of(tokens, i).is_some_and(|name| name.eq_ignore_ascii_case(key))
            && is_assign(tokens, i + 1)
            && is_lbrace(tokens, i + 2)
        {
            return Some(i + 2);
        }
    }
    None
}

/// One dialog handler starting at `index` (the `On…` name).
fn handler_at(tokens: &[Lexed], index: usize, kind: HandlerKind) -> Option<DialogHandler> {
    if !is_lbrace(tokens, index + 1) {
        return None;
    }
    let end = brace_end(tokens, index + 1)?;
    let mut handler = DialogHandler {
        kind,
        answer: None,
        line: tokens.get(index)?.line,
        lines: Vec::new(),
        quests: Vec::new(),
        ends: false,
    };
    if kind == HandlerKind::Answer {
        // `OnAnswer { N; Conditions, Actions }`: the id is the leading number.
        for i in index + 2..end {
            if matches!(tokens.get(i).map(|t| &t.token), Some(Token::Semi)) {
                break;
            }
            if let Some(answer) = number_of(tokens.get(i).map(|t| &t.token)) {
                handler.answer = Some(answer);
                break;
            }
        }
    }
    let mut i = index + 2;
    while i < end {
        let Some(call) = name_of(tokens, i) else {
            i += 1;
            continue;
        };
        let kind = match call {
            "Say" => Some(LineKind::Say),
            "OfferAnswer" => Some(LineKind::Offer),
            "Answer" => Some(LineKind::Answer),
            _ => None,
        };
        if let Some(kind) = kind {
            if is_lbrace(tokens, i + 1) {
                if let Some(close) = brace_end(tokens, i + 1) {
                    if let Some(line) = script_line(tokens, kind, i + 2..close, i) {
                        handler.lines.push(line);
                    }
                    i = close + 1;
                    continue;
                }
            }
        }
        if call == "EndDialog" {
            handler.ends = true;
        }
        if let Some((quest_call, quest)) = quest_at(tokens, i) {
            handler.quests.push(QuestStep {
                call: quest_call,
                quest,
            });
            if is_lbrace(tokens, i + 1) {
                if let Some(close) = brace_end(tokens, i + 1) {
                    i = close + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    Some(handler)
}

/// One `Say`/`OfferAnswer`/`Answer` table.
fn script_line(
    tokens: &[Lexed],
    kind: LineKind,
    body: Range<usize>,
    call: usize,
) -> Option<ScriptLine> {
    Some(ScriptLine {
        kind,
        tag: string_after_key(tokens, body.clone(), "Tag").unwrap_or_default(),
        text: string_after_key(tokens, body.clone(), "String").unwrap_or_default(),
        answer_id: field_value(tokens, body.clone(), "AnswerId")
            .and_then(|t| number_of(Some(&t.token))),
        colour: field_value(tokens, body, "Color")
            .map(colour_text)
            .unwrap_or_else(|| "ColorWhite".to_string()),
        line: tokens.get(call)?.line,
    })
}

/// The string of `key = "…"` inside `body`.
fn string_after_key(tokens: &[Lexed], body: Range<usize>, key: &str) -> Option<String> {
    let token = field_value(tokens, body, key)?;
    match &token.token {
        Token::Str(bytes) => Some(decode(bytes)),
        _ => None,
    }
}

/// The value token of `key = value` inside `body`.
fn field_value<'a>(tokens: &'a [Lexed], body: Range<usize>, key: &str) -> Option<&'a Lexed> {
    for i in body {
        if name_of(tokens, i).is_some_and(|name| name.eq_ignore_ascii_case(key))
            && is_assign(tokens, i + 1)
        {
            return tokens.get(i + 2);
        }
    }
    None
}

/// A colour value as the script wrote it: `ColorWhite`, or the number as decimal text.
fn colour_text(token: &Lexed) -> String {
    match &token.token {
        Token::Name(name) => name.clone(),
        other => number_of(Some(other))
            .map(|n| n.to_string())
            .unwrap_or_else(|| "ColorWhite".to_string()),
    }
}

/// A quest call at `index`: its name and the id in its table (`QuestId = n`, else the first
/// number).
fn quest_at(tokens: &[Lexed], index: usize) -> Option<(String, u32)> {
    let name = name_of(tokens, index)?;
    if !QUEST_CALLS.iter().any(|c| c.eq_ignore_ascii_case(name)) || !is_lbrace(tokens, index + 1) {
        return None;
    }
    let end = brace_end(tokens, index + 1)?;
    let body = index + 2..end;
    let quest = field_value(tokens, body.clone(), "QuestId")
        .and_then(|t| number_of(Some(&t.token)))
        .or_else(|| {
            body.filter_map(|i| number_of(tokens.get(i).map(|t| &t.token)))
                .next()
        })?;
    Some((name.to_string(), quest))
}

/// A `SetRewardFlagTrue` call at `index`: the flag it rewards.
fn reward_flag_at(tokens: &[Lexed], index: usize) -> Option<String> {
    let name = name_of(tokens, index)?;
    if !name.eq_ignore_ascii_case("SetRewardFlagTrue") {
        return None;
    }
    if is_lbrace(tokens, index + 1) {
        let end = brace_end(tokens, index + 1)?;
        let body = index + 2..end;
        return field_value(tokens, body.clone(), "Name")
            .and_then(|t| match &t.token {
                Token::Str(bytes) => Some(decode(bytes)),
                _ => None,
            })
            .or_else(|| {
                body.filter_map(|i| match tokens.get(i).map(|t| &t.token) {
                    Some(Token::Str(bytes)) => Some(decode(bytes)),
                    _ => None,
                })
                .next()
            });
    }
    // `SetRewardFlagTrue("Name")`
    match tokens.get(index + 2).map(|t| &t.token) {
        Some(Token::Str(bytes))
            if matches!(tokens.get(index + 1).map(|t| &t.token), Some(Token::LParen)) =>
        {
            Some(decode(bytes))
        }
        _ => None,
    }
}

/// The index of the `}` matching the `{` at `open`.
fn brace_end(tokens: &[Lexed], open: usize) -> Option<usize> {
    if !is_lbrace(tokens, open) {
        return None;
    }
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.token {
            Token::LBrace => depth = depth.saturating_add(1),
            Token::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn name_of(tokens: &[Lexed], index: usize) -> Option<&str> {
    match tokens.get(index).map(|t| &t.token) {
        Some(Token::Name(name)) => Some(name.as_str()),
        _ => None,
    }
}

fn is_lbrace(tokens: &[Lexed], index: usize) -> bool {
    matches!(tokens.get(index).map(|t| &t.token), Some(Token::LBrace))
}

fn is_assign(tokens: &[Lexed], index: usize) -> bool {
    matches!(tokens.get(index).map(|t| &t.token), Some(Token::Eq))
}

fn number_of(token: Option<&Token>) -> Option<u32> {
    match token? {
        Token::Number(value)
            if value.is_finite() && *value >= 0.0 && *value <= f64::from(u32::MAX) =>
        {
            Some(*value as u32)
        }
        Token::Int(value) if *value >= 0 && *value <= i64::from(u32::MAX) => {
            u32::try_from(*value).ok()
        }
        _ => None,
    }
}

/// A Lua string literal as text: the corpus is CP1252 (`sf_lua` keeps the bytes).
fn decode(bytes: &[u8]) -> String {
    let (text, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    text.into_owned()
}

/// The reward table's path in the install (`script/GdsQuestRewards.lua`), preferring the
/// project's overlay copy when it has one.
impl CampaignData {
    fn reward_table(&self) -> Option<Vec<u8>> {
        let name = "script/GdsQuestRewards.lua";
        if let Some(dir) = &self.mod_dir {
            let overlay = dir.join("script").join("GdsQuestRewards.lua");
            if let Some(bytes) = crate::staged::read(&overlay) {
                return Some(bytes);
            }
            if let Some(bytes) = sf_io::casefs::read(dir, name) {
                return Some(bytes);
            }
        }
        if let Some(bytes) = sf_io::casefs::read(&self.lua_root, name) {
            return Some(bytes);
        }
        crate::staged::read(&self.lua_root.join("script").join("GdsQuestRewards.lua"))
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    const CAPTAIN: &str = r#"
function n3260_Init()
    CreateStateMachine
    {
        OnBeginDialog
        {
            Conditions = { IsPlayerFlagFalse{Flag = FlagCaptainKnown} },
            Actions =
            {
                Say { Tag = "captain001", String = "Aonirs Licht sei mit Euch.", Color = ColorWhite },
                Answer { Tag = "captain1PC", String = "Was ist das hier?", AnswerId = 1 },
            },
        },
        OnAnswer
        {
            1;
            Actions =
            {
                Say { Tag = "captain002", String = "Graufurt." },
                Answer { AnswerId = 2 },
            },
        },
        OnAnswer
        {
            7;
            Actions =
            {
                SetNpcFlagTrue { NpcId = 3260, Flag = "QuestionGreyfellasked" },
                RemoveDialog { NpcId = 3260 },
                QuestBegin { QuestId = 424 },
                Answer { AnswerId = 8 },
            },
        },
        OnEndDialog
        {
            OnlyOnce = TRUE,
            Actions = { EndDialog() },
        },
    }
end
"#;

    #[test]
    fn a_dialog_is_three_handler_kinds_with_their_lines_and_quests() {
        let scan = scan_source("n3260.lua", CAPTAIN.as_bytes());
        assert!(scan.error.is_none());
        assert_eq!(scan.handlers.len(), 4);
        let begin = &scan.handlers[0];
        assert_eq!(begin.kind, HandlerKind::Begin);
        assert_eq!(begin.answer, None);
        assert_eq!(begin.lines.len(), 2);
        assert_eq!(begin.lines[0].kind, LineKind::Say);
        assert_eq!(begin.lines[0].tag, "captain001");
        assert_eq!(begin.lines[0].text, "Aonirs Licht sei mit Euch.");
        assert_eq!(begin.lines[0].colour, "ColorWhite");
        assert_eq!(begin.lines[1].kind, LineKind::Answer);
        assert_eq!(begin.lines[1].answer_id, Some(1));

        let answer7 = &scan.handlers[2];
        assert_eq!(answer7.kind, HandlerKind::Answer);
        assert_eq!(answer7.answer, Some(7));
        assert_eq!(
            answer7.quests,
            vec![QuestStep {
                call: "QuestBegin".to_string(),
                quest: 424
            }]
        );
        assert_eq!(answer7.lines.len(), 1);
        assert_eq!(answer7.lines[0].answer_id, Some(8));

        let end = &scan.handlers[3];
        assert_eq!(end.kind, HandlerKind::EndDialog);
        assert!(end.ends);
        assert!(scan.quests.contains(&424));
    }

    #[test]
    fn comments_and_strings_never_make_a_handler() {
        let src = br#"
            -- OnBeginDialog { Say { Tag = "fake" } }
            local text = "OnAnswer { 1; }"
            X = 1
        "#;
        let scan = scan_source("x.lua", src);
        assert!(scan.handlers.is_empty());
        assert!(scan.quests.is_empty());
    }

    #[test]
    fn a_reward_flag_is_read_from_a_table_or_a_call() {
        let src = br#"
            SetRewardFlagTrue { Name = "AngriffDerHoehlenorks" }
            SetRewardFlagTrue("Zweiter")
            SetGlobalFlagTrue { Name = "NotAReward" }
        "#;
        let scan = scan_source("n0.lua", src);
        assert_eq!(scan.reward_flags, vec!["AngriffDerHoehlenorks", "Zweiter"]);
    }

    #[test]
    fn the_reward_table_pays_xp_items_and_money() {
        let src = br#"
            QuestRewardsP63 =
            {
                NachGraufurtPartVillage = { Items = {532}, XP = {20}},
                ThurgonBrief = { XP = {250}, Money = {Gold = 2}},
                Nothing = { },
            }
            QuestRewardsP1 =
            {
                DariusDerKarthograph = { XP = {25}},
            }
        "#;
        let rewards = parse_rewards(src, 63);
        assert_eq!(rewards.len(), 3);
        let village = &rewards[0];
        assert_eq!(village.flag, "NachGraufurtPartVillage");
        assert_eq!(village.xp, 20);
        assert_eq!(village.items, vec![532]);
        assert_eq!(village.summary(), "20 XP, items 532");
        let brief = &rewards[1];
        assert_eq!(brief.money, vec![("Gold".to_string(), 2)]);
        assert_eq!(brief.summary(), "250 XP, 2 Gold");
        assert_eq!(rewards[2].summary(), "no reward");
        // The other platform's table is not read.
        assert_eq!(parse_rewards(src, 2).len(), 0);
    }

    #[test]
    fn a_file_name_names_an_npc_only_when_it_is_n_and_digits() {
        assert_eq!(npc_of_file("n3260.lua"), Some(3260));
        assert_eq!(npc_of_file("n0.lua"), Some(0));
        assert_eq!(npc_of_file("GdsDialogSystem.lua"), None);
        assert_eq!(npc_of_file("n.lua"), None);
        assert_eq!(npc_of_file("n12a.lua"), None);
    }

    #[test]
    fn the_corpus_scans_liannons_quests_dialogs_and_rewards() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let data = CampaignData::load(Path::new(&install), None).expect("the install loads");
        let liannon = scan_platform(&data, 1);
        assert!(liannon.errors.is_empty(), "{:?}", liannon.errors);
        assert!(liannon.files >= 100, "{} files", liannon.files);
        // Darius (npc 1240, `p1/n1240.lua`) is Liannon's first dialog; his begin handlers name
        // quests 46, 111 and 378 (`DIALOG-01-14`'s shape, on Liannon's own platform).
        let darius = liannon.npc(1240).expect("Darius has a dialog");
        assert!(
            darius
                .handlers
                .iter()
                .filter(|h| h.kind == HandlerKind::Begin)
                .count()
                >= 3
        );
        assert!(darius.quests().contains(&46));
        assert!(darius
            .handlers
            .iter()
            .flat_map(|h| h.lines.iter())
            .any(|l| l.tag == "darius001"));
        assert!(liannon.quests.contains(&46));
        assert!(
            liannon.top_quests(&data).len() > 5,
            "{:?}",
            liannon.quests.len()
        );
        // The reward the cartographer quest pays (`GdsQuestRewards.lua`, `QuestRewardsP1`).
        assert!(liannon.reward_flags.contains_key("DariusDerKarthograph"));
        let reward = liannon
            .reward("DariusDerKarthograph")
            .expect("the reward table pays it");
        assert_eq!(reward.xp, 25);

        // Greyfell: the Captain, the gate guard to Liannon (npc 3080 lives on platform 63) and
        // the reward the orc quest pays.
        let greyfell = scan_platform(&data, 63);
        assert!(greyfell.errors.is_empty(), "{:?}", greyfell.errors);
        let captain = greyfell.npc(3260).expect("the Captain has a dialog");
        assert!(captain.handlers.len() >= 8, "{}", captain.handlers.len());
        assert!(captain
            .handlers
            .iter()
            .flat_map(|h| h.lines.iter())
            .any(|l| l.tag == "captain001"));
        let guard = greyfell
            .npc(3080)
            .expect("Liannon's gate guard has a dialog");
        assert!(guard.quests().contains(&447));
        assert!(guard
            .handlers
            .iter()
            .flat_map(|h| h.lines.iter())
            .any(|l| l.tag == "wacheLiannon001"));
        assert!(greyfell.reward_flags.contains_key("AngriffDerHoehlenorks"));
        let reward = greyfell
            .reward("AngriffDerHoehlenorks")
            .expect("the reward table pays it");
        assert_eq!(reward.xp, 20);
    }
}
