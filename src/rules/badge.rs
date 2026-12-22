//! The marks the rules file puts on the Dock icon and the sidebar folders.
//! Two actions ask for one — `dot` draws a colored dot as soon as one
//! message matches, `count` draws the number of matching messages — and
//! both are written in the rules file, alongside `tag`/`file`.
//!
//! Unlike everything else that file does, badge rules are answered over the
//! whole corpus rather than per classified message: the icon and the folder
//! tree report mail the window is not showing. What they never report is
//! mail in a folder the rules stay out of: trash, and the folders
//! `hidden_folders` and `ignored_folders` name. The rules leave that mail
//! where it sits, so a mark counting it would number messages no rules
//! folder holds. That is also why they are
//! not display-rules actions — the display rules only ever see the rows the
//! window has loaded. Their queries usually want an `is:unread`-style
//! narrowing of their own.
//!
//! Both actions take the same optional icon modifiers,
//! `<color> <corner> <size> border <color>` in any order, and `count`
//! takes two more for the sidebar: `color <color>` and
//! `background <color>`. The icon marks are
//! drawn by us onto
//! the icon rather than handed to the system badge, which only takes text
//! and only ever appears red in the top-right. Every matching rule
//! contributes its own mark; marks line up in a row from their corner,
//! [`MARKS_PER_CORNER`] of them at most.

use std::collections::HashSet;
use std::error::Error;

use crate::rules::rules_engine::eval::CompiledPred;
use crate::rules::rules_engine::{
    contains_thread_scope, fact_needs, reads_state, Action, Lists, Pred, Rule, RuleSet,
};
pub use crate::rules::rules_engine::marks::{Corner, CountPaint, CountStyle, MarkSize, MarkStyle};
use crate::store::EmailStore;

/// One mark on the icon: a plain dot, or a dot carrying a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub style: MarkStyle,
    /// `Some` for a `count` mark; `None` for a plain `dot`.
    pub count: Option<u64>,
}

/// How many marks one corner shows; further matches in that corner are
/// dropped rather than crowding the icon.
pub const MARKS_PER_CORNER: usize = 3;

/// Beyond this a count reads `999+`; matching stops there too, so a rule
/// covering the whole corpus stays cheap.
const COUNT_LIMIT: u64 = 999;

impl Mark {
    /// The number this mark draws, `999+` past the limit; `None` for a dot.
    pub fn label(&self) -> Option<String> {
        match self.count? {
            n if n > COUNT_LIMIT => Some(format!("{COUNT_LIMIT}+")),
            n => Some(n.to_string()),
        }
    }
}

/// What the badge rules say the Dock icon should show, in rule order and
/// already capped per corner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Badge {
    pub marks: Vec<Mark>,
}

/// One rule that marks the icon: which messages, and what they draw.
#[derive(Debug, Clone, PartialEq)]
pub struct BadgeRule {
    pub pred: Pred,
    /// The dot this rule draws while it matches, if it asked for one.
    pub dot: Option<MarkStyle>,
    /// The counter this rule adds its matches to, if it asked for one, and
    /// the surfaces that counter shows on.
    pub count: Option<CountStyle>,
}

impl BadgeRule {
    /// Whether this rule's matches are counted beside the sidebar folders.
    pub fn counts_on_folders(&self) -> bool {
        self.count.as_ref().is_some_and(|count| count.folder)
    }

    /// The one folder this rule counts on, when it named one; `None` counts
    /// each match beside the folders holding it.
    fn count_path(&self) -> Option<&str> {
        self.count.as_ref()?.path.as_deref()
    }

    /// How the sidebar draws the number this rule feeds.
    fn count_paint(&self) -> CountPaint {
        self.count.as_ref().map(|count| count.paint).unwrap_or_default()
    }

    /// What decides which sidebar counter this rule feeds: where the number
    /// goes, and how it is drawn.
    fn folder_slot(&self) -> (Option<&str>, CountPaint) {
        (self.count_path(), self.count_paint())
    }
}

/// Every badge rule in effect, with the named lists their queries resolve
/// against.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BadgeRules {
    rules: Vec<BadgeRule>,
    lists: Lists,
}

