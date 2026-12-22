//! Rule outcomes: declared and ranked folders, applied placements and tags,
//! the reclassify queue.

use super::*;

impl EmailStore {
    /// Records which folder paths the current ruleset names outright (see
    /// [`crate::rules::rules_engine::declared_folders`]). A declared folder is
    /// listed whether or not anything matches, so the folder list reads as
    /// the filing scheme the rules describe rather than as today's mail.
    ///
    /// The declaration is a property of the ruleset, so this replaces the
    /// previous set: a path that no longer appears in any `file` action
    /// reverts to an ordinary derived folder and the next
    /// [`Self::apply_outcomes`] drops it once it holds nothing. Call this
    /// before applying outcomes so both land in the same pass.
    pub fn declare_folders(&mut self, paths: &[String]) -> Result<(), Box<dyn Error>> {
        // Every rules run declares the same folders its ruleset names, and a
        // ruleset changes far less often than mail arrives. Reading the set
        // first turns the common case from a transaction that rewrites every
        // declared row into a single query that finds nothing to do.
        let declared: std::collections::BTreeSet<String> = {
            let mut stmt = self.conn.prepare("SELECT path FROM folders WHERE declared = 1")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let wanted: std::collections::BTreeSet<String> = paths.iter().cloned().collect();
        if declared == wanted {
            return Ok(());
        }
        let tx = self.write_transaction()?;
        tx.execute("UPDATE folders SET declared = 0 WHERE declared = 1", [])?;
        {
            let mut insert =
                tx.prepare_cached("INSERT OR IGNORE INTO folders (path) VALUES (?1)")?;
            let mut declare =
                tx.prepare_cached("UPDATE folders SET declared = 1 WHERE path = ?1")?;
            for path in paths {
                insert.execute(params![path])?;
                declare.execute(params![path])?;
            }
        }
        tx.commit()?;
        // A declared path is a folder row of its own, so a ranking that
        // names it has something new to rank.
        self.folder_epoch += 1;
        Ok(())
    }

    /// Ranks the derived folders the ruleset's `file ... sort/limit`
    /// actions name, and takes the ones past a `limit` out of the folder
    /// list. Ranking reads the whole corpus, so it belongs after the
    /// placements are written — a chunked or delta pass calls it once its
    /// outcomes are in, and reaches the same answer a single pass would.
    ///
    /// A limited-away folder keeps its placements: what a rule filed stays
    /// filed and still answers a search, it is the folder list the limit
    /// speaks about. So a folder returns to the list on its own as soon as
    /// the mail in it ranks high enough again.
    /// Returns whether the stored order or listing changed.
    pub fn rank_folders(&mut self, rankings: &[FolderRanking]) -> Result<bool, Box<dyn Error>> {
        // Reading every placement to rank a folder list that has not moved
        // is the whole cost of this on a pass that changed nothing about
        // the folders, which is most of them.
        let asked = (self.folder_epoch, rankings_signature(rankings));
        if self.ranked_for == Some(asked) {
            return Ok(false);
        }
        if rankings.is_empty() {
            // Nothing to rank: undo whatever an earlier ruleset ranked. The
            // common store has no such rows, and this finds that out
            // without opening a transaction.
            let ranked: i64 = self.conn.query_row(
                "SELECT (SELECT COUNT(*) FROM folder_ranks)
                      + (SELECT COUNT(*) FROM folders WHERE listed != 1)",
                [],
                |row| row.get(0),
            )?;
            if ranked > 0 {
                let tx = self.write_transaction()?;
                tx.execute("DELETE FROM folder_ranks", [])?;
                tx.execute("UPDATE folders SET listed = 1 WHERE listed != 1", [])?;
                tx.commit()?;
            }
            self.ranked_for = Some(asked);
            return Ok(ranked > 0);
        }

        let folders = self.ranked_folder_facts()?;
        // Each folder falls to the first action naming it: the rules are
        // unordered, but a folder holds one place in the list.
        let mut grouped: Vec<Vec<usize>> = vec![Vec::new(); rankings.len()];
        for (index, folder) in folders.iter().enumerate() {
            if let Some(at) = rankings.iter().position(|r| r.matches(&folder.path)) {
                grouped[at].push(index);
            }
        }

        let mut listed: std::collections::HashMap<i64, bool> =
            folders.iter().map(|folder| (folder.id, true)).collect();
        let mut ranks = std::collections::BTreeMap::<String, i64>::new();
        for (ranking, group) in rankings.iter().zip(&grouped) {
            // A `limit` with no `sort` still has to say which folders it
            // keeps, and name order is the order the list is in when no
            // rule asks for another.
            let sort =
                ranking.sort.unwrap_or(FolderSort { key: SortKey::Name, reverse: false });
            let mut group = group.clone();
            sort_folders(&mut group, &folders, sort);
            for (place, index) in group.iter().enumerate() {
                let keep = ranking.limit.is_none_or(|limit| place < limit as usize);
                listed.insert(folders[*index].id, keep);
            }
            let Some(sort) = ranking.sort else { continue };
            // The folders past the limit are off the list, so they have no
            // say in where the branches above them sit.
            group.retain(|index| listed[&folders[*index].id]);
            rank_levels(&group, &folders, &ranking.shape, sort, &mut ranks);
        }

        let wrote = self.write_folder_order(&folders, &listed, &ranks)?;
        self.ranked_for = Some(asked);
        Ok(wrote)
    }

    /// Every derived folder with what a ranking sorts by: how much it holds
    /// and how recent that is.
    fn ranked_folder_facts(&self) -> Result<Vec<RankedFolder>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.path, f.listed, COUNT(p.message_id), COALESCE(MAX(m.date), 0)
             FROM folders f
             LEFT JOIN placements p ON p.folder_id = f.id
             LEFT JOIN messages m ON m.id = p.message_id
             GROUP BY f.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(RankedFolder {
                id: row.get(0)?,
                path: row.get(1)?,
                was_listed: row.get::<_, i64>(2)? == 1,
                count: row.get(3)?,
                newest: row.get(4)?,
            })
        })?;
        let mut folders = Vec::new();
        for folder in rows {
            folders.push(folder?);
        }
        Ok(folders)
    }

    /// Writes what the ranking worked out, diffed against what is stored so
    /// an unchanged answer writes nothing. Returns whether it wrote.
    fn write_folder_order(
        &mut self,
        folders: &[RankedFolder],
        listed: &std::collections::HashMap<i64, bool>,
        ranks: &std::collections::BTreeMap<String, i64>,
    ) -> Result<bool, Box<dyn Error>> {
        let stored = {
            let mut stmt = self.conn.prepare("SELECT path, rank FROM folder_ranks")?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
            let mut stored = std::collections::BTreeMap::<String, i64>::new();
            for row in rows {
                let (path, rank) = row?;
                stored.insert(path, rank);
            }
            stored
        };
        let relisted: Vec<(i64, bool)> = folders
            .iter()
            .filter(|folder| listed[&folder.id] != folder.was_listed)
            .map(|folder| (folder.id, listed[&folder.id]))
            .collect();
        if relisted.is_empty() && &stored == ranks {
            return Ok(false);
        }
        let tx = self.write_transaction()?;
        {
            let mut relist =
                tx.prepare_cached("UPDATE folders SET listed = ?2 WHERE id = ?1")?;
            for (id, keep) in relisted {
                relist.execute(params![id, i64::from(keep)])?;
            }
        }
        if &stored != ranks {
            tx.execute("DELETE FROM folder_ranks", [])?;
            let mut insert =
                tx.prepare_cached("INSERT INTO folder_ranks (path, rank) VALUES (?1, ?2)")?;
            for (path, rank) in ranks {
                insert.execute(params![path, rank])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Replaces all rule-derived state (placements, tags, folders) with the
    /// given classification outcomes, and applies flag effects. Outcomes
    /// need only cover the messages any rule could have touched: every
    /// message outside them gets the default outcome (its server folder as
    /// the only placement, no derived tags), applied in SQL. Writes are
    /// diffed against the stored state: an unchanged ruleset over unchanged
    /// messages rewrites nothing, and folder ids stay stable.
    pub fn apply_outcomes(
        &mut self,
        outcomes: &[(i64, Outcome)],
    ) -> Result<AppliedOutcomes, Box<dyn Error>> {
        self.apply_outcomes_within(outcomes, None)
    }

    /// [`EmailStore::apply_outcomes`] restricted to a `domain` — the messages
    /// this run speaks for. Covered ids take their outcome; uncovered ids
    /// *inside* the domain fall back to the default; every message outside it
    /// keeps the derived state it already had. `None` is the whole store.
    ///
    /// A message sitting in a folder the rules stay out of is dropped from
    /// the covered set whatever the rules said about it (see
    /// [`UnruledFolders`]): deleted mail, and mail in a hidden or ignored
    /// folder, takes the default outcome, its own folder as the only
    /// placement and no derived tags. No rule can file trashed mail back
    /// into a folder the reader has just taken it out of, and none carries
    /// a message out of a folder kept off the tree. The folder itself still
    /// lists what it holds.
    ///
    /// A delta run (changed messages) and one chunk of a full pass both pass
    /// their own ids, so neither can strip the rest of the corpus while it
    /// works. Orphaned folder rows are left for
    /// [`EmailStore::prune_orphan_folders`]: a chunk that momentarily empties
    /// a folder must not delete and reallocate its id mid-pass.
    pub fn apply_outcomes_within(
        &mut self,
        outcomes: &[(i64, Outcome)],
        domain: Option<&[i64]>,
    ) -> Result<AppliedOutcomes, Box<dyn Error>> {
        let mut applied = AppliedOutcomes::default();
        let tx = self.write_transaction()?;
        // The ids the outcomes speak for; everything else in the domain
        // defaults.
        fill_temp(
            &tx,
            "CREATE TEMP TABLE IF NOT EXISTS covered_ids (id INTEGER PRIMARY KEY);
             DELETE FROM covered_ids;",
            "INSERT OR IGNORE INTO covered_ids (id) VALUES (?1)",
            outcomes.iter().map(|(id, _)| id),
        )?;
        // Emptied even when no domain is given: a pass without one must not
        // read the ids the last pass left behind.
        fill_temp(
            &tx,
            "CREATE TEMP TABLE IF NOT EXISTS domain_ids (id INTEGER PRIMARY KEY);
             DELETE FROM domain_ids;",
            "INSERT OR IGNORE INTO domain_ids (id) VALUES (?1)",
            domain.unwrap_or_default(),
        )?;
        // Messages in a folder the rules stay out of fall through to the
        // default outcome below.
        let unruled: std::collections::HashSet<i64> = {
            let mut stmt = tx.prepare(
                "SELECT m.id, m.account, m.imap_folder,
                        COALESCE(f.hidden, 0), COALESCE(f.synced, 1),
                        COALESCE(f.special_use, '')
                 FROM messages m
                 LEFT JOIN imap_folders f
                   ON f.account = m.account AND f.path = m.imap_folder
                 WHERE m.imap_folder IS NOT NULL
                   AND m.id IN (SELECT id FROM covered_ids)",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?;
            let mut ids = std::collections::HashSet::new();
            for row in rows {
                let (id, folder, hidden, synced, role) = row?;
                let trashed = folder_is_trash(&folder) || role == SpecialUse::Trash.as_str();
                if trashed || hidden == 1 || synced == 0 {
                    ids.insert(id);
                }
            }
            ids
        };
        {
            let mut uncover = tx.prepare_cached("DELETE FROM covered_ids WHERE id = ?1")?;
            for id in &unruled {
                uncover.execute(params![id])?;
            }
        }

        // Uncovered messages: default placement present, nothing else.
        // Every write that moves a folder or a placement is counted: the
        // folder ranking reads the corpus and asks afterwards whether that
        // is worth doing.
        let defaulted = match domain {
            None => Self::default_outcome_everywhere(&tx)?,
            Some(_) => Self::default_outcome_within_domain(&tx)?,
        };
        let mut moved_folders = defaulted.moved;
        applied.folders_changed |= defaulted.folders_created;
        applied.tags_changed |= defaulted.tags_removed;

        // Covered messages: diff current derived state against the outcomes.
        let mut cur_placements: std::collections::HashSet<(i64, String)>
            = Default::default();
        {
            let mut stmt = tx.prepare(
                "SELECT p.message_id, f.path
                 FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE p.message_id IN (SELECT id FROM covered_ids)",
            )?;
            for row in stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })? {
                let (id, path) = row?;
                cur_placements.insert((id, path));
            }
        }
        let mut cur_tags: std::collections::HashSet<(i64, String)> = Default::default();
        {
            let mut stmt = tx.prepare(
                "SELECT message_id, tag FROM tags
                 WHERE manual = 0 AND message_id IN (SELECT id FROM covered_ids)",
            )?;
            for row in stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })? {
                let (id, tag) = row?;
                cur_tags.insert((id, tag));
            }
        }

        // Desired derived state from the outcomes.
        let mut want_placements: std::collections::HashSet<(i64, String)>
            = Default::default();
        let mut want_tags: std::collections::HashSet<(i64, String)> = Default::default();
        for (id, outcome) in outcomes.iter().filter(|(id, _)| !unruled.contains(id)) {
            for path in &outcome.placements {
                want_placements.insert((*id, path.clone()));
            }
            for tag in &outcome.tags {
                want_tags.insert((*id, tag.clone()));
            }
        }

        // Messages whose flags this run moved, for the queue below.
        let mut reflagged: Vec<i64> = Vec::new();
        {
            let mut delete_placement = tx.prepare(
                "DELETE FROM placements
                 WHERE message_id = ?1
                   AND folder_id = (SELECT id FROM folders WHERE path = ?2)",
            )?;
            let mut delete_tag = tx.prepare(
                "DELETE FROM tags WHERE message_id = ?1 AND tag = ?2 AND manual = 0",
            )?;
            let mut insert_folder =
                tx.prepare_cached("INSERT OR IGNORE INTO folders (path) VALUES (?1)")?;
            let mut folder_id =
                tx.prepare_cached("SELECT id FROM folders WHERE path = ?1")?;
            let mut insert_placement = tx.prepare_cached(
                "INSERT OR IGNORE INTO placements (message_id, folder_id) VALUES (?1, ?2)",
            )?;
            let mut insert_tag = tx.prepare_cached(
                "INSERT OR IGNORE INTO tags (message_id, tag) VALUES (?1, ?2)",
            )?;
            // The flag guard skips no-op updates — an UPDATE of `messages`
            // fires the FTS rewrite trigger, which is far too expensive to
            // pay on every reclassification of an unchanged message. It is
            // also what makes the reclassification queued below terminate:
            // only a flag that moved is queued, so the run that settles it
            // queues nothing and the next one has nothing to do.
            //
            // A field the reader has changed and the server has not yet
            // confirmed is theirs: `overlay_flag_events` below puts their
            // value back, so writing the rule's over it would move the flag
            // twice and queue a message whose flags end the transaction
            // exactly as they started it — a run that re-fires the rule and
            // queues it again, forever.
            let mut set_seen = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~1) | (CASE WHEN ?2 THEN 1 ELSE 0 END)
                 WHERE id = ?1 AND (flags & 1) != (CASE WHEN ?2 THEN 1 ELSE 0 END)
                   AND NOT EXISTS (SELECT 1 FROM message_events e
                                   WHERE e.message_id = messages.id AND e.kind = 'read')",
            )?;
            let mut set_flagged = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~4) | (CASE WHEN ?2 THEN 4 ELSE 0 END)
                 WHERE id = ?1 AND (flags & 4) != (CASE WHEN ?2 THEN 4 ELSE 0 END)
                   AND NOT EXISTS (SELECT 1 FROM message_events e
                                   WHERE e.message_id = messages.id AND e.kind = 'flagged')",
            )?;
            let mut set_flag_color = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~(15 << 8)) | ((?2 & 15) << 8)
                 WHERE id = ?1 AND ((flags >> 8) & 15) != (?2 & 15)
                   AND NOT EXISTS (SELECT 1 FROM message_events e
                                   WHERE e.message_id = messages.id AND e.kind = 'flag_color')",
            )?;

            for gone in cur_placements.difference(&want_placements) {
                delete_placement.execute(params![gone.0, gone.1])?;
            }
            for gone in cur_tags.difference(&want_tags) {
                applied.tags_changed |= delete_tag.execute(params![gone.0, gone.1])? > 0;
            }
            let mut folder_ids: std::collections::HashMap<String, i64> = Default::default();
            for (id, path) in want_placements.difference(&cur_placements) {
                let fid = match folder_ids.get(path) {
                    Some(fid) => *fid,
                    None => {
                        applied.folders_changed |= insert_folder.execute(params![path])? > 0;
                        let fid: i64 =
                            folder_id.query_row(params![path], |row| row.get(0))?;
                        folder_ids.insert(path.clone(), fid);
                        fid
                    }
                };
                insert_placement.execute(params![id, fid])?;
            }
            for added in want_tags.difference(&cur_tags) {
                applied.tags_changed |= insert_tag.execute(params![added.0, added.1])? > 0;
            }
            // A flag a rule writes is state the rules read — `is:read`,
            // `is:flagged`, `flag:N` — and none of them saw it during the
            // pass that wrote it: actions land on the outcome, not on the
            // facts the fixpoint evaluates. So the message goes back on the
            // queue, and the delta run that follows classifies it with the
            // flag it now carries.
            for (id, outcome) in outcomes.iter().filter(|(id, _)| !unruled.contains(id)) {
                let mut moved = 0;
                if let Some(read) = outcome.mark_read {
                    moved += set_seen.execute(params![id, read])?;
                }
                if let Some(flagged) = outcome.flagged {
                    moved += set_flagged.execute(params![id, flagged])?;
                }
                if let Some(color) = outcome.flag_color {
                    moved += set_flag_color.execute(params![id, color])?;
                }
                if moved > 0 {
                    reflagged.push(*id);
                }
            }
            // Folder rows without placements are orphans of removed rules —
            // unless a rule declares the path, which is what keeps an empty
            // `file` target in the folder list. A scoped run leaves them: the
            // rest of the corpus has not been reclassified yet, so "no
            // placements" does not yet mean "no longer wanted".
            if domain.is_none() {
                let pruned = tx.execute(
                    "DELETE FROM folders
                     WHERE declared = 0 AND id NOT IN (SELECT folder_id FROM placements)",
                    [],
                )?;
                moved_folders += pruned;
                applied.folders_changed |= pruned > 0;
            }
        }
        if cur_placements != want_placements {
            moved_folders += 1;
        }
        enqueue_reclassify(&tx, reflagged)?;
        overlay_flag_events(&tx)?;
        tx.commit()?;
        if moved_folders > 0 {
            self.folder_epoch += 1;
        }
        Ok(applied)
    }

    /// The default outcome for every message the outcomes do not cover, over
    /// the whole store.
    fn default_outcome_everywhere(tx: &Connection) -> Result<DefaultOutcome, rusqlite::Error> {
        let created = tx.execute(
            "INSERT OR IGNORE INTO folders (path)
             SELECT DISTINCT imap_folder FROM messages
             WHERE imap_folder IS NOT NULL AND imap_folder != ''
               AND id NOT IN (SELECT id FROM covered_ids)",
            [],
        )?;
        let mut moved = created;
        moved += tx.execute(
            "INSERT OR IGNORE INTO placements (message_id, folder_id)
             SELECT m.id, f.id FROM messages m JOIN folders f ON f.path = m.imap_folder
             WHERE m.id NOT IN (SELECT id FROM covered_ids)",
            [],
        )?;
        // Set-based (one pass over the join): the correlated NOT EXISTS
        // formulation probes per placement row and is ~40x slower here.
        moved += tx.execute(
            "DELETE FROM placements
             WHERE message_id NOT IN (SELECT id FROM covered_ids)
               AND rowid NOT IN (
                 SELECT p.rowid FROM placements p
                 JOIN messages m ON m.id = p.message_id
                 JOIN folders f ON f.id = p.folder_id AND f.path = m.imap_folder)",
            [],
        )?;
        let removed = tx.execute(
            "DELETE FROM tags WHERE manual = 0 AND message_id NOT IN (SELECT id FROM covered_ids)",
            [],
        )?;
        Ok(DefaultOutcome { moved, folders_created: created > 0, tags_removed: removed > 0 })
    }

    /// [`Self::default_outcome_everywhere`] for the uncovered messages of
    /// `domain_ids` only. Every statement starts from the domain and reaches
    /// the corpus through an index, so marking one message costs rows for
    /// that message. Filtering the corpus-wide statements by the domain gave
    /// the same rows, but SQLite still walked every placement to find them:
    /// a quarter of a second per `m u` on a 23k-message store.
    fn default_outcome_within_domain(tx: &Connection) -> Result<DefaultOutcome, rusqlite::Error> {
        let created = tx.execute(
            "INSERT OR IGNORE INTO folders (path)
             SELECT DISTINCT m.imap_folder FROM domain_ids d JOIN messages m ON m.id = d.id
             WHERE m.imap_folder IS NOT NULL AND m.imap_folder != ''
               AND d.id NOT IN (SELECT id FROM covered_ids)",
            [],
        )?;
        let mut moved = created;
        moved += tx.execute(
            "INSERT OR IGNORE INTO placements (message_id, folder_id)
             SELECT m.id, f.id FROM domain_ids d
             JOIN messages m ON m.id = d.id
             JOIN folders f ON f.path = m.imap_folder
             WHERE d.id NOT IN (SELECT id FROM covered_ids)",
            [],
        )?;
        // A placement survives only when it is the message's own server
        // folder; anything the join cannot confirm goes.
        moved += tx.execute(
            "DELETE FROM placements WHERE rowid IN (
               SELECT p.rowid FROM domain_ids d
               JOIN placements p ON p.message_id = d.id
               LEFT JOIN messages m ON m.id = p.message_id
               LEFT JOIN folders f ON f.id = p.folder_id
               WHERE d.id NOT IN (SELECT id FROM covered_ids)
                 AND COALESCE(f.path = m.imap_folder, 0) = 0)",
            [],
        )?;
        let removed = tx.execute(
            "DELETE FROM tags WHERE manual = 0 AND message_id IN (
               SELECT id FROM domain_ids WHERE id NOT IN (SELECT id FROM covered_ids))",
            [],
        )?;
        Ok(DefaultOutcome { moved, folders_created: created > 0, tags_removed: removed > 0 })
    }

    /// Drops folder rows no placement points at and no rule declares — the
    /// sweep [`EmailStore::apply_outcomes_within`] skips while a scoped run
    /// has only part of the corpus classified. Run it once a chunked pass has
    /// covered every message.
    pub fn prune_orphan_folders(&mut self) -> Result<(), Box<dyn Error>> {
        let gone = self.conn.execute(
            "DELETE FROM folders
             WHERE declared = 0 AND id NOT IN (SELECT folder_id FROM placements)",
            [],
        )?;
        if gone > 0 {
            self.folder_epoch += 1;
        }
        Ok(())
    }

    /// Takes every message id waiting in the reclassification queue, emptying
    /// it. The caller owns the ids from here: whatever it fails to classify is
    /// no longer recorded anywhere, so drain only when about to run.
    pub fn take_reclassify_queue(&mut self) -> Result<Vec<i64>, Box<dyn Error>> {
        let tx = self.write_transaction()?;
        let mut ids = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT message_id FROM reclassify_queue")?;
            for row in stmt.query_map([], |row| row.get::<_, i64>(0))? {
                ids.push(row?);
            }
        }
        tx.execute("DELETE FROM reclassify_queue", [])?;
        tx.commit()?;
        Ok(ids)
    }

    /// Marks messages for reclassification without going through a writer —
    /// the repair path for state the rules must revisit (a queue drained by a
    /// run that then failed).
    pub fn enqueue_reclassify(&mut self, ids: &[i64]) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        enqueue_reclassify(&tx, ids.iter().copied())?;
        tx.commit()?;
        Ok(())
    }
}

