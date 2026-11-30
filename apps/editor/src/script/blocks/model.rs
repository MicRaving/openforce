// SPDX-License-Identifier: GPL-3.0-or-later
//! The block tree behind the script editor's block view (`docs/EDITOR-PLAN.md` M-E7, decision 3:
//! the common subset first, a code escape hatch for the rest).
//!
//! A **block** is one statement of the shipped dialect: a call with a table (`QuestState{QuestId =
//! 90}`), a call with parentheses, an assignment, an `if`, a loop, a function definition, a
//! `return`. Its parameters are fields and values, which the view draws as editable rows. A
//! statement outside that subset is a [`Kind::Code`] block that holds its exact original text.
//!
//! Round trip is the contract: every block keeps the exact source text it was parsed from while
//! no edit has reached it ([`Block::raw`]), and a body keeps the text between its statements
//! ([`Item::lead`], [`Body::tail`]). A file that was never edited in block view therefore prints
//! back byte for byte ([`Tree::print`]). Only a block an edit reached ([`Block::forget_raw`]) is
//! laid out again from its fields, which is why an edit changes one statement rather than the
//! file.

/// Longer calls print one field per line, so a block's parameters stay readable.
const MAX_INLINE: usize = 72;

/// One statement of the script: its kind, and the exact text while it is unedited.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: Kind,
    /// The text this block was parsed from. `None` once an edit reached it, so printing lays it
    /// out again from `kind`.
    raw: Option<String>,
}

impl Block {
    /// A block built here (not parsed): it prints from its fields.
    pub fn new(kind: Kind) -> Self {
        Block { kind, raw: None }
    }

    /// A parsed block, keeping the exact text it came from.
    pub fn parsed(kind: Kind, raw: String) -> Self {
        Block {
            kind,
            raw: Some(raw),
        }
    }

    /// A statement outside the subset, kept verbatim.
    pub fn code(text: String) -> Self {
        Block {
            kind: Kind::Code(text),
            raw: None,
        }
    }

    /// The text this block was parsed from, while nothing has edited it.
    pub fn raw(&self) -> Option<&str> {
        self.raw.as_deref()
    }

    /// Drop the exact text, so the block is laid out again from its fields. An edit calls this on
    /// the block it changed and on every block containing it.
    pub fn forget_raw(&mut self) {
        self.raw = None;
    }

    /// Whether printing this block reuses its original text.
    pub fn is_verbatim(&self) -> bool {
        self.raw.is_some()
    }

    /// What kind of block this is, one word for the view's frame titles.
    pub fn label(&self) -> &'static str {
        match &self.kind {
            Kind::Function(_) => "function",
            Kind::If(_) => "if",
            Kind::Loop(_) => "loop",
            Kind::Assign(_) => "set",
            Kind::Return(_) => "return",
            Kind::Call(_) => "call",
            Kind::Code(_) => "code",
        }
    }

    /// The name the view heads this block with: the called name, the function's name, the
    /// assignment's target, or the first line of a code block.
    pub fn title(&self) -> String {
        match &self.kind {
            Kind::Function(f) => header_name(&f.header).unwrap_or_else(|| f.header.clone()),
            Kind::If(_) => "if".to_string(),
            Kind::Loop(l) => {
                let head = l.header.split_whitespace().next().unwrap_or("loop");
                head.to_string()
            }
            Kind::Assign(a) => a.target.clone(),
            Kind::Return(_) => "return".to_string(),
            Kind::Call(c) => c.target.clone(),
            Kind::Code(text) => text
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(48)
                .collect(),
        }
    }

    /// Write the block, without the leading whitespace (that is the item's [`lead`]).
    /// `indent` is the indentation of the line the block starts on; `unit` one nesting step.
    pub fn write(&self, out: &mut String, indent: &str, unit: &str) {
        if let Some(raw) = &self.raw {
            out.push_str(raw);
            return;
        }
        match &self.kind {
            Kind::Function(f) => {
                out.push_str(&f.header);
                f.body.write(out, &format!("{indent}{unit}"), unit);
                out.push_str("end");
            }
            Kind::If(i) => {
                for (n, arm) in i.arms.iter().enumerate() {
                    if n == 0 {
                        out.push_str("if ");
                    } else {
                        out.push_str("elseif ");
                    }
                    out.push_str(arm.cond.trim());
                    out.push_str(" then");
                    arm.body.write(out, &format!("{indent}{unit}"), unit);
                }
                if let Some(otherwise) = &i.otherwise {
                    out.push_str("else");
                    otherwise.write(out, &format!("{indent}{unit}"), unit);
                }
                out.push_str("end");
            }
            Kind::Loop(l) => {
                out.push_str(l.header.trim_end());
                l.body.write(out, &format!("{indent}{unit}"), unit);
                out.push_str(&l.ending);
            }
            Kind::Assign(a) => {
                if a.local {
                    out.push_str("local ");
                }
                out.push_str(a.target.trim());
                if !a.values.is_empty() {
                    out.push_str(" = ");
                    write_values(out, &a.values, indent, unit);
                }
            }
            Kind::Return(r) => {
                out.push_str("return");
                if !r.values.is_empty() {
                    out.push(' ');
                    write_values(out, &r.values, indent, unit);
                }
            }
            Kind::Call(c) => c.write(out, indent, unit, false),
            Kind::Code(text) => out.push_str(text),
        }
    }
}