impl BadgeRules {
    /// The `dot`/`count` rules of a parsed rules file.
    pub fn from_rule_set(ruleset: &RuleSet) -> BadgeRules {
        let rules = ruleset
            .rules
            .iter()
            .filter_map(|rule| {
                let dot = rule.actions.iter().find_map(|action| match action {
                    Action::Dot(style) => Some(*style),
                    _ => None,
                });
                let count = rule.actions.iter().find_map(|action| match action {
                    Action::Count(style) => Some(style.clone()),
                    _ => None,
                });
                (dot.is_some() || count.is_some())
                    .then(|| BadgeRule { pred: rule.pred.clone(), dot, count })
            })
            .collect();
        BadgeRules { rules, lists: ruleset.lists.clone() }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Runs every badge rule against the whole corpus, aside from the
    /// folders the rules stay out of. A `dot` rule stops at its first
    /// match; a `count` rule stops at `COUNT_LIMIT + 1`. Count
    /// rules asking for the same mark share one counter, each message
    /// counted once, so two rules can feed one number — or two numbers, by
    /// asking for different corners.
    pub fn evaluate(&self, store: &EmailStore, now: i64) -> Result<Badge, Box<dyn Error>> {
        if self.rules.is_empty() {
            return Ok(Badge::default());
        }
        // Slots in rule order: dots as they match, one counter per distinct
        // count style.
        let mut dots: Vec<MarkStyle> = Vec::new();
        let mut counters: Vec<(MarkStyle, HashSet<i64>)> = Vec::new();
        let mut order: Vec<(MarkStyle, bool)> = Vec::new();
        for rule in &self.rules {
            let counts_here = rule.count.as_ref().is_some_and(|count| count.icon);
            if rule.dot.is_none() && !counts_here {
                // A `count folder` rule marks the sidebar, not the icon.
                continue;
            }
            let limit = if counts_here { COUNT_LIMIT as u32 + 1 } else { 1 };
            let rows =
                crate::rules::query::run_pred_over_ruled_mail(store, &rule.pred, &self.lists, limit, now)?;
            if let Some(style) = rule.dot
                && !rows.is_empty()
                // Two rules asking for the same dot draw one: the icon says
                // "this is happening", not how many rules noticed.
                && !dots.contains(&style)
            {
                dots.push(style);
                order.push((style, false));
            }
            if let Some(style) =
                rule.count.as_ref().filter(|count| count.icon).map(|count| count.style)
            {
                match counters.iter_mut().find(|(other, _)| *other == style) {
                    Some((_, ids)) => ids.extend(rows.iter().map(|row| row.id)),
                    None => {
                        counters.push((style, rows.iter().map(|row| row.id).collect()));
                        order.push((style, true));
                    }
                }
            }
        }

        let mut marks = Vec::new();
        for (style, is_count) in order {
            let mark = if is_count {
                let count = counters
                    .iter()
                    .find(|(other, _)| *other == style)
                    .map_or(0, |(_, ids)| ids.len() as u64);
                // A counter nothing matched says nothing; leave the corner
                // to the marks that do.
                if count == 0 {
                    continue;
                }
                Mark { style, count: Some(count) }
            } else {
                Mark { style, count: None }
            };
            if marks.iter().filter(|other: &&Mark| other.style.corner == style.corner).count()
                < MARKS_PER_CORNER
            {
                marks.push(mark);
            }
        }
        Ok(Badge { marks })
    }

    /// The sidebar counters the rules ask for, in the order the rules name
    /// them. Two rules that send their number to the same place and draw it
    /// the same way feed one counter; a rule differing in either stands
    /// beside them. Every folder lists its numbers in this order, so a
    /// counter keeps the same place in the row from one folder to the next.
    fn folder_slots(&self) -> Vec<(Option<&str>, CountPaint)> {
        let mut slots: Vec<(Option<&str>, CountPaint)> = Vec::new();
        for rule in self.rules.iter().filter(|rule| rule.counts_on_folders()) {
            let slot = rule.folder_slot();
            if !slots.contains(&slot) {
                slots.push(slot);
            }
        }
        slots
    }

    /// What the folder-scoped `count` rules put on the sidebar: for each
    /// counter, how many of its matches each account holds and how many
    /// each folder path counting them holds. Rules feeding one counter
    /// count each message once, so two rules covering the same mail do not
    /// double it; a rule that named a folder counts there instead, in the
    /// account the message belongs to, and the account row leaves that
    /// number where the rule put it.
    ///
    /// A folder a rule named is that counter's own row: the counters that
    /// name no folder stay off it, so the number a rule sent there is the
    /// number beside it rather than one of two.
    ///
    /// [`FolderCounts::paints`] is empty when no rule counts on the
    /// folders, which is exactly how the sidebar ends up with no numbers at
    /// all.
    pub fn folder_counts(
        &self,
        store: &EmailStore,
        now: i64,
    ) -> Result<FolderCounts, Box<dyn Error>> {
        let slots = self.folder_slots();
        let mut groups: Vec<HashSet<i64>> = vec![HashSet::new(); slots.len()];
        for rule in self.rules.iter().filter(|rule| rule.counts_on_folders()) {
            let rows = crate::rules::query::run_pred_over_ruled_mail(
                store,
                &rule.pred,
                &self.lists,
                FOLDER_COUNT_LIMIT,
                now,
            )?;
            groups[slot_of(&slots, rule)].extend(rows.iter().map(|row| row.id));
        }
        tally(store, &slots, &groups)
    }

    /// [`Self::folder_counts`] over `ids` alone: what those messages add to
    /// the sidebar. Taken before and after a write to them, the difference
    /// is how far the write moved every counter, and the tree moves by that
    /// instead of being counted again.
    ///
    /// `None` when a counting rule reads `thread:` — a message's thread mates
    /// decide whether it counts, so the change is not confined to `ids`.
    pub fn folder_counts_among(
        &self,
        store: &EmailStore,
        now: i64,
        ids: &[i64],
    ) -> Result<Option<FolderCounts>, Box<dyn Error>> {
        let counting: Vec<&BadgeRule> =
            self.rules.iter().filter(|rule| rule.counts_on_folders()).collect();
        if counting.iter().any(|rule| contains_thread_scope(&rule.pred)) {
            return Ok(None);
        }
        let slots = self.folder_slots();
        let mut groups: Vec<HashSet<i64>> = vec![HashSet::new(); slots.len()];
        if !counting.is_empty() && !ids.is_empty() {
            let ruleset = RuleSet {
                rules: counting
                    .iter()
                    .map(|rule| Rule {
                        id: 0,
                        text: String::new(),
                        pred: rule.pred.clone(),
                        actions: Vec::new(),
                        priority: 0,
                    })
                    .collect(),
                lists: self.lists.clone(),
            };
            let mut facts = store.load_facts_for_ids(&fact_needs(&ruleset), ids)?;
            // `in:` and `tag:` read placements and tags, as the counting
            // query does; the fact loader leaves both empty.
            if counting.iter().any(|rule| reads_state(&rule.pred)) {
                let mut states = store.load_row_states(ids)?;
                for (id, facts) in &mut facts {
                    if let Some((tags, folders)) = states.remove(id) {
                        facts.tags = tags;
                        facts.folders = folders;
                    }
                }
            }
            let unruled = store.unruled_folders()?;
            let compiled: Vec<(usize, CompiledPred)> = counting
                .iter()
                .map(|rule| (slot_of(&slots, rule), CompiledPred::compile(&rule.pred, &self.lists)))
                .collect();
            for (id, facts) in &facts {
                if unruled.holds(&facts.account, &facts.server_folder) {
                    continue;
                }
                for (slot, pred) in &compiled {
                    if pred.matches(facts, now).is_some() {
                        groups[*slot].insert(*id);
                    }
                }
            }
        }
        tally(store, &slots, &groups).map(Some)
    }

    /// Whether a read/unread mark provably moves the folder counters, so the
    /// tree can follow the mark instead of waiting for the recount behind
    /// it. True only when every rule feeding those counters counts unread
    /// mail where it sits and nothing else; a counter that ignores read
    /// state, or that lands on a folder of the rule's choosing, would be
    /// shifted to a number it never had.
    pub fn folder_counts_follow_unread(&self) -> bool {
        let mut counting = self.rules.iter().filter(|rule| rule.counts_on_folders()).peekable();
        counting.peek().is_some()
            // With two counters side by side a mark moves one of them, and
            // which one is a question only the rules can answer. The
            // recount answers it instead.
            && self.folder_slots().len() == 1
            // A rule counting on a folder it named puts its number
            // somewhere the marked message does not live, so the shift has
            // no folder to follow.
            && counting.all(|rule| rule.count_path().is_none() && counts_unread(&rule.pred))
    }
}

/// Whether every message this predicate matches is unread — an `and` needs
/// one conjunct to say so, an `or` needs all its branches to. Anything the
/// walk cannot see through (`not`, `thread:`) answers no, so the caller
/// falls back to recounting.
fn counts_unread(pred: &Pred) -> bool {
    match pred {
        Pred::And(parts) => parts.iter().any(counts_unread),
        Pred::Or(parts) => !parts.is_empty() && parts.iter().all(counts_unread),
        Pred::Is(crate::rules::rules_engine::FlagPred::Unread) => true,
        _ => false,
    }
}

/// The sidebar counters attribute at most this many messages per rule,
/// newest first. A rule matching more than this undercounts rather than
/// making every sidebar refresh read the whole store.
const FOLDER_COUNT_LIMIT: u32 = 10_000;

/// The counter a counting rule feeds.
fn slot_of(slots: &[(Option<&str>, CountPaint)], rule: &BadgeRule) -> usize {
    slots
        .iter()
        .position(|other| *other == rule.folder_slot())
        .expect("every counting rule has a slot")
}

/// Turns each counter's matching messages into the numbers per account and
/// per folder.
fn tally(
    store: &EmailStore,
    slots: &[(Option<&str>, CountPaint)],
    groups: &[HashSet<i64>],
) -> Result<FolderCounts, Box<dyn Error>> {
    // The folders some rule sent a number to. Those rows carry that
    // number alone.
    let named: HashSet<&str> = slots.iter().filter_map(|(path, _)| *path).collect();
    let width = slots.len();
    let mut counts = FolderCounts {
        paints: slots.iter().map(|(_, paint)| *paint).collect(),
        ..Default::default()
    };
    for (slot, ((target, _), ids)) in slots.iter().zip(groups).enumerate() {
        if ids.is_empty() {
            continue;
        }
        let ids: Vec<i64> = ids.iter().copied().collect();
        for site in store.count_sites(&ids)? {
            match target {
                None => {
                    // The account row sums the mail counted where it sits,
                    // each message once however many folders hold it.
                    bump(&mut counts.accounts, site.account.clone(), slot, width);
                    for path in site.paths {
                        if named.contains(path.as_str()) {
                            continue;
                        }
                        bump(&mut counts.folders, (site.account.clone(), path), slot, width);
                    }
                }
                // A number the rule sent to one folder belongs to that
                // folder alone: the account above it is not a total of the
                // counters below.
                Some(path) => {
                    bump(&mut counts.folders, (site.account, (*path).to_string()), slot, width);
                }
            }
        }
    }
    Ok(counts)
}

/// How far a write moved the sidebar counters: one signed entry per counter
/// for every account and folder whose numbers changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CountDelta {
    pub accounts: std::collections::HashMap<String, Vec<i64>>,
    pub folders: std::collections::HashMap<(String, String), Vec<i64>>,
}

