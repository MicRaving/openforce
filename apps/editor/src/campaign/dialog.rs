// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing a dialog construct into the mod's copy of a platform script (`docs/MODS.md` §4,
//! `docs/spec/DIALOG-01.md` -01/-02).
//!
//! A dialog lives only in the platform's Lua (`crate::campaign::scripts` reads it): the handlers
//! are tables passed to `CreateStateMachine`, the lines are `Say`/`OfferAnswer`/`Answer` tables
//! inside a handler's `Actions` list. Editing it means writing Lua, and `docs/MODS.md` §4 gives
//! the place: the mod's `script/p<platform>/n<npc>.lua` shadows the install's copy.
//!
//! **Only the patched construct is generated.** The base file is copied into the mod, then one
//! byte range of it is replaced: the `Actions` table's interior for a line edit, or one inserted
//! block for a new handler. Everything else — the other handlers, the comments, the exporter's
//! banner — stays byte for byte, which is what a modder's diff should show. The result is parsed
//! with [`sf_lua::check`] before it is written, so a generated construct can never leave a file
//! the engine cannot load.
//!
//! The constructs this writer supports (`DIALOG-01-01`):
//!
//! | construct | written |
//! |---|---|
//! | `OnBeginDialog{Conditions, Actions}` | a new handler, its conditions typed verbatim |
//! | `OnAnswer{N; Conditions, Actions}` | a new handler for answer `N` |
//! | `OnEndDialog{OnlyOnce, Conditions, Actions}` | a new handler (no `OnlyOnce`; add it in the script editor) |
//! | `Say{Tag, String, Color}` | a new line, moved, removed |
//! | `OfferAnswer{Tag, String, AnswerId, Color}` | a new line, moved, removed |
//! | `Answer{Tag, String, AnswerId, Color}` | a new line, moved, removed |
//! | any other action (`QuestBegin`, `SetNpcFlagTrue`, …) | kept as it is, and it travels with its line when a line moves |
//!
//! The `Tag` is the text table's handle (`DIALOG-01-15`): a new line's tag is written as a new
//! 2016 row by the campaign view, with the same text as the script's German fallback.

use std::path::PathBuf;

use sf_lua::{Lexed, Token};

use crate::campaign::data::CampaignData;
use crate::campaign::scripts::{scan_source, HandlerKind, LineKind, ScriptLine};

/// A byte range in a script: `start` is the first byte, `end` one past the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// Where a dialog handler sits in a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandlerSite {
    /// The index among the file's dialog handlers, the order [`scan_source`] reports them in.
    pub index: usize,
    pub kind: HandlerKind,
    /// The answer id of an `OnAnswer{N; …}` handler.
    pub answer: Option<u32>,
    /// The whole `On…{…}` table, from the call's name to its closing brace.
    pub span: Span,
    /// The bytes between the `Actions` table's braces; `None` when the handler has none (or its
    /// `Actions` is not a table).
    pub actions: Option<Span>,
    /// The handler's line items, in action order.
    pub lines: Vec<LineKind>,
}

/// A line the writer generates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLine {
    pub kind: LineKind,
    /// The text table's tag; empty is the corpus's "no text, move on" step.
    pub tag: String,
    /// The script's own (German) fallback text.
    pub text: String,
    /// The chosen answer id; required for `OfferAnswer` and `Answer`.
    pub answer_id: Option<u32>,
    /// The colour name the script writes (`ColorWhite` when none is given).
    pub color: Option<String>,
}

impl NewLine {
    /// A plain `Say` line.
    pub fn say(tag: &str, text: &str) -> NewLine {
        NewLine {
            kind: LineKind::Say,
            tag: tag.to_string(),
            text: text.to_string(),
            answer_id: None,
            color: None,
        }
    }

    /// The line the scan reports for this one, so a caller can compare a write with a re-read.
    pub fn as_script_line(&self) -> ScriptLine {
        ScriptLine {
            kind: self.kind,
            tag: self.tag.clone(),
            text: self.text.clone(),
            answer_id: self.answer_id,
            colour: self
                .color
                .clone()
                .unwrap_or_else(|| "ColorWhite".to_string()),
            line: 0,
        }
    }
}

/// A handler the writer generates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewHandler {
    pub kind: HandlerKind,
    /// The answer id of an `OnAnswer` handler.
    pub answer: Option<u32>,
    /// The condition text placed inside `Conditions = { … }`, verbatim. Empty means "always
    /// true", which is what makes a new entry point fire; a condition the file's other handlers
    /// all exclude it with is the modder's to type.
    pub conditions: String,
    pub lines: Vec<NewLine>,
}

impl NewHandler {
    /// An entry point with one `Say` line and no condition.
    pub fn begin(line: NewLine) -> NewHandler {
        NewHandler {
            kind: HandlerKind::Begin,
            answer: None,
            conditions: String::new(),
            lines: vec![line],
        }
    }
}

/// One change to an NPC's dialog script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogEdit {
    /// Add a line before line `at` of handler `handler`; `at` = the handler's line count appends
    /// after its last line.
    AddLine {
        handler: usize,
        at: usize,
        line: NewLine,
    },
    /// Add a verbatim action call (`QuestSolve{QuestId = 9001}`, `QuestBegin{…}`, `EndDialog()`,
    /// `SetNpcFlagTrue{…}`) at the end of a handler's `Actions` table. The whole patched script is
    /// parsed as Lua 4.0 before it is written, so a malformed call is refused.
    AddAction { handler: usize, call: String },
    /// Remove a line of a handler.
    RemoveLine { handler: usize, line: usize },
    /// Move a line so that it ends up at ordinal `to` among the handler's lines.
    MoveLine {
        handler: usize,
        from: usize,
        to: usize,
    },
    /// Add a handler: before the first handler of its kind, so a new `OnBeginDialog` is consulted
    /// before the file's own entry points (a later begin never fires when an earlier one's
    /// conditions are exhaustive).
    AddHandler(NewHandler),
}

/// The report of a dialog write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogWrite {
    /// The mod's script the edit was written to.
    pub file: PathBuf,
    /// The install's file was copied into the mod first (the mod had no copy yet).
    pub copied: bool,
    /// The handlers the written file has, re-read through [`scan_source`].
    pub handlers: usize,
}

