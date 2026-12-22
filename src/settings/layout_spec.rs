//! The layout expression `[ui] layout` is written in: which panes the
//! window holds, how they are stacked into columns and rows, and which of
//! them a pane opened over the mail gives way to.
//!
//! ```text
//! ( folders / tags ) | ( message_list / message ? dynamic )
//! ```
//!
//! `|` puts what is on either side of it in columns, `/` puts them in
//! rows, and parentheses group. `/` separates the outermost pieces, so
//! `a / b | c` is two rows, the second of them two columns; parentheses
//! are what turns that around. `?` names what replaces the pane in front
//! of it while that thing is open: `message ? dynamic` is the message
//! pane the editors, the composer and the links list open over. Several
//! may be named, and the last one that is open wins.
//!
//! The four panes are `folders`, `tags`, `message_list` and `message`.
//! What `?` takes is one of `config_editor`, `message_rule_editor`,
//! `display_rule_editor`, `message_source`, `new_message` and `links`, or
//! one of the two names that stand for a group of them: `config` for the
//! three editors of configuration files, and `dynamic` for everything in
//! the list.

use std::fmt;

/// One of the four things the window has to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pane {
    Folders,
    Tags,
    MessageList,
    Message,
}

impl Pane {
    pub const ALL: [Pane; 4] = [Pane::Folders, Pane::Tags, Pane::MessageList, Pane::Message];

    /// The name the layout expression calls it.
    pub fn name(self) -> &'static str {
        match self {
            Pane::Folders => "folders",
            Pane::Tags => "tags",
            Pane::MessageList => "message_list",
            Pane::Message => "message",
        }
    }

    /// How much width and height this pane asks for, used to divide a
    /// split nobody has dragged yet. The numbers are relative within one
    /// split and mean nothing on their own.
    fn weight(self) -> (f64, f64) {
        match self {
            Pane::Folders => (1.0, 3.0),
            Pane::Tags => (1.0, 2.0),
            Pane::MessageList => (3.0, 2.0),
            Pane::Message => (3.0, 3.0),
        }
    }
}

/// A view that opens over the mail: it takes a pane's place for as long
/// as it is open and gives it back when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dynamic {
    ConfigEditor,
    MessageRuleEditor,
    DisplayRuleEditor,
    /// One address list the rules name (`c a`).
    AddressListEditor,
    /// The open message as it was received, read-only (`m i`).
    MessageSource,
    /// A message being written, under `compose_mail = "pane"`.
    NewMessage,
    /// The open message's links, listed for the digit keys (`m l`).
    Links,
}

impl Dynamic {
    /// In the order a tie between two of them is broken. Only one is ever
    /// open at a time, so the order is a rule the window never reaches
    /// for.
    pub const ALL: [Dynamic; 7] = [
        Dynamic::ConfigEditor,
        Dynamic::MessageRuleEditor,
        Dynamic::DisplayRuleEditor,
        Dynamic::AddressListEditor,
        Dynamic::MessageSource,
        Dynamic::NewMessage,
        Dynamic::Links,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Dynamic::ConfigEditor => "config_editor",
            Dynamic::MessageRuleEditor => "message_rule_editor",
            Dynamic::DisplayRuleEditor => "display_rule_editor",
            Dynamic::AddressListEditor => "address_list_editor",
            Dynamic::MessageSource => "message_source",
            Dynamic::NewMessage => "new_message",
            Dynamic::Links => "links",
        }
    }

    /// Whether `config` stands for this one.
    fn is_config(self) -> bool {
        matches!(
            self,
            Dynamic::ConfigEditor
                | Dynamic::MessageRuleEditor
                | Dynamic::DisplayRuleEditor
                | Dynamic::AddressListEditor
        )
    }
}

/// What one `?` clause names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selector {
    One(Dynamic),
    /// The three editors of configuration files.
    Config,
    /// Every view that opens over the mail.
    Any,
}

impl Selector {
    fn matches(self, dynamic: Dynamic) -> bool {
        match self {
            Selector::One(one) => one == dynamic,
            Selector::Config => dynamic.is_config(),
            Selector::Any => true,
        }
    }