impl CountDelta {
    /// `after` less `before`, both from [`BadgeRules::folder_counts_among`]
    /// over the same messages. Places that did not move are left out.
    pub fn between(before: &FolderCounts, after: &FolderCounts) -> CountDelta {
        fn diff<K: Clone + Eq + std::hash::Hash>(
            before: &std::collections::HashMap<K, Vec<u64>>,
            after: &std::collections::HashMap<K, Vec<u64>>,
            width: usize,
        ) -> std::collections::HashMap<K, Vec<i64>> {
            let zero = vec![0; width];
            before
                .keys()
                .chain(after.keys())
                .filter_map(|key| {
                    let old = before.get(key).unwrap_or(&zero);
                    let new = after.get(key).unwrap_or(&zero);
                    let moved: Vec<i64> =
                        old.iter().zip(new).map(|(old, new)| *new as i64 - *old as i64).collect();
                    moved.iter().any(|step| *step != 0).then(|| (key.clone(), moved))
                })
                .collect()
        }
        let width = after.paints.len().max(before.paints.len());
        CountDelta {
            accounts: diff(&before.accounts, &after.accounts, width),
            folders: diff(&before.folders, &after.folders, width),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.folders.is_empty()
    }
}

/// Adds one to a place's number for one counter, starting the place off at
/// a row of zeros the first time it is counted.
fn bump<K: std::hash::Hash + Eq>(
    places: &mut std::collections::HashMap<K, Vec<u64>>,
    place: K,
    slot: usize,
    width: usize,
) {
    places.entry(place).or_insert_with(|| vec![0; width])[slot] += 1;
}

/// What the folder-scoped `count` rules say the sidebar should show. Every
/// number list is one entry per counter, in [`FolderCounts::paints`] order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderCounts {
    /// How each counter is drawn, in the order the sidebar lines them up.
    pub paints: Vec<CountPaint>,
    /// Matching messages per account.
    pub accounts: std::collections::HashMap<String, Vec<u64>>,
    /// Matching messages per account and folder path.
    pub folders: std::collections::HashMap<(String, String), Vec<u64>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::parse_color;