/// The items of one chunk or one body, and the text that follows the last of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Body {
    pub items: Vec<Item>,
    /// Whitespace (and comments) after the last statement, before the body's terminator.
    pub tail: String,
}

impl Body {
    pub fn write(&self, out: &mut String, indent: &str, unit: &str) {
        for item in &self.items {
            out.push_str(&item.lead);
            item.block.write(out, indent, unit);
            out.push_str(&item.trailing);
        }
        out.push_str(&self.tail);
    }

    /// The lead for a statement appended here: a newline and the indentation the body's
    /// statements already use, or `indent` when it has none yet.
    pub fn lead_for_new(&self, indent: &str) -> String {
        let own = self
            .items
            .last()
            .map_or_else(|| indent.to_string(), Item::indent);
        format!("\n{own}")
    }
}

/// One statement and the text before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Whitespace and whole-line comments before the statement, exactly as parsed.
    pub lead: String,
    pub block: Block,
    /// The `;` and the comment that sat on the statement's own line, kept after it.
    pub trailing: String,
}

impl Item {
    /// A statement with a newline-and-indent lead before it and nothing after it.
    pub fn new(lead: String, block: Block) -> Self {
        Item {
            lead,
            block,
            trailing: String::new(),
        }
    }

    /// The indentation of the line this statement starts on: the whitespace after the last
    /// newline of its lead.
    pub fn indent(&self) -> String {
        self.lead
            .rsplit_once('\n')
            .map_or_else(|| self.lead.clone(), |(_, rest)| rest.to_string())
    }

    /// Point the statement at `indent`, keeping its lead's line count, so a block moved into
    /// another body lines up there.
    pub fn reindent(&mut self, indent: &str) {
        match self.lead.rfind('\n') {
            Some(at) => {
                self.lead.truncate(at + 1);
                self.lead.push_str(indent);
            }
            None => self.lead = indent.to_string(),
        }
    }