    /// How closely the clause names a view. A clause that names it by
    /// itself takes it from one that names the group it belongs to.
    fn specificity(self) -> u8 {
        match self {
            Selector::One(_) => 2,
            Selector::Config => 1,
            Selector::Any => 0,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Selector::One(one) => one.name(),
            Selector::Config => "config",
            Selector::Any => "dynamic",
        }
    }
}

/// Which way a split divides the room it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// `|`: the children are drawn side by side.
    Columns,
    /// `/`: the children are drawn one above the other.
    Rows,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Pane(Pane),
    Split { axis: Axis, children: Vec<usize> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    /// The `?` clauses written on it, in the order they were written.
    pub when: Vec<Selector>,
    /// The split this node hangs under, and which child of it this is.
    pub parent: Option<(usize, usize)>,
}

/// A parsed layout expression: a tree of splits with the four panes at its
/// leaves. Nodes are held in one list and refer to each other by index, so
/// a node is named by a number the window can copy around.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    nodes: Vec<Node>,
    root: usize,
}

/// The arrangement a window with nothing configured opens in: the sidebar
/// down the left, the message list over the message.
pub const DEFAULT: &str = "( folders / tags ) | ( message_list / message )";

impl Default for Layout {
    fn default() -> Self {
        Layout::parse(DEFAULT).expect("the default layout parses")
    }
}

impl Layout {
    /// Reads a layout expression. The error names what was wrong and what
    /// was being read at the time, so the settings editor can put it in
    /// front of the reader.
    pub fn parse(source: &str) -> Result<Layout, String> {
        let tokens = tokenize(source)?;
        let mut parser = Parser { tokens: &tokens, at: 0, nodes: Vec::new() };
        let root = parser.stack()?;
        if let Some(token) = parser.peek() {
            return Err(crate::labels::layout::left_over_at_end_layout(token.describe()));
        }
        let mut layout = Layout { nodes: parser.nodes, root };
        layout.link_parents();
        layout.check_panes()?;
        Ok(layout)
    }

    pub fn root(&self) -> usize {
        self.root
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: usize) -> &Node {
        &self.nodes[id]
    }

    /// Which node holds a pane, or `None` when the layout leaves it out.
    pub fn pane_node(&self, pane: Pane) -> Option<usize> {
        self.nodes
            .iter()
            .position(|node| matches!(node.kind, NodeKind::Pane(found) if found == pane))
    }

    /// The panes under `id`, itself included when it is one.
    pub fn panes_under(&self, id: usize) -> Vec<Pane> {
        let mut found = Vec::new();
        self.collect_panes(id, &mut found);
        found
    }

    fn collect_panes(&self, id: usize, found: &mut Vec<Pane>) {
        match &self.nodes[id].kind {
            NodeKind::Pane(pane) => found.push(*pane),
            NodeKind::Split { children, .. } => {
                for child in children {
                    self.collect_panes(*child, found);
                }
            }
        }
    }

    /// How much width and height the subtree at `id` asks for. A split
    /// adds up what its children want along its own axis and takes the
    /// largest of them across it.
    pub fn weight(&self, id: usize) -> (f64, f64) {
        match &self.nodes[id].kind {
            NodeKind::Pane(pane) => pane.weight(),
            NodeKind::Split { axis, children } => {
                let mut width = 0.0f64;
                let mut height = 0.0f64;
                for child in children {
                    let (w, h) = self.weight(*child);
                    match axis {
                        Axis::Columns => {
                            width += w;
                            height = height.max(h);
                        }
                        Axis::Rows => {
                            width = width.max(w);
                            height += h;
                        }
                    }
                }
                (width, height)
            }
        }
    }