    #[test]
    fn a_count_reads_as_a_number_and_caps_at_the_limit() {
        assert_eq!(Mark { style: MarkStyle::default(), count: None }.label(), None);
        let labelled = |n| Mark { style: MarkStyle::default(), count: Some(n) }.label();
        assert_eq!(labelled(3).as_deref(), Some("3"));
        assert_eq!(labelled(999).as_deref(), Some("999"));
        assert_eq!(labelled(1000).as_deref(), Some("999+"));
    }

    #[test]
    fn modifiers_are_order_free_and_each_is_optional() {
        assert_eq!(MarkStyle::from_modifiers([]).unwrap(), MarkStyle::default());
        assert_eq!(
            MarkStyle::from_modifiers(["blue", "topleft", "small"]).unwrap(),
            MarkStyle::from_modifiers(["small", "blue", "topleft"]).unwrap(),
        );
        let style = MarkStyle::from_modifiers(["#ff0000", "bottomleft", "large"]).unwrap();
        assert_eq!(style.color, (0xff, 0x00, 0x00));
        assert_eq!(style.corner, Corner::BottomLeft);
        assert_eq!(style.size, MarkSize::Large);
        // A repeat replaces, so a later modifier is the one that shows.
        assert_eq!(
            MarkStyle::from_modifiers(["red", "green"]).unwrap().color,
            (0x98, 0xc3, 0x79)
        );

        let error = MarkStyle::from_modifiers(["sideways"]).expect_err("not a modifier");
        assert!(error.contains("unknown modifier `sideways`"), "{error}");
    }