/// What [`EmailStore::apply_outcomes_within`] changed besides placements, for
/// a caller keeping the sidebar current without reading it again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppliedOutcomes {
    /// A folder row was created or pruned: the folder tree gains or loses
    /// a row.
    pub folders_changed: bool,
    /// A derived tag was put on or taken off: the tag tree's numbers moved.
    pub tags_changed: bool,
}

/// The default-outcome statements' share of [`AppliedOutcomes`].
struct DefaultOutcome {
    /// Folder and placement rows written.
    moved: usize,
    folders_created: bool,
    tags_removed: bool,
}

pub(super) fn enqueue_reclassify(
    conn: &Connection,
    ids: impl IntoIterator<Item = i64>,
) -> Result<(), rusqlite::Error> {
    let mut insert =
        conn.prepare_cached("INSERT OR IGNORE INTO reclassify_queue (message_id) VALUES (?1)")?;
    for id in ids {
        insert.execute(params![id])?;
    }
    Ok(())
}

/// A derived folder as the ranking reads it.
struct RankedFolder {
    id: i64,
    path: String,
    was_listed: bool,
    count: i64,
    newest: i64,
}

impl RankedFolder {
    /// The folder's own name, the last segment of its path.
    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// A branch's leading leaf count and newest message date.
struct Branch {
    count: i64,
    newest: i64,
}

/// Orders folders by one key, the path settling what the key left level.
fn sort_folders(group: &mut [usize], folders: &[RankedFolder], sort: FolderSort) {
    group.sort_by(|left, right| {
        let (left, right) = (&folders[*left], &folders[*right]);
        let by_key = match sort.key {
            SortKey::Name => left.name().cmp(right.name()),
            SortKey::Date => right.newest.cmp(&left.newest),
            SortKey::Count => right.count.cmp(&left.count),
        };
        let by_key = if sort.reverse { by_key.reverse() } else { by_key };
        by_key.then_with(|| left.path.cmp(&right.path))
    });
}

/// Ranks every level a templated path expands, the branches along with the
/// folders at the end: `file ${org}/${repo} sort count` puts the busiest
/// repo first inside its org and ranks orgs by their busiest repo. Reverse
/// count sorting uses the smallest repo count. The numbering runs 1..n
/// inside each parent, which is the only place a rank is compared.
///
/// A path already ranked by an earlier action keeps that rank: two actions
/// can name the same branch, and it can only sit in one place.
fn rank_levels(
    group: &[usize],
    folders: &[RankedFolder],
    shape: &[Vec<String>],
    sort: FolderSort,
    ranks: &mut std::collections::BTreeMap<String, i64>,
) {
    for (level, segment) in (1..=shape.len()).zip(shape) {
        // A level the path spells out names one branch under each parent,
        // so there is nothing there to order: `file GH/${org} sort count`
        // ranks the orgs and leaves `GH` where its name puts it.
        if segment.len() < 2 {
            continue;
        }
        // What each branch at this level holds, gathered from the folders
        // under it.
        let mut branches = std::collections::BTreeMap::<String, Branch>::new();
        for index in group {
            let folder = &folders[*index];
            let Some(path) = prefix_of(&folder.path, level) else { continue };
            let branch = branches.entry(path).or_insert(Branch {
                count: folder.count,
                newest: 0,
            });
            branch.count = if sort.reverse {
                branch.count.min(folder.count)
            } else {
                branch.count.max(folder.count)
            };
            branch.newest = branch.newest.max(folder.newest);
        }
        // Siblings share a parent and are ranked against each other alone.
        let mut siblings = std::collections::BTreeMap::<String, Vec<&String>>::new();
        for path in branches.keys() {
            let parent = prefix_of(path, level - 1).unwrap_or_default();
            siblings.entry(parent).or_default().push(path);
        }
        for (_, mut paths) in siblings {
            paths.sort_by(|left, right| {
                let (l, r) = (&branches[*left], &branches[*right]);
                let by_key = match sort.key {
                    SortKey::Name => segment_of(left).cmp(segment_of(right)),
                    SortKey::Date => r.newest.cmp(&l.newest),
                    SortKey::Count => r.count.cmp(&l.count),
                };
                let by_key = if sort.reverse { by_key.reverse() } else { by_key };
                by_key.then_with(|| left.cmp(right))
            });
            for (place, path) in paths.into_iter().enumerate() {
                ranks.entry(path.clone()).or_insert(place as i64 + 1);
            }
        }
    }
}

/// The first `level` segments of `path`, or `None` when it is shorter than
/// that. Level 0 is the empty path above the tree.
fn prefix_of(path: &str, level: usize) -> Option<String> {
    let mut segments = path.split('/');
    let mut prefix = String::new();
    for step in 0..level {
        let segment = segments.next()?;
        if step > 0 {
            prefix.push('/');
        }
        prefix.push_str(segment);
    }
    Some(prefix)
}

/// The last segment of a path.
fn segment_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A hash of what the rankings ask for, so a pass can tell that it is
/// ranking by the same rules the last one did. FNV-1a over their text.
fn rankings_signature(rankings: &[FolderRanking]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{rankings:?}").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A folder path as the folder list orders it: each segment paired with
/// the rank of the path ending there, so a ranked folder moves among its
/// siblings and leaves the branches above it where they were.
pub(super) fn folder_order_key(
    path: &str,
    ranks: &std::collections::BTreeMap<String, i64>,
) -> Vec<(i64, String)> {
    let mut key = Vec::new();
    let mut prefix = String::new();
    for segment in path.split('/') {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(segment);
        // A branch no rule ranked has no opinion about where it sits, so
        // it follows the ranked ones and takes its place from its name.
        key.push((ranks.get(&prefix).copied().unwrap_or(i64::MAX), segment.to_string()));
    }
    key
}