    /// Which node each open view takes, worked out from the clauses the
    /// layout writes.
    ///
    /// A view goes to the node whose clause names it most closely; where
    /// two clauses name it equally the outer one, written first, keeps it.
    /// A view no clause names at all falls to the message pane, which is
    /// why a layout that says nothing about the editors still opens them.
    pub fn resolve(&self, open: &[Dynamic]) -> Resolved {
        let mut taken = vec![None; self.nodes.len()];
        // The clause index a node's view was claimed by, so a second view
        // reaching the same node can be judged against the first.
        let mut claim: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for dynamic in Dynamic::ALL {
            if !open.contains(&dynamic) {
                continue;
            }
            let host = self.host_of(dynamic);
            let Some((node, clause)) = host else { continue };
            match claim[node] {
                Some(held) if held >= clause => {}
                _ => {
                    claim[node] = Some(clause);
                    taken[node] = Some(dynamic);
                }
            }
        }
        Resolved { taken }
    }

    /// The node `dynamic` opens over and the clause that says so.
    fn host_of(&self, dynamic: Dynamic) -> Option<(usize, usize)> {
        let mut best: Option<(u8, usize, usize)> = None;
        for (id, node) in self.nodes.iter().enumerate() {
            for (clause, selector) in node.when.iter().enumerate() {
                if !selector.matches(dynamic) {
                    continue;
                }
                let rank = selector.specificity();
                let better = match best {
                    None => true,
                    Some((held, _, _)) => rank > held,
                };
                if better {
                    best = Some((rank, id, clause));
                }
            }
        }
        match best {
            Some((_, id, clause)) => Some((id, clause)),
            // Nothing named it, so the message pane takes it: the clause
            // the layout would have held had it been written out.
            None => self.pane_node(Pane::Message).map(|id| (id, 0)),
        }
    }

    fn link_parents(&mut self) {
        for id in 0..self.nodes.len() {
            let NodeKind::Split { children, .. } = &self.nodes[id].kind else { continue };
            for (index, child) in children.clone().into_iter().enumerate() {
                self.nodes[child].parent = Some((id, index));
            }
        }
    }

    /// A pane named twice would have two places to be drawn in; a layout
    /// that names none has nowhere to draw anything.
    fn check_panes(&self) -> Result<(), String> {
        let mut seen: Vec<Pane> = Vec::new();
        for node in &self.nodes {
            let NodeKind::Pane(pane) = node.kind else { continue };
            if seen.contains(&pane) {
                return Err(crate::labels::layout::placed_twice(pane.name()));
            }
            seen.push(pane);
        }
        if seen.is_empty() {
            return Err(crate::labels::layout::LAYOUT_PLACES_NO_PANES.to_string());
        }
        Ok(())
    }
}

impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_node(f, self.root, false)
    }
}

impl Layout {
    fn write_node(&self, f: &mut fmt::Formatter<'_>, id: usize, nested: bool) -> fmt::Result {
        let node = &self.nodes[id];
        let grouped = nested || !node.when.is_empty();
        match &node.kind {
            NodeKind::Pane(pane) => f.write_str(pane.name())?,
            NodeKind::Split { axis, children } => {
                let separator = match axis {
                    Axis::Columns => " | ",
                    Axis::Rows => " / ",
                };
                if grouped {
                    f.write_str("( ")?;
                }
                for (index, child) in children.iter().enumerate() {
                    if index > 0 {
                        f.write_str(separator)?;
                    }
                    self.write_node(f, *child, true)?;
                }
                if grouped {
                    f.write_str(" )")?;
                }
            }
        }
        for selector in &node.when {
            write!(f, " ? {}", selector.name())?;
        }
        Ok(())
    }
}

/// Which view has taken which node, for one moment of the window's life.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    taken: Vec<Option<Dynamic>>,
}

impl Resolved {
    /// The view drawn in `id`'s place, if one has taken it. Its children,
    /// if it has any, are not drawn at all.
    pub fn taken_by(&self, id: usize) -> Option<Dynamic> {
        self.taken.get(id).copied().flatten()
    }

    /// Where `dynamic` is drawn, if it is open.
    pub fn node_of(&self, dynamic: Dynamic) -> Option<usize> {
        self.taken.iter().position(|held| *held == Some(dynamic))
    }