/// The dialog handlers of `src`, in file order.
pub fn handlers(src: &[u8]) -> Vec<HandlerSite> {
    let tokens = scan(src);
    let mut out: Vec<HandlerSite> = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let kind = match name_at(&tokens, index) {
            Some("OnBeginDialog") => Some(HandlerKind::Begin),
            Some("OnAnswer") => Some(HandlerKind::Answer),
            Some("OnEndDialog") => Some(HandlerKind::EndDialog),
            _ => None,
        };
        let Some(kind) = kind else {
            index += 1;
            continue;
        };
        let Some(close) = brace_end(&tokens, index + 1) else {
            index += 1;
            continue;
        };
        let (Some(first), Some(last)) = (tokens.get(index), tokens.get(close)) else {
            index += 1;
            continue;
        };
        let answer = if kind == HandlerKind::Answer {
            answer_id_of(src, &tokens, index + 2, close)
        } else {
            None
        };
        let (actions, lines) = action_table(src, &tokens, index + 1, close);
        out.push(HandlerSite {
            index: out.len(),
            kind,
            answer,
            span: Span {
                start: first.start,
                end: last.end,
            },
            actions,
            lines,
        });
        index = close + 1;
    }
    out
}

/// Apply one edit to a script's bytes: everything outside the patched construct is unchanged.
pub fn apply_edit(src: &[u8], edit: &DialogEdit) -> Result<Vec<u8>, String> {
    match edit {
        DialogEdit::AddLine { handler, at, line } => {
            let site = site_of(src, *handler)?;
            let interior = site
                .actions
                .ok_or_else(|| format!("{} has no Actions table", handler_name(&site)))?;
            let mut list = ActionList::parse(src, interior)?;
            if *at > list.line_count() {
                return Err(format!(
                    "line {at} is past the handler's {} line{}",
                    list.line_count(),
                    crate::ui::widgets::plural_suffix(list.line_count())
                ));
            }
            let code = line_code(line)?;
            let insert_at = list.insert_index(*at);
            let lead = list.lead_for(insert_at);
            list.items.insert(
                insert_at,
                Item {
                    lead,
                    code: code.into_bytes(),
                    line: Some(line.kind),
                },
            );
            splice(src, interior, &list.render())
        }
        DialogEdit::AddAction { handler, call } => {
            let site = site_of(src, *handler)?;
            let interior = site
                .actions
                .ok_or_else(|| format!("{} has no Actions table", handler_name(&site)))?;
            let mut list = ActionList::parse(src, interior)?;
            let call = call.trim();
            if call.is_empty() {
                return Err("the action is empty".to_string());
            }
            if call.contains('\n') || call.contains('\r') {
                return Err("the action must be one line".to_string());
            }
            let lead = list.lead_for(list.items.len());
            list.items.push(Item {
                lead,
                code: call.as_bytes().to_vec(),
                line: None,
            });
            splice(src, interior, &list.render())
        }
        DialogEdit::RemoveLine { handler, line } => {
            let site = site_of(src, *handler)?;
            let interior = site
                .actions
                .ok_or_else(|| format!("{} has no Actions table", handler_name(&site)))?;
            let mut list = ActionList::parse(src, interior)?;
            let Some(item) = list.line_item(*line) else {
                return Err(format!(
                    "the handler has no line {line} (it has {})",
                    list.line_count()
                ));
            };
            list.items.remove(item);
            splice(src, interior, &list.render())
        }
        DialogEdit::MoveLine { handler, from, to } => {
            let site = site_of(src, *handler)?;
            let interior = site
                .actions
                .ok_or_else(|| format!("{} has no Actions table", handler_name(&site)))?;
            let mut list = ActionList::parse(src, interior)?;
            if *to >= list.line_count() {
                return Err(format!(
                    "line {to} is past the handler's {} line{}",
                    list.line_count(),
                    crate::ui::widgets::plural_suffix(list.line_count())
                ));
            }
            let Some(item) = list.line_item(*from) else {
                return Err(format!(
                    "the handler has no line {from} (it has {})",
                    list.line_count()
                ));
            };
            let moved = list.items.remove(item);
            // The scan of the list after the removal: a line's item index shifts down by one
            // when the moved line stood before it.
            let rest: Vec<usize> = (0..list.items.len())
                .filter(|i| list.items.get(*i).is_some_and(|item| item.line.is_some()))
                .collect();
            let at = rest.get(*to).copied().unwrap_or_else(|| {
                rest.last()
                    .map(|last| last.saturating_add(1))
                    .unwrap_or(list.items.len())
            });
            list.items.insert(at.min(list.items.len()), moved);
            splice(src, interior, &list.render())
        }
        DialogEdit::AddHandler(handler) => {
            let sites = handlers(src);
            let indent = sites
                .first()
                .map(|site| line_indent(src, site.span.start))
                .unwrap_or_else(|| "\t".to_string());
            let eol = newline_of(src);
            let code = handler_code(&indent, handler, eol)?;
            let same = sites
                .iter()
                .find(|site| site.kind == handler.kind && site.answer == handler.answer)
                .map(|site| site.span.start);
            let tokens = scan(src);
            let target = same.or_else(|| end_definition(&tokens)).ok_or_else(|| {
                "the file has no EndDefinition() to insert a handler before".to_string()
            })?;
            let at = line_start(src, target);
            let mut out = Vec::with_capacity(src.len() + code.len() + 2);
            out.extend_from_slice(src.get(..at).unwrap_or_default());
            out.extend_from_slice(code.as_bytes());
            out.extend_from_slice(eol.as_bytes());
            out.extend_from_slice(src.get(at..).unwrap_or_default());
            Ok(out)
        }
    }
}

/// Write one dialog edit into the mod's copy of the NPC's script (`docs/MODS.md` §4: copy the
/// base file first, then patch the copy).
pub fn write_edit(
    data: &CampaignData,
    platform: u32,
    npc: u32,
    edit: &DialogEdit,
) -> Result<DialogWrite, String> {
    let (source, target, copied) = locate(data, platform, npc)?;
    let bytes = crate::staged::read(&source)
        .ok_or_else(|| format!("{}: cannot be read", source.display()))?;
    let patched = apply_edit(&bytes, edit)?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("n{npc}.lua"));
    sf_lua::check(&name, &patched)
        .map_err(|e| format!("the patched script does not parse: {e}"))?;
    let scan = scan_source(&name, &patched);
    if let Some(error) = scan.error {
        return Err(format!("the patched script is not Lua 4.0: {error}"));
    }
    if scan.handlers.is_empty() {
        return Err("the patched script reads back no dialog handler".to_string());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&target, &patched)
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(DialogWrite {
        file: target,
        copied,
        handlers: scan.handlers.len(),
    })
}