    #[test]
    fn a_mark_is_drawn_bare_until_a_rule_asks_for_a_border() {
        assert_eq!(MarkStyle::default().border, None);
        assert_eq!(MarkStyle::from_modifiers(["red"]).unwrap().border, None);

        let orange = parse_color("orange").expect("palette color");
        let style = MarkStyle::from_modifiers(["red", "border", "orange"]).unwrap();
        assert_eq!(style.border, Some(orange));
        assert_eq!(style.color, parse_color("red").expect("palette color"));
        // The pair travels with the rest of the modifiers, in any order.
        assert_eq!(
            MarkStyle::from_modifiers(["border", "orange", "small", "red"]).unwrap(),
            MarkStyle::from_modifiers(["small", "red", "border", "orange"]).unwrap(),
        );
        // A later `border` replaces the earlier one, like every other
        // modifier.
        assert_eq!(
            MarkStyle::from_modifiers(["border", "red", "border", "orange"])
                .unwrap()
                .border,
            Some(orange),
        );

        let error = MarkStyle::from_modifiers(["border"]).expect_err("no color");
        assert!(error.contains("missing a color"), "{error}");
        let error =
            MarkStyle::from_modifiers(["border", "sideways"]).expect_err("not a color");
        assert!(error.contains("`sideways`"), "{error}");
    }