    /// Move the statement's exact text aside, so it prints from its fields after a change here.
    pub fn forget_raw(&mut self) {
        self.block.forget_raw();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Function(Function),
    If(If),
    Loop(Loop),
    Assign(Assign),
    Return(Return),
    Call(Call),
    /// A statement outside the subset: exact text, nothing interpreted.
    Code(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// `function Name(params)`, or `local function Name(params)`, exactly as written.
    pub header: String,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq)]
pub struct If {
    pub arms: Vec<Arm>,
    pub otherwise: Option<Body>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub cond: String,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loop {
    /// `for i = 1, 3 do`, `while x do` or `do`.
    pub header: String,
    pub body: Body,
    /// `end`, or `until <cond>` for a `repeat`.
    pub ending: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Assign {
    pub local: bool,
    /// The names assigned to, as written (`x`, `a.b`, `t[1]`).
    pub target: String,
    pub values: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Return {
    pub values: Vec<Expr>,
}

/// A call: `Name{field = value, ...}` (the shipped dialect) or `Name(a, b)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The callee as written: `QuestState`, `figure:GetHealth`, `string.format`.
    pub target: String,
    pub args: Args,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Args {
    /// One table constructor: the fields the block editor draws as rows.
    Table(Vec<Field>),
    /// Arguments in parentheses.
    Positional(Vec<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The field name, or `None` for a list element.
    pub key: Option<String>,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// A value the subset does not model, kept as written (a number, a string, a constant, an
    /// expression).
    Raw(String),
    /// A nested call, drawn as a frame of its own.
    Call(Box<Call>),
    /// A nested table constructor.
    List(Vec<Field>),
}

impl Call {
    /// A call with no arguments, which is what the palette inserts before anything is typed in.
    pub fn empty(target: impl Into<String>) -> Self {
        Call {
            target: target.into(),
            args: Args::Positional(Vec::new()),
        }
    }

    /// The value text this call would print on one line, for a label.
    pub fn inline_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, "", "    ", true);
        out
    }

    /// Whether this call reads as one line inside `indent`: every field simple and the whole
    /// call short enough to stay readable.
    fn fits_on_one_line(&self, indent: &str, unit: &str) -> bool {
        let mut probe = String::new();
        self.write(&mut probe, indent, unit, true);
        probe.chars().count() + indent.chars().count() <= MAX_INLINE
    }

    fn write(&self, out: &mut String, indent: &str, unit: &str, inline: bool) {
        out.push_str(self.target.trim());
        match &self.args {
            Args::Positional(args) => {
                out.push('(');
                write_values(out, args, indent, unit);
                out.push(')');
            }
            Args::Table(fields) => {
                if fields.is_empty() {
                    out.push_str("{}");
                    return;
                }
                let one_line = fields.iter().all(|f| f.value.is_simple())
                    && (inline || self.fits_on_one_line(indent, unit));
                out.push('{');
                if one_line {
                    for (n, field) in fields.iter().enumerate() {
                        if n > 0 {
                            out.push_str(", ");
                        }
                        field.write(out, indent, unit, true);
                    }
                    out.push('}');
                } else {
                    let inner = format!("{indent}{unit}");
                    for field in fields {
                        out.push('\n');
                        out.push_str(&inner);
                        field.write(out, &inner, unit, true);
                        out.push(',');
                    }
                    out.push('\n');
                    out.push_str(indent);
                    out.push('}');
                }
            }
        }
    }
}

impl Field {
    fn write(&self, out: &mut String, indent: &str, unit: &str, inline: bool) {
        if let Some(key) = &self.key {
            out.push_str(key.trim());
            out.push_str(" = ");
        }
        self.value.write(out, indent, unit, inline);
    }
}

impl Expr {
    /// True when the value reads on one line: it prints inline, and stays short enough to sit in
    /// a one-line call.
    pub fn is_simple(&self) -> bool {
        let text = self.inline_text();
        !text.contains('\n') && text.chars().count() <= 60
    }

    /// The value as it reads on one line, for a button or a tooltip.
    pub fn inline_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, "", "    ", true);
        out
    }

    fn write(&self, out: &mut String, indent: &str, unit: &str, inline: bool) {
        match self {
            Expr::Raw(text) => out.push_str(text.trim()),
            Expr::Call(call) => call.write(out, indent, unit, inline),
            Expr::List(fields) => {
                if fields.is_empty() {
                    out.push_str("{}");
                    return;
                }
                let one_line = fields.iter().all(|f| f.value.is_simple())
                    && (inline || {
                        let mut probe = String::new();
                        for (n, field) in fields.iter().enumerate() {
                            if n > 0 {
                                probe.push_str(", ");
                            }
                            field.write(&mut probe, indent, unit, true);
                        }
                        probe.chars().count() + indent.chars().count() + 2 <= MAX_INLINE
                    });
                out.push('{');
                if one_line {
                    for (n, field) in fields.iter().enumerate() {
                        if n > 0 {
                            out.push_str(", ");
                        }
                        field.write(out, indent, unit, true);
                    }
                    out.push('}');
                } else {
                    let inner = format!("{indent}{unit}");
                    for field in fields {
                        out.push('\n');
                        out.push_str(&inner);
                        field.write(out, &inner, unit, true);
                        out.push(',');
                    }
                    out.push('\n');
                    out.push_str(indent);
                    out.push('}');
                }
            }
        }
    }
}

fn write_values(out: &mut String, values: &[Expr], indent: &str, unit: &str) {
    for (n, value) in values.iter().enumerate() {
        if n > 0 {
            out.push_str(", ");
        }
        value.write(out, indent, unit, true);
    }
}

/// The name a function header declares: the last identifier before its parameter list.
fn header_name(header: &str) -> Option<String> {
    let before_params = header.split_once('(').map_or(header, |(head, _)| head);
    before_params
        .split_whitespace()
        .last()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// The whole script as blocks.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub body: Body,
    /// One nesting step, detected from the file (`\t` when the file indents with tabs, else four
    /// spaces), so a block added here lines up with what is already there.
    pub unit: String,
}

impl Default for Tree {
    fn default() -> Self {
        Tree {
            body: Body::default(),
            unit: "    ".to_string(),
        }
    }
}

impl Tree {
    /// Parse `src` into blocks. Never fails: a statement outside the subset is a code block, so
    /// the text always comes back from [`Tree::print`].
    pub fn parse(src: &str) -> Tree {
        let parser = crate::script::blocks::parse::Parser::new(src);
        Tree {
            body: parser.chunk(),
            unit: detect_unit(src),
        }
    }