/// The machine head and foot every NPC script has and nothing else: what a new NPC starts from.
pub fn skeleton_npc_script() -> String {
    "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\r\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\r\n\tEndDefinition()\r\nend\r\n"
        .to_string()
}

/// Create the dialog script of an NPC that has none: `script/p<platform>/n<npc>.lua` in the mod,
/// with one `OnBeginDialog` that says `first` (a new unit placed on a new map has no script to
/// add lines to, so [`write_edit`] has nothing to patch; every later line is such an edit).
///
/// Refuses an NPC the mod or the install already has a script for: that script is edited, not
/// replaced.
pub fn create_script(
    data: &CampaignData,
    platform: u32,
    npc: u32,
    first: NewLine,
) -> Result<DialogWrite, String> {
    let Some(mod_dir) = &data.mod_dir else {
        return Err("the project has no mod folder; a new script needs one to go into".to_string());
    };
    if npc == 0 {
        return Err("NPC id 0 is the avatar".to_string());
    }
    let name = format!("n{npc}.lua");
    let target = mod_dir
        .join("script")
        .join(format!("p{platform}"))
        .join(&name);
    if crate::staged::exists(&target) {
        return Err(format!("the mod already has {name}; edit it instead"));
    }
    let shipped = std::fs::read_dir(data.script_dir(platform))
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().to_lowercase() == name);
    if shipped {
        return Err(format!(
            "the game already has {name} for platform {platform}; edit it instead"
        ));
    }
    let skeleton = skeleton_npc_script();
    let patched = apply_edit(
        skeleton.as_bytes(),
        &DialogEdit::AddHandler(NewHandler::begin(first)),
    )?;
    sf_lua::check(&name, &patched).map_err(|e| format!("the new script does not parse: {e}"))?;
    let scan = scan_source(&name, &patched);
    if scan.handlers.is_empty() {
        return Err("the new script reads back no dialog handler".to_string());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&target, &patched)
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(DialogWrite {
        file: target,
        copied: false,
        handlers: scan.handlers.len(),
    })
}

/// The base and mod paths of an NPC's script, and whether the mod has no copy yet.
fn locate(
    data: &CampaignData,
    platform: u32,
    npc: u32,
) -> Result<(PathBuf, PathBuf, bool), String> {
    let Some(mod_dir) = &data.mod_dir else {
        return Err(
            "the project has no mod folder; a dialog edit needs one to write into".to_string(),
        );
    };
    let name = format!("n{npc}.lua");
    let target = mod_dir
        .join("script")
        .join(format!("p{platform}"))
        .join(&name);
    if crate::staged::is_file(&target) {
        return Ok((target.clone(), target, false));
    }
    let dir = data.script_dir(platform);
    let found = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase() == name)
        })
        .ok_or_else(|| format!("no {name} in {}", dir.display()))?;
    Ok((found, target, true))
}

/// The handler `index` of `src`, when the file has it.
fn site_of(src: &[u8], index: usize) -> Result<HandlerSite, String> {
    handlers(src)
        .into_iter()
        .nth(index)
        .ok_or_else(|| format!("the script has no dialog handler {index}"))
}

/// A handler as the error messages name it.
fn handler_name(site: &HandlerSite) -> String {
    match site.answer {
        Some(answer) => format!("{} {answer}", site.kind.label()),
        None => site.kind.label().to_string(),
    }
}

/// The generated source text of one line.
fn line_code(line: &NewLine) -> Result<String, String> {
    if line.kind != LineKind::Say && line.answer_id.is_none() {
        return Err(format!("an {} line needs an answer id", line.kind.label()));
    }
    let tag = lua_string(&line.tag).map_err(|e| format!("the tag: {e}"))?;
    let text = lua_string(&line.text).map_err(|e| format!("the text: {e}"))?;
    let mut out = String::new();
    out.push_str(line.kind.label());
    out.push_str("{Tag = ");
    out.push_str(&tag);
    out.push_str(", String = ");
    out.push_str(&text);
    if let Some(answer) = line.answer_id {
        out.push_str(", AnswerId = ");
        out.push_str(&answer.to_string());
    }
    if let Some(colour) = &line.color {
        out.push_str(", Color = ");
        out.push_str(colour);
    }
    out.push('}');
    Ok(out)
}

/// The generated source text of one handler, indented the way the file's own handlers are.
fn handler_code(indent: &str, handler: &NewHandler, eol: &str) -> Result<String, String> {
    let inner = format!("{indent}\t");
    let item = format!("{indent}\t\t");
    let mut out = String::new();
    out.push_str(indent);
    match handler.kind {
        HandlerKind::Answer => {
            out.push_str("OnAnswer{");
            out.push_str(&handler.answer.unwrap_or(0).to_string());
            out.push(';');
        }
        HandlerKind::Begin => out.push_str("OnBeginDialog{"),
        HandlerKind::EndDialog => out.push_str("OnEndDialog{"),
    }
    out.push_str(eol);
    let conditions = handler.conditions.trim();
    out.push_str(&inner);
    out.push_str("Conditions = {");
    if conditions.is_empty() {
        out.push('}');
        out.push(',');
        out.push_str(eol);
    } else {
        out.push_str(eol);
        out.push_str(&item);
        out.push_str(conditions);
        out.push(',');
        out.push_str(eol);
        out.push_str(&inner);
        out.push('}');
        out.push(',');
        out.push_str(eol);
    }
    out.push_str(&inner);
    out.push_str("Actions = {");
    out.push_str(eol);
    for line in &handler.lines {
        out.push_str(&item);
        out.push_str(&line_code(line)?);
        out.push(',');
        out.push_str(eol);
    }
    out.push_str(&inner);
    out.push_str("}}");
    out.push_str(eol);
    Ok(out)
}

/// The line ending a file uses: the corpus scripts are CRLF, an editor-written test fixture LF.
fn newline_of(src: &[u8]) -> &'static str {
    if src.windows(2).any(|pair| pair == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// A text as a Lua string literal the script files can carry: CP1252 bytes, everything outside
/// printable ASCII written as a three-digit decimal escape, so the literal is ASCII and cannot be
/// misread by an editor that expects UTF-8.
fn lua_string(text: &str) -> Result<String, String> {
    let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
    if unmappable {
        return Err(format!(
            "{text:?} has a character the scripts' CP1252 cannot hold"
        ));
    }
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('"');
    for byte in bytes.iter().copied() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(char::from(byte)),
            other => {
                out.push('\\');
                out.push_str(&format!("{other:03}"));
            }
        }
    }
    out.push('"');
    Ok(out)
}