    #[test]
    fn a_border_reaches_a_mark_written_in_a_rules_file() {
        let ruleset =
            crate::rules::rules_engine::parse::parse_rules_str("from:boss -> dot red border orange\n")
                .expect("rules parse");
        let badge = BadgeRules::from_rule_set(&ruleset);
        assert_eq!(
            badge.rules[0].dot,
            Some(MarkStyle::from_modifiers(["red", "border", "orange"]).unwrap()),
        );
    }

    #[test]
    fn only_dot_and_count_rules_are_taken_from_a_ruleset() {
        let ruleset = crate::rules::rules_engine::parse::parse_rules_str(
            "from:boss -> dot\n\
             is:unread -> count blue bottomleft, tag unread\n\
             nintendo -> tag store\n",
        )
        .expect("rules parse");
        let badge = BadgeRules::from_rule_set(&ruleset);
        assert_eq!(badge.rules.len(), 2);
        assert_eq!(badge.rules[0].dot, Some(MarkStyle::default()));
        assert!(badge.rules[0].count.is_none());
        assert_eq!(
            badge.rules[1].count,
            Some(CountStyle::from_modifiers(["blue", "bottomleft"]).unwrap())
        );
        assert!(badge.rules[1].dot.is_none());
        assert!(BadgeRules::default().is_empty());
    }

    #[test]
    fn a_count_marks_both_surfaces_until_one_is_named() {
        let both = CountStyle::from_modifiers([]).unwrap();
        assert!(both.icon && both.folder);
        assert_eq!(both, CountStyle::default());

        let icon = CountStyle::from_modifiers(["icon", "blue", "topleft"]).unwrap();
        assert!(icon.icon && !icon.folder);
        // The style words still reach the mark past the surface word.
        assert_eq!(icon.style, MarkStyle::from_modifiers(["blue", "topleft"]).unwrap());

        // A border is a mark modifier too, and rides past the surface word.
        let bordered = CountStyle::from_modifiers(["icon", "border", "orange"]).unwrap();
        assert_eq!(bordered.style.border, Some(parse_color("orange").unwrap()));

        let folder = CountStyle::from_modifiers(["folder"]).unwrap();
        assert!(folder.folder && !folder.icon);

        // Naming both is the default said out loud.
        let named = CountStyle::from_modifiers(["folder", "icon"]).unwrap();
        assert!(named.icon && named.folder);
    }

    #[test]
    fn a_count_can_name_the_folder_its_number_lands_on() {
        let named = CountStyle::from_modifiers(["folder:Saved/CI", "blue"]).unwrap();
        assert_eq!(named.path.as_deref(), Some("Saved/CI"));
        assert!(named.folder && !named.icon);
        // The path is the only new word; the rest still style the mark.
        assert_eq!(named.style, MarkStyle::from_modifiers(["blue"]).unwrap());
        // The surface word is read whatever its case, the path as written.
        assert_eq!(
            CountStyle::from_modifiers(["Folder:Saved"]).unwrap().path.as_deref(),
            Some("Saved"),
        );
        // Naming no path counts beside the folders holding the messages.
        assert_eq!(CountStyle::from_modifiers(["folder"]).unwrap().path, None);

        let error = CountStyle::from_modifiers(["folder:"]).expect_err("no path");
        assert!(error.contains("missing a folder path"), "{error}");
        let error = CountStyle::from_modifiers(["icon:Saved"]).expect_err("not a surface");
        assert!(error.contains("unknown modifier `icon:Saved`"), "{error}");
    }