    /// The script text the tree prints to. A tree parsed from a file and never edited prints the
    /// file byte for byte.
    pub fn print(&self) -> String {
        let mut out = String::new();
        self.body.write(&mut out, "", &self.unit);
        out
    }

    /// How many blocks of each kind the tree holds, counted recursively.
    pub fn census(&self) -> Census {
        let mut census = Census::default();
        census.add_body(&self.body);
        census
    }

    /// The calls the script makes with a table, first occurrence first, most used first: what the
    /// block palette offers as "this script's calls" (`OnOneTimeEvent`, `QuestState`, ...), with
    /// their field names as a shape for a new block.
    pub fn signatures(&self) -> Vec<Signature> {
        let mut found: Vec<Signature> = Vec::new();
        collect_signatures(&self.body, &mut found);
        found.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        found
    }

    /// The text of every code block, in file order: what the subset does not cover.
    pub fn code_texts(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        collect_code(&self.body, &mut out);
        out
    }
}

/// One call name the script uses, and the fields its first table call names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub keys: Vec<String>,
    pub count: usize,
}

/// How many blocks of each kind a script has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Census {
    pub functions: usize,
    pub ifs: usize,
    pub loops: usize,
    pub assigns: usize,
    pub returns: usize,
    pub calls: usize,
    pub code: usize,
}

impl Census {
    pub fn blocks(&self) -> usize {
        self.functions
            + self.ifs
            + self.loops
            + self.assigns
            + self.returns
            + self.calls
            + self.code
    }

    /// True when every statement is a block of the subset: nothing fell back to a code block.
    pub fn is_all_blocks(&self) -> bool {
        self.code == 0
    }

    fn add(&mut self, block: &Block) {
        match &block.kind {
            Kind::Function(f) => {
                self.functions += 1;
                self.add_body(&f.body);
            }
            Kind::If(i) => {
                self.ifs += 1;
                for arm in &i.arms {
                    self.add_body(&arm.body);
                }
                if let Some(otherwise) = &i.otherwise {
                    self.add_body(otherwise);
                }
            }
            Kind::Loop(l) => {
                self.loops += 1;
                self.add_body(&l.body);
            }
            Kind::Assign(_) => self.assigns += 1,
            Kind::Return(_) => self.returns += 1,
            Kind::Call(_) => self.calls += 1,
            Kind::Code(_) => self.code += 1,
        }
    }

    fn add_body(&mut self, body: &Body) {
        for item in &body.items {
            self.add(&item.block);
        }
    }
}

fn collect_signatures(body: &Body, out: &mut Vec<Signature>) {
    for item in &body.items {
        match &item.block.kind {
            Kind::Function(f) => collect_signatures(&f.body, out),
            Kind::If(i) => {
                for arm in &i.arms {
                    collect_signatures(&arm.body, out);
                }
                if let Some(otherwise) = &i.otherwise {
                    collect_signatures(otherwise, out);
                }
            }
            Kind::Loop(l) => collect_signatures(&l.body, out),
            Kind::Call(call) => note_signature(call, out),
            _ => {}
        }
    }
}

/// Collect the text of every code block, in file order.
fn collect_code<'a>(body: &'a Body, out: &mut Vec<&'a str>) {
    for item in &body.items {
        match &item.block.kind {
            Kind::Code(text) => out.push(text),
            Kind::Function(f) => collect_code(&f.body, out),
            Kind::If(i) => {
                for arm in &i.arms {
                    collect_code(&arm.body, out);
                }
                if let Some(otherwise) = &i.otherwise {
                    collect_code(otherwise, out);
                }
            }
            Kind::Loop(l) => collect_code(&l.body, out),
            _ => {}
        }
    }
}

fn note_signature(call: &Call, out: &mut Vec<Signature>) {
    let mut keys: Vec<String> = Vec::new();
    if let Args::Table(fields) = &call.args {
        for field in fields {
            if let Some(key) = &field.key {
                keys.push(key.clone());
            }
            note_value_signature(&field.value, out);
        }
    } else if let Args::Positional(args) = &call.args {
        for arg in args {
            note_value_signature(arg, out);
        }
    }
    match out.iter_mut().find(|s| s.name == call.target) {
        Some(found) => found.count += 1,
        None => out.push(Signature {
            name: call.target.clone(),
            keys,
            count: 1,
        }),
    }
}