/// The bytes of `span`, or the error a truncated file would be.
fn slice(src: &[u8], span: Span) -> Result<&[u8], String> {
    src.get(span.start..span.end)
        .ok_or_else(|| format!("bytes {}..{} are past the file's end", span.start, span.end))
}

/// Replace `span`'s bytes.
fn splice(src: &[u8], span: Span, inner: &[u8]) -> Result<Vec<u8>, String> {
    let before = src
        .get(..span.start)
        .ok_or("the span starts past the file's end")?;
    let after = src
        .get(span.end..)
        .ok_or("the span ends past the file's end")?;
    let mut out = Vec::with_capacity(before.len() + inner.len() + after.len());
    out.extend_from_slice(before);
    out.extend_from_slice(inner);
    out.extend_from_slice(after);
    Ok(out)
}

/// One item of an `Actions` table: the whitespace and comments before it, and its own bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    lead: Vec<u8>,
    code: Vec<u8>,
    /// The item is a `Say`/`OfferAnswer`/`Answer` line.
    line: Option<LineKind>,
}

/// An `Actions` table's interior, split at its top-level commas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ActionList {
    items: Vec<Item>,
    /// The table carries a comma after its last item.
    trailing_comma: bool,
    /// The bytes after the last comma: the table's closing layout.
    tail: Vec<u8>,
}

impl ActionList {
    /// Split the interior `span` of an `Actions` table at its top-level commas.
    fn parse(src: &[u8], span: Span) -> Result<ActionList, String> {
        let tokens = scan(src);
        let inside: Vec<&LexToken> = tokens
            .iter()
            .filter(|token| token.start >= span.start && token.end <= span.end)
            .collect();
        let mut cuts: Vec<(usize, usize)> = Vec::new();
        let mut depth = 0usize;
        for token in &inside {
            match token.kind {
                TokKind::Open(_) => depth += 1,
                TokKind::Close(_) => depth = depth.saturating_sub(1),
                TokKind::Comma if depth == 0 => cuts.push((token.start, token.end)),
                _ => {}
            }
        }
        let last_comma_end = cuts.last().map(|(_, end)| *end);
        let mut segments: Vec<(usize, usize)> = Vec::new();
        let mut prev = span.start;
        for (start, end) in &cuts {
            if *start >= prev && *start <= span.end {
                segments.push((prev, *start));
            }
            prev = *end;
        }
        if prev <= span.end {
            segments.push((prev, span.end));
        }
        let mut list = ActionList::default();
        let count = segments.len();
        for (index, (start, end)) in segments.into_iter().enumerate() {
            let first = inside
                .iter()
                .find(|token| token.start >= start && token.end <= end)
                .map(|token| token.start);
            match first {
                None => {
                    // No token: the table is empty, or this is the whitespace after its last
                    // comma (which is where the closing layout lives).
                    if index + 1 == count {
                        list.trailing_comma = last_comma_end == Some(start);
                        list.tail = slice(src, Span { start, end })?.to_vec();
                    }
                }
                Some(code_start) => {
                    let code_end = trim_end(src, code_start, end);
                    let lead = slice(
                        src,
                        Span {
                            start,
                            end: code_start,
                        },
                    )?
                    .to_vec();
                    let code = slice(
                        src,
                        Span {
                            start: code_start,
                            end: code_end,
                        },
                    )?
                    .to_vec();
                    if index + 1 == count {
                        list.tail = slice(
                            src,
                            Span {
                                start: code_end,
                                end,
                            },
                        )?
                        .to_vec();
                    }
                    list.items.push(Item {
                        lead,
                        code,
                        line: line_kind_of(&tokens, code_start, code_end),
                    });
                }
            }
        }
        Ok(list)
    }

    /// How many lines the list holds.
    fn line_count(&self) -> usize {
        self.items.iter().filter(|item| item.line.is_some()).count()
    }

    /// The item index of line `ordinal`.
    fn line_item(&self, ordinal: usize) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.line.is_some())
            .map(|(index, _)| index)
            .nth(ordinal)
    }

    /// Where a line added before line `at` goes; `at` = the line count appends after the last
    /// line (not after the table's other actions).
    fn insert_index(&self, at: usize) -> usize {
        if let Some(item) = self.line_item(at) {
            return item;
        }
        self.items
            .iter()
            .rposition(|item| item.line.is_some())
            .map(|index| index.saturating_add(1))
            .unwrap_or(self.items.len())
    }

    /// The leading bytes a new item at `index` takes: its neighbour's, so the indentation and the
    /// comment style stay the file's.
    fn lead_for(&self, index: usize) -> Vec<u8> {
        self.items
            .get(index)
            .or_else(|| self.items.last())
            .map(|item| item.lead.clone())
            .unwrap_or_else(|| b"\n\t\t\t".to_vec())
    }

    /// The interior's bytes from the list.
    fn render(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            out.extend_from_slice(&item.lead);
            out.extend_from_slice(&item.code);
        }
        if self.trailing_comma {
            out.push(b',');
        }
        out.extend_from_slice(&self.tail);
        out
    }
}

/// The first byte at or after `start` that ends the code: trailing whitespace belongs to the
/// segment's tail.
fn trim_end(src: &[u8], start: usize, end: usize) -> usize {
    let mut at = end;
    while at > start {
        match src.get(at.saturating_sub(1)) {
            Some(byte) if byte.is_ascii_whitespace() => at -= 1,
            _ => break,
        }
    }
    at.max(start)
}

/// The line kind of an item whose code starts at `start` (its first token's).
fn line_kind_of(tokens: &[LexToken], start: usize, end: usize) -> Option<LineKind> {
    let first = tokens
        .iter()
        .position(|token| token.start >= start && token.end <= end)?;
    let kind = match name_at(tokens, first)? {
        "Say" => LineKind::Say,
        "OfferAnswer" => LineKind::Offer,
        "Answer" => LineKind::Answer,
        _ => return None,
    };
    let brace = tokens.get(first + 1)?;
    match brace.kind {
        TokKind::Open('{') if brace.start >= start && brace.end <= end => Some(kind),
        _ => None,
    }
}