    #[test]
    fn a_count_takes_a_color_and_a_ground_for_its_number() {
        let plain = CountStyle::from_modifiers(["folder"]).unwrap();
        assert_eq!(plain.paint, CountPaint::default());

        let red = parse_color("red").expect("palette color");
        let painted =
            CountStyle::from_modifiers(["folder", "color", "red", "background", "#202020"])
                .unwrap();
        assert_eq!(painted.paint.color, Some(red));
        assert_eq!(painted.paint.background, Some((0x20, 0x20, 0x20)));
        // `bg` is the same word said shorter, and the pair travels in any
        // order among the modifiers styling the icon mark.
        assert_eq!(
            CountStyle::from_modifiers(["bg", "#202020", "blue", "color", "red", "folder"])
                .unwrap(),
            CountStyle::from_modifiers(["folder", "color", "red", "background", "#202020", "blue"])
                .unwrap(),
        );
        // The mark modifiers still reach the icon past the new pair.
        assert_eq!(painted.style, MarkStyle::default());

        let error = CountStyle::from_modifiers(["color"]).expect_err("no color");
        assert!(error.contains("`color` is missing a color"), "{error}");
        let error =
            CountStyle::from_modifiers(["background", "sideways"]).expect_err("not a color");
        assert!(error.contains("`background` expected a color"), "{error}");
    }

    #[test]
    fn a_count_still_reads_the_older_name_for_its_color() {
        assert_eq!(
            CountStyle::from_modifiers(["folder", "text", "red"]).unwrap(),
            CountStyle::from_modifiers(["folder", "color", "red"]).unwrap(),
        );
        let error = CountStyle::from_modifiers(["text"]).expect_err("no color");
        assert!(error.contains("`text` is missing a color"), "{error}");
    }

    #[test]
    fn counters_are_told_apart_by_where_they_land_and_how_they_are_drawn() {
        let rules = |text: &str| {
            BadgeRules::from_rule_set(
                &crate::rules::rules_engine::parse::parse_rules_str(text).expect("rules parse"),
            )
        };
        let slots = |text: &str| rules(text).folder_slots().len();
        // One place, one look: the two rules feed the same number.
        assert_eq!(
            slots("from:boss -> count folder color red\ntag:ci -> count folder color red\n"),
            1,
        );
        // Naming a folder splits a counter the same way a color does.
        assert_eq!(slots("from:boss -> count folder\ntag:ci -> count folder:Saved\n"), 2);
        // The icon's own modifiers say nothing about the sidebar's number,
        // so they do not split the counter either.
        assert_eq!(slots("from:boss -> count folder blue\ntag:ci -> count folder red\n"), 1);

        // A different color is a different number, and the rules order them.
        let painted =
            rules("from:boss -> count folder color red\ntag:ci -> count folder color blue\n");
        assert_eq!(
            painted.folder_slots().iter().map(|(_, paint)| paint.color).collect::<Vec<_>>(),
            vec![parse_color("red").ok(), parse_color("blue").ok()],
        );
    }

    #[test]
    fn only_unread_counters_follow_a_mark() {
        let rules = |text: &str| {
            BadgeRules::from_rule_set(
                &crate::rules::rules_engine::parse::parse_rules_str(text).expect("rules parse"),
            )
        };
        // Nothing counts on the folders, so nothing there can move.
        assert!(!rules("is:unread -> count icon\n").folder_counts_follow_unread());
        assert!(rules("in:INBOX and is:unread -> count\n").folder_counts_follow_unread());
        assert!(
            rules("in:INBOX is:unread -> count\ntag:ci is:unread -> count folder\n")
                .folder_counts_follow_unread()
        );
        // One counter that ignores read state stops the whole tree from
        // guessing; the recount answers instead.
        assert!(
            !rules("in:INBOX is:unread -> count\ntag:ci -> count folder\n")
                .folder_counts_follow_unread()
        );
        // A counter of the rule's own choosing sits where the marked
        // message does not, so the shift has nothing to follow.
        assert!(
            !rules("is:unread -> count folder:Saved\n").folder_counts_follow_unread()
        );
        // An `or` only counts unread mail when every branch does.
        assert!(
            rules("(in:INBOX is:unread) or (tag:ci is:unread) -> count\n")
                .folder_counts_follow_unread()
        );
        assert!(
            !rules("(in:INBOX is:unread) or tag:ci -> count\n").folder_counts_follow_unread()
        );
        // Two numbers beside a folder, and a mark moves one of them: which
        // one is a question only a recount answers.
        assert!(
            !rules(
                "in:INBOX is:unread -> count folder color red\n\
                 tag:ci is:unread -> count folder color blue\n"
            )
            .folder_counts_follow_unread()
        );
    }
}