fn note_value_signature(value: &Expr, out: &mut Vec<Signature>) {
    match value {
        Expr::Call(call) => note_signature(call, out),
        Expr::List(fields) => {
            for field in fields {
                note_value_signature(&field.value, out);
            }
        }
        Expr::Raw(_) => {}
    }
}

/// One nesting step of the file: a tab when its lines indent with tabs, four spaces otherwise.
fn detect_unit(src: &str) -> String {
    let mut tabs = 0usize;
    let mut spaces = 0usize;
    for line in src.lines() {
        if line.starts_with('\t') {
            tabs += 1;
        } else if line.starts_with("    ") {
            spaces += 1;
        }
    }
    if tabs > spaces {
        "\t".to_string()
    } else {
        "    ".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_tree_prints_nothing() {
        let tree = Tree::parse("");
        assert_eq!(tree.print(), "");
        assert_eq!(tree.census().blocks(), 0);
        assert!(tree.census().is_all_blocks());
    }

    #[test]
    fn a_parsed_block_keeps_its_text() {
        let block = Block::parsed(Kind::Code("x = 1".to_string()), "x  =  1".to_string());
        assert_eq!(block.raw(), Some("x  =  1"));
        let mut out = String::new();
        block.write(&mut out, "", "    ");
        assert_eq!(out, "x  =  1");
        let mut block = block;
        block.forget_raw();
        assert!(block.raw().is_none());
    }

    #[test]
    fn a_new_call_prints_from_its_fields() {
        let call = Call {
            target: "QuestState".to_string(),
            args: Args::Table(vec![
                Field {
                    key: Some("QuestId".to_string()),
                    value: Expr::Raw("90".to_string()),
                },
                Field {
                    key: Some("State".to_string()),
                    value: Expr::Raw("StateActive".to_string()),
                },
            ]),
        };
        let mut out = String::new();
        call.write(&mut out, "\t", "\t", false);
        assert_eq!(out, "QuestState{QuestId = 90, State = StateActive}");
        // A call too long for one line gets one field per line.
        let long = Call {
            target: "CastSpell".to_string(),
            args: Args::Table(
                (0..6)
                    .map(|n| Field {
                        key: Some(format!("Field{n}")),
                        value: Expr::Raw("123456789".to_string()),
                    })
                    .collect(),
            ),
        };
        let mut out = String::new();
        long.write(&mut out, "\t", "\t", false);
        assert!(
            out.starts_with("CastSpell{\n\t\tField0 = 123456789,\n"),
            "{out}"
        );
        assert!(out.ends_with("\n\t}"), "{out}");
        assert_eq!(
            call.inline_text(),
            "QuestState{QuestId = 90, State = StateActive}"
        );
    }

    #[test]
    fn an_empty_call_prints_with_empty_brackets() {
        let mut out = String::new();
        Call::empty("Stop").write(&mut out, "", "    ", false);
        assert_eq!(out, "Stop()");
    }

    #[test]
    fn a_function_without_fields_lays_its_body_out() {
        let tree = Tree {
            body: Body {
                items: vec![Item::new(
                    String::new(),
                    Block::new(Kind::Function(Function {
                        header: "function f(a)".to_string(),
                        body: Body {
                            items: vec![Item::new(
                                "\n    ".to_string(),
                                Block::new(Kind::Call(Call::empty("Stop"))),
                            )],
                            tail: "\n".to_string(),
                        },
                    })),
                )],
                tail: String::new(),
            },
            unit: "    ".to_string(),
        };
        assert_eq!(tree.print(), "function f(a)\n    Stop()\nend");
    }

    #[test]
    fn the_unit_follows_the_file() {
        assert_eq!(detect_unit("\tx\n\ty\n"), "\t");
        assert_eq!(detect_unit("    x\n"), "    ");
        assert_eq!(detect_unit(""), "    ");
    }

    #[test]
    fn indent_reads_the_last_line_of_a_lead() {
        let item = Item::new("\n\n\t\t".to_string(), Block::code("x".to_string()));
        assert_eq!(item.indent(), "\t\t");
        let plain = Item::new("  ".to_string(), Block::code("x".to_string()));
        assert_eq!(plain.indent(), "  ");
    }

    #[test]
    fn reindent_keeps_the_leads_lines() {
        let mut item = Item::new("\n\n\t\t".to_string(), Block::code("x".to_string()));
        item.reindent("    ");
        assert_eq!(item.lead, "\n\n    ");
    }
}