/// The `Actions` interior of the handler table opening at `open`, and the kinds of its lines.
fn action_table(
    src: &[u8],
    tokens: &[LexToken],
    open: usize,
    close: usize,
) -> (Option<Span>, Vec<LineKind>) {
    let mut depth = 0usize;
    let mut index = open;
    while index < close {
        let token = tokens.get(index);
        match token.map(|token| &token.kind) {
            Some(TokKind::Open(_)) => depth += 1,
            Some(TokKind::Close(_)) => depth = depth.saturating_sub(1),
            Some(TokKind::Name(name)) if depth == 1 && name == "Actions" => {
                let assign = tokens.get(index + 1).map(|t| &t.kind);
                let table = matches!(assign, Some(TokKind::Assign));
                if table {
                    if let Some(table_close) = brace_end(tokens, index + 2) {
                        if let (Some(open_token), Some(close_token)) =
                            (tokens.get(index + 2), tokens.get(table_close))
                        {
                            let interior = Span {
                                start: open_token.end,
                                end: close_token.start,
                            };
                            let lines = ActionList::parse(src, interior)
                                .map(|list| {
                                    list.items
                                        .iter()
                                        .filter_map(|item| item.line)
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            return (Some(interior), lines);
                        }
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    (None, Vec::new())
}

/// The leading number of `OnAnswer{N;`: the digits before the `;`.
fn answer_id_of(src: &[u8], tokens: &[LexToken], from: usize, to: usize) -> Option<u32> {
    for index in from..to {
        if matches!(tokens.get(index).map(|t| &t.kind), Some(TokKind::Semi)) {
            break;
        }
        if let Some(TokKind::Number) = tokens.get(index).map(|t| &t.kind) {
            let token = tokens.get(index)?;
            let text = std::str::from_utf8(
                slice(
                    src,
                    Span {
                        start: token.start,
                        end: token.end,
                    },
                )
                .ok()?,
            )
            .ok()?;
            if let Ok(value) = text.trim().parse::<u32>() {
                return Some(value);
            }
        }
    }
    None
}

/// The offset of the `EndDefinition` call's name.
fn end_definition(tokens: &[LexToken]) -> Option<usize> {
    tokens
        .iter()
        .position(|token| matches!(&token.kind, TokKind::Name(name) if name == "EndDefinition"))
        .and_then(|index| tokens.get(index).map(|token| token.start))
}

/// The offset of the first byte of the line `offset` lies on.
fn line_start(src: &[u8], offset: usize) -> usize {
    let upto = src.get(..offset.min(src.len())).unwrap_or_default();
    match upto.iter().rposition(|byte| *byte == b'\n') {
        Some(newline) => newline.saturating_add(1),
        None => 0,
    }
}

/// The whitespace `offset`'s line starts with, when the line holds nothing else before it.
fn line_indent(src: &[u8], offset: usize) -> String {
    let start = line_start(src, offset);
    let indent = src.get(start..offset).unwrap_or_default();
    if indent.iter().all(u8::is_ascii_whitespace) {
        String::from_utf8_lossy(indent).into_owned()
    } else {
        "\t".to_string()
    }
}

/// The index of the `}` matching the `{` at `open`.
fn brace_end(tokens: &[LexToken], open: usize) -> Option<usize> {
    if !matches!(tokens.get(open).map(|t| &t.kind), Some(TokKind::Open('{'))) {
        return None;
    }
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            TokKind::Open('{') => depth = depth.saturating_add(1),
            TokKind::Close('}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The name token at `index`.
fn name_at(tokens: &[LexToken], index: usize) -> Option<&str> {
    match tokens.get(index).map(|token| &token.kind) {
        Some(TokKind::Name(name)) => Some(name.as_str()),
        _ => None,
    }
}

/// One significant token with its byte span.
///
/// `sf_lua::lex` reports a token's kind and line but not its offset, and a patch needs the bytes
/// back exactly; this scan therefore runs beside it, and [`scan_matches_sf_lua`] proves the two
/// agree on where the structures are.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LexToken {
    kind: TokKind,
    start: usize,
    end: usize,
}

/// The token kinds a patch needs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TokKind {
    Name(String),
    Number,
    Str,
    /// `{`, `(`, `[`
    Open(char),
    /// `}`, `)`, `]`
    Close(char),
    Comma,
    Semi,
    Assign,
    Other,
}

/// Tokenize `src`, skipping whitespace, comments, strings and numbers' bodies.
fn scan(src: &[u8]) -> Vec<LexToken> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(&byte) = src.get(at) {
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if byte == b'-' && src.get(at + 1) == Some(&b'-') {
            at = skip_comment(src, at + 2);
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            let end = skip_quoted(src, at + 1, byte);
            out.push(LexToken {
                kind: TokKind::Str,
                start: at,
                end,
            });
            at = end;
            continue;
        }
        if byte == b'[' {
            if let Some(end) = skip_long_bracket(src, at) {
                out.push(LexToken {
                    kind: TokKind::Str,
                    start: at,
                    end,
                });
                at = end;
                continue;
            }
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let mut end = at + 1;
            while src
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                end += 1;
            }
            let name = String::from_utf8_lossy(src.get(at..end).unwrap_or_default()).into_owned();
            out.push(LexToken {
                kind: TokKind::Name(name),
                start: at,
                end,
            });
            at = end;
            continue;
        }
        if byte.is_ascii_digit()
            || (byte == b'.' && src.get(at + 1).is_some_and(u8::is_ascii_digit))
        {
            let mut end = at + 1;
            while src
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
            {
                end += 1;
            }
            out.push(LexToken {
                kind: TokKind::Number,
                start: at,
                end,
            });
            at = end;
            continue;
        }
        let kind = match byte {
            b'{' => TokKind::Open('{'),
            b'(' => TokKind::Open('('),
            b'[' => TokKind::Open('['),
            b'}' => TokKind::Close('}'),
            b')' => TokKind::Close(')'),
            b']' => TokKind::Close(']'),
            b',' => TokKind::Comma,
            b';' => TokKind::Semi,
            b'=' => TokKind::Assign,
            _ => TokKind::Other,
        };
        out.push(LexToken {
            kind,
            start: at,
            end: at + 1,
        });
        at += 1;
    }
    out
}

/// The offset past the comment that starts after `--` (at `at`): a long bracket or a line end.
fn skip_comment(src: &[u8], at: usize) -> usize {
    if let Some(end) = skip_long_bracket(src, at) {
        return end;
    }
    let mut end = at;
    while src.get(end).is_some_and(|b| *b != b'\n') {
        end += 1;
    }
    end
}

/// The offset past the `'…'`/`"…"` literal whose body starts at `at`.
fn skip_quoted(src: &[u8], at: usize, quote: u8) -> usize {
    let mut end = at;
    while let Some(&byte) = src.get(end) {
        if byte == b'\\' {
            end = end.saturating_add(2);
            continue;
        }
        end += 1;
        if byte == quote {
            return end;
        }
    }
    end
}

/// The offset past a `[[…]]`/`[==[…]==]` bracket starting at `at`, when one starts there.
fn skip_long_bracket(src: &[u8], at: usize) -> Option<usize> {
    if src.get(at) != Some(&b'[') {
        return None;
    }
    let mut level = 0usize;
    let mut probe = at + 1;
    while src.get(probe) == Some(&b'=') {
        level += 1;
        probe += 1;
    }
    if src.get(probe) != Some(&b'[') {
        return None;
    }
    let mut end = probe + 1;
    while let Some(&byte) = src.get(end) {
        if byte == b']' {
            let mut close = end + 1;
            let mut seen = 0usize;
            while seen < level && src.get(close) == Some(&b'=') {
                seen += 1;
                close += 1;
            }
            if seen == level && src.get(close) == Some(&b']') {
                return Some(close + 1);
            }
        }
        end += 1;
    }
    Some(end)
}

/// Whether our scan splits the source where `sf_lua::lex` does, for the structures a patch reads:
/// the braces, the commas and the strings.
pub fn scan_matches_sf_lua(src: &[u8]) -> bool {
    let ours = scan(src);
    let Ok(theirs) = sf_lua::lex(src) else {
        return false;
    };
    let mine = ours.iter().filter(|token| {
        matches!(
            token.kind,
            TokKind::Open('{') | TokKind::Close('}') | TokKind::Comma
        )
    });
    let their = theirs
        .iter()
        .filter(|token| matches!(token.token, Token::LBrace | Token::RBrace | Token::Comma));
    let theirs: Vec<&Lexed> = their.collect();
    let mine: Vec<&LexToken> = mine.collect();
    mine.len() == theirs.len()
        && mine.iter().zip(&theirs).all(|(a, b)| {
            matches!(
                (&a.kind, &b.token),
                (TokKind::Open('{'), Token::LBrace)
                    | (TokKind::Close('}'), Token::RBrace)
                    | (TokKind::Comma, Token::Comma)
            )
        })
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
    use std::path::Path;

    const CAPTAIN: &str = r#"function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

	OnBeginDialog{
		Conditions = {
			IsPlayerFlagFalse{Name = "FlagCaptainKnown"},
		},
		Actions = {
			Say{Tag = "captain001", String = "Willkommen!"},
			Answer{Tag = "captain001PC", String = "Was ist das hier?", AnswerId = 1},
		}}

	OnAnswer{1;
		Conditions = {
		},
		Actions = {
			Say{Tag = "captain002", String = "Graufurt."},
			Answer{Tag = "", String = "", AnswerId = 2},
		}}

	EndDefinition()
end
"#;

    #[test]
    fn a_new_npc_gets_a_script_of_its_own_and_then_lines_like_any_other() {
        let dir = std::env::temp_dir().join(format!("sf-dialog-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = crate::campaign::data::CampaignData {
            mod_dir: Some(dir.clone()),
            lua_root: dir.join("no-lua"),
            ..Default::default()
        };
        let made = create_script(&data, 901, 61001, NewLine::say("a1", "Hallo.")).expect("created");
        assert!(
            made.file.ends_with("script/p901/n61001.lua"),
            "{}",
            made.file.display()
        );
        assert_eq!(made.handlers, 1);
        // A second create is refused: the script is edited from here on.
        assert!(create_script(&data, 901, 61001, NewLine::say("a1", "x")).is_err());
        assert!(create_script(&data, 901, 0, NewLine::say("a1", "x")).is_err());
        let again = write_edit(
            &data,
            901,
            61001,
            &DialogEdit::AddLine {
                handler: 0,
                at: 1,
                line: NewLine::say("a2", "Noch eine."),
            },
        )
        .expect("a line is added to the new script");
        assert!(!again.copied);
        let bytes = std::fs::read(&made.file).expect("read");
        assert_eq!(lines_of(&bytes, 0).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lines_of(src: &[u8], handler: usize) -> Vec<(LineKind, String, String)> {
        scan_source("n0.lua", src)
            .handlers
            .get(handler)
            .map(|handler| {
                handler
                    .lines
                    .iter()
                    .map(|line| (line.kind, line.tag.clone(), line.text.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn the_scan_finds_the_handlers_and_their_line_items() {
        let sites = handlers(CAPTAIN.as_bytes());
        assert_eq!(sites.len(), 2);
        assert_eq!(sites[0].kind, HandlerKind::Begin);
        assert_eq!(sites[0].answer, None);
        assert_eq!(sites[0].lines, vec![LineKind::Say, LineKind::Answer]);
        assert!(sites[0].actions.is_some());
        assert_eq!(sites[1].kind, HandlerKind::Answer);
        assert_eq!(sites[1].answer, Some(1));
        assert_eq!(sites[1].lines.len(), 2);
        // The handler's span starts at its name and ends at its outer brace.
        let span = sites[0].span;
        assert_eq!(
            Some(&CAPTAIN[span.start..span.end]),
            Some("OnBeginDialog{\n\t\tConditions = {\n\t\t\tIsPlayerFlagFalse{Name = \"FlagCaptainKnown\"},\n\t\t},\n\t\tActions = {\n\t\t\tSay{Tag = \"captain001\", String = \"Willkommen!\"},\n\t\t\tAnswer{Tag = \"captain001PC\", String = \"Was ist das hier?\", AnswerId = 1},\n\t\t}}")
        );
        assert!(scan_matches_sf_lua(CAPTAIN.as_bytes()));
    }

    #[test]
    fn an_added_line_is_the_only_change_and_the_script_still_parses() {
        let line = NewLine::say("captain003", "Neue Zeile.");
        let edit = DialogEdit::AddLine {
            handler: 0,
            at: 1,
            line: line.clone(),
        };
        let patched = apply_edit(CAPTAIN.as_bytes(), &edit).expect("the line is added");
        let text = String::from_utf8(patched.clone()).expect("the file stays text");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
        // The new line is the handler's second, between the Say and the Answer.
        assert_eq!(
            lines_of(&patched, 0),
            vec![
                (
                    LineKind::Say,
                    "captain001".to_string(),
                    "Willkommen!".to_string()
                ),
                (
                    LineKind::Say,
                    "captain003".to_string(),
                    "Neue Zeile.".to_string()
                ),
                (
                    LineKind::Answer,
                    "captain001PC".to_string(),
                    "Was ist das hier?".to_string()
                ),
            ]
        );
        // Everything but the inserted bytes is the original file, and the other handler is
        // untouched to the byte.
        let inserted = "\n\t\t\tSay{Tag = \"captain003\", String = \"Neue Zeile.\"},";
        let (before, after) = text.split_once(inserted).expect("the line is there");
        assert_eq!(format!("{before}{after}"), CAPTAIN);
        assert!(text.contains(sites_second_handler()));
        // The line's new text id joins what the dialog model reports.
        assert_eq!(
            scan_source("n0.lua", &patched).handlers[1].lines.len(),
            2,
            "the answer handler is unchanged"
        );
    }

    /// A quest action the form adds is a verbatim `Actions` entry at the end of the handler: the
    /// script still parses, the lines are untouched, and the scan reports the call as a quest step
    /// (EDITOR-CAMPAIGN gap 4).
    #[test]
    fn an_added_quest_action_is_the_handlers_last_action_and_still_parses() {
        let patched = apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::AddAction {
                handler: 0,
                call: "QuestSolve{QuestId = 9001}".to_string(),
            },
        )
        .expect("the action is added");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
        let text = String::from_utf8(patched.clone()).expect("the file stays text");
        assert!(text.contains("QuestSolve{QuestId = 9001}"), "{text}");
        // The lines stay what they were; the call is a quest step of the same handler.
        assert_eq!(lines_of(&patched, 0).len(), 2);
        let scanned = crate::campaign::scripts::scan_source("n0.lua", &patched);
        let handler = scanned.handlers.first().expect("the first handler");
        assert!(
            handler.quests.iter().any(|step| step.call == "QuestSolve"),
            "{:?}",
            handler.quests
        );
        // The second handler keeps every byte.
        assert!(text.contains(sites_second_handler()));
        // An empty call, and one that spans lines, are refused before anything is written.
        assert!(apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::AddAction {
                handler: 0,
                call: "   ".to_string(),
            }
        )
        .is_err());
        assert!(apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::AddAction {
                handler: 0,
                call: "QuestSolve{\n QuestId = 1 }".to_string(),
            }
        )
        .is_err());
    }

    /// The second handler of the fixture from its name to its closing brace.
    fn sites_second_handler() -> &'static str {
        "OnAnswer{1;\n\t\tConditions = {\n\t\t},\n\t\tActions = {\n\t\t\tSay{Tag = \"captain002\", String = \"Graufurt.\"},\n\t\t\tAnswer{Tag = \"\", String = \"\", AnswerId = 2},\n\t\t}}"
    }

    #[test]
    fn a_removed_and_a_moved_line_leave_the_other_actions_in_place() {
        let removed = apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::RemoveLine {
                handler: 0,
                line: 0,
            },
        )
        .expect("the line goes");
        assert!(sf_lua::check("n0.lua", &removed).is_ok());
        assert_eq!(lines_of(&removed, 0).len(), 1);
        assert_eq!(lines_of(&removed, 0)[0].0, LineKind::Answer);
        assert!(String::from_utf8(removed)
            .unwrap()
            .contains(sites_second_handler()));

        let moved = apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::MoveLine {
                handler: 0,
                from: 0,
                to: 1,
            },
        )
        .expect("the lines swap");
        assert!(sf_lua::check("n0.lua", &moved).is_ok());
        let lines = lines_of(&moved, 0);
        assert_eq!(lines[0].0, LineKind::Answer);
        assert_eq!(lines[0].1, "captain001PC");
        assert_eq!(lines[1].1, "captain001");
        // A line past the end is refused.
        assert!(apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::RemoveLine {
                handler: 0,
                line: 7
            }
        )
        .is_err());
        assert!(apply_edit(
            CAPTAIN.as_bytes(),
            &DialogEdit::MoveLine {
                handler: 0,
                from: 0,
                to: 7
            }
        )
        .is_err());
    }

    #[test]
    fn a_new_handler_is_inserted_before_the_first_of_its_kind() {
        let mut handler = NewHandler::begin(NewLine::say("captain004", "Noch etwas?"));
        handler.conditions = "Negated(IsPlayerFlagFalse{Name = \"FlagCaptainKnown\"})".to_string();
        let patched = apply_edit(CAPTAIN.as_bytes(), &DialogEdit::AddHandler(handler.clone()))
            .expect("the handler is added");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
        let sites = handlers(&patched);
        assert_eq!(sites.len(), 3);
        assert_eq!(
            sites[0].kind,
            HandlerKind::Begin,
            "the new entry point is first"
        );
        let begin = &scan_source("n0.lua", &patched).handlers[0];
        assert_eq!(begin.lines.len(), 1);
        assert_eq!(begin.lines[0].tag, "captain004");
        assert_eq!(begin.lines[0].text, "Noch etwas?");
        // The new conditions are the ones typed, verbatim.
        let text = String::from_utf8(patched.clone()).unwrap();
        assert!(text.contains("Negated(IsPlayerFlagFalse{Name = \"FlagCaptainKnown\"}),"));
        // Removing the inserted block gives the file back, byte for byte.
        let block = handler_code("\t", &handler, "\n").expect("the handler's text");
        let text = String::from_utf8(patched).expect("the file stays text");
        let (head, rest) = CAPTAIN
            .split_once("\n\n\tOnBeginDialog{")
            .expect("the first handler follows a blank line");
        assert_eq!(text, format!("{head}\n\n{block}\n\tOnBeginDialog{{{rest}"));
    }

    #[test]
    fn a_new_answer_handler_joins_the_handlers_of_its_answer() {
        let handler = NewHandler {
            kind: HandlerKind::Answer,
            answer: Some(1),
            conditions: String::new(),
            lines: vec![NewLine::say("captain005", "Antwort.")],
        };
        let patched = apply_edit(CAPTAIN.as_bytes(), &DialogEdit::AddHandler(handler))
            .expect("the handler is added");
        let sites = handlers(&patched);
        assert_eq!(sites.len(), 3);
        assert_eq!(sites[1].kind, HandlerKind::Answer);
        assert_eq!(sites[1].answer, Some(1), "the new answer handler is first");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
    }

    #[test]
    fn a_line_is_written_as_the_scripts_encoding_and_escapes() {
        let line = NewLine {
            kind: LineKind::Offer,
            tag: "captain006".to_string(),
            text: "Grüße, \"Freund\"!".to_string(),
            answer_id: Some(4),
            color: Some("ColorDarkOrange".to_string()),
        };
        let code = line_code(&line).expect("the line builds");
        assert_eq!(
            code,
            "OfferAnswer{Tag = \"captain006\", String = \"Gr\\252\\223e, \\\"Freund\\\"!\", \
             AnswerId = 4, Color = ColorDarkOrange}"
        );
        // The escape is a byte of the scripts' CP1252, and a character CP1252 cannot hold is
        // refused rather than mangled.
        assert!(lua_string("\u{3042}").is_err());
        // An offer without an answer id is refused: the player could not choose it.
        let no_id = NewLine {
            answer_id: None,
            ..line
        };
        assert!(line_code(&no_id).is_err());
    }

    #[test]
    fn a_handler_without_an_actions_table_is_refused() {
        let src = br#"
	OnBeginDialog{
		Conditions = {
			IsPlayerFlagFalse{Name = "X"},
		}}
	EndDefinition()
"#;
        let sites = handlers(src);
        assert_eq!(sites.len(), 1);
        assert!(sites[0].actions.is_none());
        let error = apply_edit(
            src,
            &DialogEdit::AddLine {
                handler: 0,
                at: 0,
                line: NewLine::say("x", "y"),
            },
        )
        .expect_err("there is no actions table");
        assert!(error.contains("Actions"), "{error}");
        // A file with neither a handler of the kind nor an EndDefinition() cannot take one.
        let no_end = b"function f() end";
        assert!(apply_edit(
            no_end,
            &DialogEdit::AddHandler(NewHandler::begin(NewLine::say("x", "y")))
        )
        .is_err());
    }

    #[test]
    fn a_new_handler_in_a_crlf_file_keeps_one_line_ending() {
        let src = CAPTAIN.replace('\n', "\r\n");
        let handler = NewHandler::begin(NewLine::say("captain007", "Neu."));
        let patched = apply_edit(src.as_bytes(), &DialogEdit::AddHandler(handler.clone()))
            .expect("the handler is added");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
        let lf = patched.iter().filter(|byte| **byte == b'\n').count();
        let crlf = patched.windows(2).filter(|pair| *pair == b"\r\n").count();
        assert_eq!(lf, crlf, "no bare LF was added to a CRLF file");
        let code = handler_code("\t", &handler, "\r\n").expect("the handler's text");
        assert!(String::from_utf8(patched).unwrap().contains(&code));
    }

    #[test]
    fn strings_and_comments_hide_no_structure() {
        let src = b"OnBeginDialog{Actions = {Say{Tag = \"a},{\", String = \"-- }\"},},} -- } }\n--[[ } ]]";
        assert!(scan_matches_sf_lua(src));
        let sites = handlers(src);
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].lines, vec![LineKind::Say]);
        let patched = apply_edit(
            src,
            &DialogEdit::AddLine {
                handler: 0,
                at: 1,
                line: NewLine::say("b", "x"),
            },
        )
        .expect("the line is added");
        assert!(sf_lua::check("n0.lua", &patched).is_ok());
        assert_eq!(lines_of(&patched, 0).len(), 2);
    }

    /// The real install: a line added to the Captain's dialog, written as the mod's copy, and the
    /// campaign's own reader finds it there.
    #[test]
    fn the_corpus_captain_gains_a_line_in_the_mods_copy() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let dir = std::env::temp_dir().join(format!("sf-campaign-dialog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = CampaignData::load(Path::new(&install), Some(&dir)).expect("the install loads");
        let base = data.script_dir(63).join("n3260.lua");
        let original = std::fs::read(&base).expect("the Captain's script is there");
        assert!(scan_matches_sf_lua(&original), "{}", base.display());
        let before = handlers(&original).len();
        assert!(before >= 8, "{before} handlers");

        let line = NewLine::say("captain900", "Eine Zeile aus dem Editor.");
        let write = write_edit(
            &data,
            63,
            3260,
            &DialogEdit::AddLine {
                handler: 0,
                at: 0,
                line: line.clone(),
            },
        )
        .expect("the edit writes");
        assert!(write.copied, "the mod had no copy yet");
        assert!(
            write.file.ends_with("script/p63/n3260.lua"),
            "{}",
            write.file.display()
        );
        assert_eq!(write.handlers, before, "a line adds no handler");
        // The install's file is untouched.
        assert_eq!(std::fs::read(&base).expect("the base is there"), original);

        let written = std::fs::read(&write.file).expect("the mod's copy is there");
        assert!(sf_lua::check("n3260.lua", &written).is_ok());
        // The corpus file is CRLF; the added line's own bytes are one line, so the file keeps a
        // single line ending.
        let lf = written.iter().filter(|byte| **byte == b'\n').count();
        let crlf = written.windows(2).filter(|pair| *pair == b"\r\n").count();
        assert_eq!(lf, crlf, "no bare LF was added to a CRLF file");
        // The campaign's reader sees the mod's copy (`scan_platform`'s shadowing rule) with the
        // new line on the Captain's first handler.
        use crate::campaign::scripts::scan_platform;
        let scripts = scan_platform(&data, 63);
        let captain = scripts.npc(3260).expect("the Captain still has a dialog");
        let first = captain.handlers.first().expect("a first handler");
        assert_eq!(first.lines[0].tag, "captain900");
        assert_eq!(first.lines[0].text, "Eine Zeile aus dem Editor.");
        // A second edit patches the mod's copy, not the install's.
        let write = write_edit(
            &data,
            63,
            3260,
            &DialogEdit::RemoveLine {
                handler: 0,
                line: 0,
            },
        )
        .expect("the second edit writes");
        assert!(!write.copied);
        assert_eq!(std::fs::read(&base).expect("the base is there"), original);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