    /// Whether anything at all is drawn over the mail.
    pub fn is_empty(&self) -> bool {
        self.taken.iter().all(Option::is_none)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Word,
    Column,
    Row,
    Open,
    Close,
    Question,
}

impl Token {
    fn describe(self) -> &'static str {
        match self {
            Token::Word => "a name",
            Token::Column => "`|`",
            Token::Row => "`/`",
            Token::Open => "`(`",
            Token::Close => "`)`",
            Token::Question => "`?`",
        }
    }
}

/// A token and, for a name, the text it was cut from.
#[derive(Debug, Clone, Copy)]
struct Lexed<'a> {
    token: Token,
    word: &'a str,
}

fn tokenize(source: &str) -> Result<Vec<Lexed<'_>>, String> {
    let mut tokens = Vec::new();
    let bytes = source.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at] as char;
        if c.is_whitespace() {
            at += 1;
            continue;
        }
        let single = match c {
            '|' => Some(Token::Column),
            '/' => Some(Token::Row),
            '(' => Some(Token::Open),
            ')' => Some(Token::Close),
            '?' => Some(Token::Question),
            _ => None,
        };
        if let Some(token) = single {
            tokens.push(Lexed { token, word: "" });
            at += 1;
            continue;
        }
        if !(c.is_ascii_alphabetic() || c == '_') {
            return Err(crate::labels::layout::no_meaning_layout(c));
        }
        let start = at;
        while at < bytes.len() && matches!(bytes[at] as char, c if c.is_ascii_alphanumeric() || c == '_')
        {
            at += 1;
        }
        tokens.push(Lexed { token: Token::Word, word: &source[start..at] });
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Lexed<'a>],
    at: usize,
    nodes: Vec<Node>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.at).map(|lexed| lexed.token)
    }

    /// The name the last `take` of a word stepped over.
    fn word(&self) -> &'a str {
        self.tokens[self.at - 1].word
    }

    fn take(&mut self, token: Token) -> bool {
        if self.peek() == Some(token) {
            self.at += 1;
            return true;
        }
        false
    }

    fn push(&mut self, kind: NodeKind) -> usize {
        self.nodes.push(Node { kind, when: Vec::new(), parent: None });
        self.nodes.len() - 1
    }

    /// Rows, the outermost thing an expression is made of.
    fn stack(&mut self) -> Result<usize, String> {
        let first = self.row()?;
        let mut children = vec![first];
        while self.take(Token::Row) {
            children.push(self.row()?);
        }
        Ok(self.joined(Axis::Rows, children))
    }

    fn row(&mut self) -> Result<usize, String> {
        let first = self.term()?;
        let mut children = vec![first];
        while self.take(Token::Column) {
            children.push(self.term()?);
        }
        Ok(self.joined(Axis::Columns, children))
    }

    /// One child needs no split around it, so `( folders )` is the folders
    /// pane and nothing else.
    fn joined(&mut self, axis: Axis, children: Vec<usize>) -> usize {
        match children.len() {
            1 => children[0],
            _ => self.push(NodeKind::Split { axis, children }),
        }
    }

    fn term(&mut self) -> Result<usize, String> {
        let id = self.atom()?;
        while self.take(Token::Question) {
            let selector = self.selector()?;
            self.nodes[id].when.push(selector);
        }
        Ok(id)
    }

    fn selector(&mut self) -> Result<Selector, String> {
        match self.peek() {
            Some(Token::Word) => {
                self.at += 1;
                let word = self.word();
                if word == "config" {
                    return Ok(Selector::Config);
                }
                if word == "dynamic" {
                    return Ok(Selector::Any);
                }
                Dynamic::ALL
                    .into_iter()
                    .find(|dynamic| dynamic.name() == word)
                    .map(Selector::One)
                    .ok_or_else(|| crate::labels::layout::not_something_pane_gives_way(word))
            }
            Some(token) => Err(crate::labels::layout::wants_name_follows(token.describe())),
            None => Err(crate::labels::layout::AT_END_LAYOUT_NAMES_NOTHING.to_string()),
        }
    }

    fn atom(&mut self) -> Result<usize, String> {
        match self.peek() {
            Some(Token::Open) => {
                self.at += 1;
                let inner = self.stack()?;
                if !self.take(Token::Close) {
                    return Err(crate::labels::layout::NEVER_CLOSED.to_string());
                }
                Ok(inner)
            }
            Some(Token::Word) => {
                self.at += 1;
                let word = self.word();
                let pane = Pane::ALL
                    .into_iter()
                    .find(|pane| pane.name() == word)
                    .ok_or_else(|| crate::labels::layout::not_pane(word))?;
                Ok(self.push(NodeKind::Pane(pane)))
            }
            Some(token) => Err(crate::labels::layout::pane_wanted_there(token.describe())),
            None => Err(crate::labels::layout::LAYOUT_ENDS_WHERE_PANE_WANTED.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Layout {
        Layout::parse(source).unwrap_or_else(|error| panic!("{source}: {error}"))
    }

    /// The rows an expression is cut into first: `/` separates the
    /// outermost pieces and `|` fills each one, so an expression with both
    /// and no parentheses is rows of columns.
    #[test]
    fn a_slash_separates_what_a_bar_fills() {
        let layout = parse("message_list / folders | tags | message");
        let NodeKind::Split { axis, children } = &layout.node(layout.root()).kind else {
            panic!("{layout}")
        };
        assert_eq!(*axis, Axis::Rows);
        assert_eq!(children.len(), 2);
        assert_eq!(layout.panes_under(children[0]), [Pane::MessageList]);
        let NodeKind::Split { axis, .. } = &layout.node(children[1]).kind else {
            panic!("{layout}")
        };
        assert_eq!(*axis, Axis::Columns);
        assert_eq!(
            layout.panes_under(children[1]),
            [Pane::Folders, Pane::Tags, Pane::Message]
        );
    }

    /// Parentheses turn that around: what they hold is one piece of the
    /// split around them, however it is written inside.
    #[test]
    fn parentheses_make_a_group_one_piece_of_what_encloses_it() {
        let layout = parse("( folders / tags ) | ( message_list / message )");
        let NodeKind::Split { axis, children } = &layout.node(layout.root()).kind else {
            panic!("{layout}")
        };
        assert_eq!(*axis, Axis::Columns);
        assert_eq!(layout.panes_under(children[0]), [Pane::Folders, Pane::Tags]);
        assert_eq!(layout.panes_under(children[1]), [Pane::MessageList, Pane::Message]);
    }

    /// A group of one is the thing it holds, with no split left over.
    #[test]
    fn parentheses_around_one_pane_leave_the_pane() {
        let layout = parse("( ( folders ) ) | message");
        assert_eq!(layout.panes_under(layout.root()).len(), 2);
        let folders = layout.pane_node(Pane::Folders).expect("folders is placed");
        assert!(matches!(layout.node(folders).kind, NodeKind::Pane(Pane::Folders)));
    }

    /// A pane the layout leaves out is not drawn, and a pane it names
    /// twice is refused: it would have two places to be drawn in.
    #[test]
    fn a_pane_may_be_left_out_but_not_placed_twice() {
        let layout = parse("folders | message");
        assert_eq!(layout.pane_node(Pane::Tags), None);
        assert!(Layout::parse("folders | folders").is_err());
        assert!(Layout::parse("( folders / tags ) | ( tags / message )").is_err());
    }

    #[test]
    fn what_a_layout_cannot_mean_is_reported_rather_than_guessed() {
        for source in [
            "",
            "folders |",
            "| folders",
            "( folders",
            "folders )",
            "sidebar",
            "folders ? nothing",
            "folders ?",
            "folders | tags ? ? links",
            "folders & tags",
        ] {
            assert!(Layout::parse(source).is_err(), "{source} should not parse");
        }
    }

    /// The `?` clause is what a pane gives way to. A view no clause names
    /// still opens: the message pane takes it, the way a layout that
    /// writes `message ? dynamic` says in so many words.
    #[test]
    fn a_view_nothing_names_opens_over_the_message_pane() {
        let layout = parse("( folders / tags ) | ( message_list / message )");
        let message = layout.pane_node(Pane::Message).expect("message is placed");
        for dynamic in Dynamic::ALL {
            let resolved = layout.resolve(&[dynamic]);
            assert_eq!(resolved.taken_by(message), Some(dynamic), "{}", dynamic.name());
            assert_eq!(resolved.node_of(dynamic), Some(message));
        }
        assert!(layout.resolve(&[]).is_empty());
    }

    /// A clause that names a view by itself takes it from one that names
    /// the group it belongs to, so the settings editor opens over the
    /// message list and everything else stays over the message.
    #[test]
    fn the_closer_name_takes_the_view() {
        let layout = parse("( folders / tags ) | ( message_list ? config / message ? dynamic )");
        let list = layout.pane_node(Pane::MessageList).expect("the list is placed");
        let message = layout.pane_node(Pane::Message).expect("message is placed");
        for editor in [
            Dynamic::ConfigEditor,
            Dynamic::MessageRuleEditor,
            Dynamic::DisplayRuleEditor,
            Dynamic::AddressListEditor,
        ] {
            assert_eq!(layout.resolve(&[editor]).node_of(editor), Some(list));
        }
        for other in [Dynamic::Links, Dynamic::NewMessage, Dynamic::MessageSource] {
            assert_eq!(layout.resolve(&[other]).node_of(other), Some(message));
        }
    }

    /// A clause on a group replaces the whole group: the column goes and
    /// what opened stands in its place, taking the room its panes had.
    #[test]
    fn a_clause_on_a_group_replaces_everything_under_it() {
        let layout = parse("message_list | message | ( folders | tags ) ? dynamic");
        let resolved = layout.resolve(&[Dynamic::Links]);
        let host = resolved.node_of(Dynamic::Links).expect("the links open somewhere");
        assert_eq!(layout.panes_under(host), [Pane::Folders, Pane::Tags]);
        // The message pane is left showing the message it was showing.
        let message = layout.pane_node(Pane::Message).expect("message is placed");
        assert_eq!(resolved.taken_by(message), None);
    }

    /// Where a pane names several views, the last one written that is open
    /// is the one drawn.
    #[test]
    fn the_last_open_name_on_a_pane_wins() {
        let layout = parse("message_list ? links ? new_message | message");
        let list = layout.pane_node(Pane::MessageList).expect("the list is placed");
        let both = layout.resolve(&[Dynamic::Links, Dynamic::NewMessage]);
        assert_eq!(both.taken_by(list), Some(Dynamic::NewMessage));
        assert_eq!(layout.resolve(&[Dynamic::Links]).taken_by(list), Some(Dynamic::Links));
    }

    /// A split divides in proportion to what its children ask for, so the
    /// arrangement the window opens in needs no fractions written down.
    #[test]
    fn a_split_weighs_what_its_children_ask_for() {
        let layout = Layout::default();
        let NodeKind::Split { children, .. } = &layout.node(layout.root()).kind else {
            panic!("{layout}")
        };
        let (sidebar, _) = layout.weight(children[0]);
        let (rest, _) = layout.weight(children[1]);
        // The sidebar is the narrow column of the two.
        assert!(sidebar < rest, "{sidebar} against {rest}");
        // Across its own axis a split takes the largest of its children:
        // the sidebar is as wide as the wider of Folders and Tags.
        let (folders, _) = layout.weight(layout.pane_node(Pane::Folders).expect("folders"));
        assert_eq!(sidebar, folders);
    }

    /// What is parsed can be written back out and read again as itself.
    #[test]
    fn a_layout_round_trips_through_its_own_syntax() {
        for source in [
            DEFAULT,
            "message_list / ( folders | tags | message )",
            "message_list | message | ( folders | tags ) ? dynamic",
            "( folders / tags ) | ( message_list ? config / message ? dynamic )",
            "folders",
        ] {
            let layout = parse(source);
            let written = layout.to_string();
            assert_eq!(parse(&written), layout, "{source} was written as {written}");
        }
    }
}
