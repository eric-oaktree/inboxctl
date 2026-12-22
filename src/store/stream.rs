//! The candidate stream: the SQL half of a planned query, its statement
//! shapes, and per-row state reads.

use super::*;
use crate::rules::rules_engine::CmpOp;

/// A comparison range: `> v` / `>= v` set the lower bound, `< v` / `<= v` the
/// upper one. Repeated terms intersect.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub lo: Option<i64>,
    pub lo_inclusive: bool,
    pub hi: Option<i64>,
    pub hi_inclusive: bool,
}

impl Bounds {
    pub(crate) fn absorb(&mut self, op: CmpOp, value: i64) {
        match op {
            CmpOp::Gt => match self.lo {
                None => {
                    self.lo = Some(value);
                    self.lo_inclusive = false;
                }
                Some(current) if value > current => {
                    self.lo = Some(value);
                    self.lo_inclusive = false;
                }
                Some(current) if value == current => self.lo_inclusive = false,
                _ => {}
            },
            CmpOp::Ge => match self.lo {
                None => {
                    self.lo = Some(value);
                    self.lo_inclusive = true;
                }
                Some(current) if value > current => {
                    self.lo = Some(value);
                    self.lo_inclusive = true;
                }
                Some(current) if value == current => self.lo_inclusive = true,
                _ => {}
            },
            CmpOp::Lt => match self.hi {
                None => {
                    self.hi = Some(value);
                    self.hi_inclusive = false;
                }
                Some(current) if value < current => {
                    self.hi = Some(value);
                    self.hi_inclusive = false;
                }
                Some(current) if value == current => self.hi_inclusive = false,
                _ => {}
            },
            CmpOp::Le => match self.hi {
                None => {
                    self.hi = Some(value);
                    self.hi_inclusive = true;
                }
                Some(current) if value < current => {
                    self.hi = Some(value);
                    self.hi_inclusive = true;
                }
                Some(current) if value == current => self.hi_inclusive = true,
                _ => {}
            },
        }
    }

    /// A bound pair that excludes everything (`lo > hi`, or equal bounds that
    /// are both exclusive) can only come from contradictory terms.
    pub(crate) fn is_empty(&self) -> bool {
        match (self.lo, self.hi) {
            (Some(lo), Some(hi)) => {
                lo > hi || (lo == hi && !self.lo_inclusive && !self.hi_inclusive)
            }
            _ => false,
        }
    }
}

/// The SQL-executable part of a query. Slot semantics live with the
/// statements below; the planner in [`crate::rules::query`] only fills this in.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SqlQuery {
    /// FTS5 MATCH expression (quoted terms/phrases, implicit AND), if the
    /// query has text terms.
    pub fts: Option<String>,
    pub account: Option<String>,
    /// Exact folder (`in:` / `folder:`): server folder or derived placement.
    pub folder: Option<String>,
    /// Folder-tree view (folder switching): descendant-inclusive listing.
    /// Only set by the store's folder listing, never by the planner.
    pub folder_tree: Option<(Option<String>, String)>,
    pub tag: Option<String>,
    pub seen: Option<bool>,
    pub flagged: Option<bool>,
    /// `flag:N` — the numbered flag, 0 for the plain one. Always implies
    /// `flagged`, which is why it is a slot of its own rather than a
    /// refinement of one.
    pub flag_color: Option<u8>,
    pub answered: Option<bool>,
    pub draft: Option<bool>,
    pub size: Bounds,
    pub age: Bounds,
    pub date: Bounds,
    /// `date:today` — the local calendar day holding the run's `now`,
    /// added to `date` when the statement is bound.
    pub today: bool,
    pub has_attachment: Option<bool>,
    /// `thread_id:<id>` — the conversation the rows belong to.
    pub thread: Option<i64>,
    /// Only these rows, whatever else matches. An `id:` term fills it
    /// with the one message it names; the MCP server sets it to ask whether
    /// the messages an agent names are within what its passphrases show.
    pub ids: Option<Vec<i64>>,
    /// Set when structural terms contradict each other; matches nothing.
    pub impossible: bool,
}

/// What the residual evaluator reads beyond the streamed base row.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ResidualNeeds {
    pub body: bool,
    pub headers: bool,
    /// Tags and derived folders (`tag:`/`in:` under `or`/`not`).
    pub state: bool,
    pub attachment: bool,
    /// `thread:` terms: needs a full unfiltered pass to build thread truth.
    pub threads: bool,
    /// Timestamp the age bounds and `now`-relative evaluation use.
    pub now: i64,
    /// The caller reads back only the columns the message list renders, so
    /// the scan may project the narrow set the covering list indexes carry
    /// and never touch a `messages` row. The remaining [`MessageFacts`]
    /// fields come back empty; a residual must not be evaluated over them.
    ///
    pub list_columns: bool,
}

impl EmailStore {
    /// Server and derived folder paths that are `path` itself or live under
    /// `path/`. Server arms carry their account (each is an index-perfect
    /// `(account, imap_folder)` scan); derived folders are account-less
    /// placements. `path` itself is always included so empty and not-yet-
    /// synced folders still get a scan arm.
    fn descendant_folders(
        &self,
        account: Option<&str>,
        path: &str,
    ) -> Result<FolderArms, Box<dyn Error>> {
        let prefix = format!("{path}/");
        let under = |folder: &str| folder == path || folder.starts_with(&prefix);
        let mut server: Vec<ServerArm> = Vec::new();
        let mut seen_paths = std::collections::BTreeSet::new();
        {
            let mut stmt = match account {
                Some(_) => {
                    self.conn
                        .prepare("SELECT account, path FROM imap_folders WHERE account = ?1")?
                }
                None => {
                    self.conn
                        .prepare("SELECT account, path FROM imap_folders")?
                }
            };
            let args: Vec<String> = account.map(str::to_string).into_iter().collect();
            for row in stmt.query_map(rusqlite::params_from_iter(args.iter()), |row| {
                Ok(ServerArm { account: row.get(0)?, path: row.get(1)? })
            })? {
                let arm = row?;
                if under(&arm.path) {
                    seen_paths.insert(arm.path.clone());
                    server.push(arm);
                }
            }
        }
        // The folder itself always gets an arm even when no account
        // registered it (fresh stores, empty folders).
        let mut unregistered = !seen_paths.contains(path);
        if unregistered && let Some(account) = account {
            server.push(ServerArm { account: account.to_string(), path: path.to_string() });
            unregistered = false;
        }
        let mut derived = std::collections::BTreeSet::new();
        {
            let mut stmt = self.conn.prepare("SELECT path FROM folders")?;
            for row in stmt.query_map([], |row| row.get::<_, String>(0))? {
                let folder = row?;
                if under(&folder) {
                    derived.insert(folder);
                }
            }
        }
        Ok((server, derived.into_iter().collect(), unregistered))
    }

    /// Answers a purely structural query: the newest `limit` rows matching
    /// the SQL slots, as list rows.
    pub fn query_rows(
        &self,
        query: &SqlQuery,
        limit: u32,
        now: i64,
    ) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        if query.impossible {
            return Ok(Vec::new());
        }
        let needs = ResidualNeeds { now, ..Default::default() };
        let mut rows = Vec::with_capacity((limit as usize).min(1024));
        self.stream_candidates(query, &needs, limit as i64, &mut |_| Ok(true), &mut |row| {
            if rows.len() < limit as usize {
                rows.push(row.into_listed_row());
            }
            // False exactly when full, so the stream stops as satisfied.
            Ok(rows.len() < limit as usize)
        })?;
        self.list_attachments(&mut rows)?;
        self.list_notes(&mut rows)?;
        Ok(rows)
    }

    /// Streams candidate rows for `query` in date-descending order, newest
    /// first. `filter` runs per candidate row (the caller's exact residual);
    /// `visit` sees only rows that passed it, in global date order, until it
    /// returns `false`. `limit` caps how many passing rows each folder arm
    /// buffers. `needs` selects the extra columns worth carrying.
    ///
    /// Shape choice:
    /// - `folder_tree` set: one index range scan per descendant folder
    ///   (server) plus one placements-driven scan per derived folder;
    /// - `folder` set (exact `in:`): the same arm machinery restricted to
    ///   that one folder, so folder-scoped residuals never scan the store;
    /// - `fts` set: FTS5 vocabulary scan joined back to `messages`;
    /// - otherwise: a date-ordered scan of `messages` (via
    ///   `idx_messages_date` / `idx_messages_account_date`).
    ///
    /// Arm correctness: each arm buffers at most `limit` rows that pass the
    /// filter; the newest `limit` passing rows overall are always within the
    /// newest `limit` passing rows of each single arm, so the capped buffers
    /// lose nothing while keeping memory bounded.
    pub fn stream_candidates(
        &self,
        query: &SqlQuery,
        needs: &ResidualNeeds,
        limit: i64,
        filter: &mut dyn FnMut(&StreamRow) -> Result<bool, rusqlite::Error>,
        visit: &mut dyn FnMut(StreamRow) -> Result<bool, rusqlite::Error>,
    ) -> Result<(), Box<dyn Error>> {
        if query.impossible {
            return Ok(());
        }
        if query.ids.is_some() {
            let mut walk = Walk::new(filter);
            self.run_shape(Shape::Ids, query, needs, i64::MAX, &mut walk, visit)?;
            return Ok(());
        }
        // Folder arms are the fastest shape, but they cannot carry the FTS
        // match — when text terms exist the FTS shape (whose folder slot
        // filters `in:` exactly) narrows better anyway.
        let folder_arms = if query.fts.is_none() {
            query
                .folder_tree
                .as_ref()
                .map(|(account, path)| self.descendant_folders(account.as_deref(), path))
                .or_else(|| {
                    query
                        .folder
                        .as_ref()
                        .map(|path| self.exact_folder_arms(path, query.account.as_deref()))
                })
        } else {
            None
        };
        if let Some(arms) = folder_arms {
            let (server, derived, unregistered) = arms?;
            let mut shapes = Vec::with_capacity(server.len() + derived.len() + 1);
            for arm in &server {
                shapes.push(Shape::Server(arm.account.clone(), arm.path.clone()));
            }
            for folder in &derived {
                shapes.push(Shape::Placement(folder.clone()));
            }
            // An unregistered folder with no known account: a scan, only
            // reachable when no account ever listed the folder.
            if unregistered {
                shapes.push(Shape::ServerAny(
                    query.folder.clone().or_else(|| {
                        query.folder_tree.as_ref().map(|(_, path)| path.clone())
                    })
                    .unwrap_or_default(),
                ));
            }
            let mut buffers: Vec<Vec<StreamRow>> = Vec::with_capacity(shapes.len());
            for shape in shapes {
                let mut buffer: Vec<StreamRow> = Vec::new();
                let mut walk = Walk::new(filter);
                self.run_shape(
                    shape,
                    query,
                    needs,
                    i64::MAX,
                    &mut walk,
                    &mut |row| {
                        if buffer.len() < limit as usize {
                            buffer.push(row);
                        }
                        Ok(buffer.len() < limit as usize)
                    },
                )?;
                if !buffer.is_empty() {
                    buffers.push(buffer); // already newest-first
                }
            }
            let mut cursors = vec![0usize; buffers.len()];
            let mut seen = std::collections::HashSet::new();
            loop {
                let mut best: Option<usize> = None;
                for (i, buffer) in buffers.iter().enumerate() {
                    if cursors[i] >= buffer.len() {
                        continue;
                    }
                    match best {
                        None => best = Some(i),
                        Some(b) => {
                            let current = &buffers[b][cursors[b]];
                            let candidate = &buffer[cursors[i]];
                            if (candidate.facts.date, candidate.id)
                                > (current.facts.date, current.id)
                            {
                                best = Some(i);
                            }
                        }
                    }
                }
                let Some(index) = best else { break };
                let row = buffers[index][cursors[index]].clone();
                cursors[index] += 1;
                if seen.insert(row.id) && !visit(row)? {
                    return Ok(());
                }
            }
            return Ok(());
        }
        if query.fts.is_some() {
            // Text queries run in one of two exact strategies, chosen by a
            // cheap density probe (a posting-list walk capped at `limit`):
            //
            // - dense (≥ `limit` documents match): walk `messages` newest-
            //   first with a per-row FTS point probe, bounded to a recent
            //   window; if that cannot satisfy the visitor (matches thin
            //   out, or the residual rejects), continue below the last row
            //   seen via a materialized docid lookup — keyset pagination,
            //   no rescans, exact.
            // - rare: the vocabulary-driven scan (posting list → rowid
            //   lookup → top-K sort) is fast precisely then.
            //
            // Rows are deduplicated across passes, so `visit` still sees one
            // date-ordered stream.
            let docs = self.fts_match_count(query, limit.max(1).saturating_mul(400).max(2_000))?;
            
            if docs >= limit.max(1) {
                // Dense matches walk `messages` newest-first with a per-row
                // FTS point probe, in recency slices. When a slice cannot
                // satisfy the visitor, the measured match rate decides how
                // to continue: keep probing while the estimated remaining
                // rows are cheaper than materializing the whole docid set
                // (the per-row probe costs ~20x one docid-set lookup), then
                // switch to the docid lookup. Continuations resume below
                // the last row seen — exact, no rescans. Rows are
                // deduplicated across passes, so `visit` still sees one
                // date-ordered stream.
                let mut below = i64::MAX;
                let mut scanned = 0i64;
                let mut produced = 0i64;
                let mut passes = 0;
                // One walk shared by every pass: the dedupe set must span
                // slices so `visit` never sees a row twice.
                let mut walk = Walk::new(filter);
                // First slice: tight when the text alone decides; structural
                // filters lower the effective match density, so the first
                // slice widens to keep the odds of finishing in one pass.
                let first_slice = if query_has_structural_filters(query) {
                    limit.max(1) * 4
                } else {
                    limit.max(1) * 5 / 4
                };
                loop {
                    passes += 1;
                    let slice = if passes == 1 { first_slice } else { limit.max(1) * 5 / 4 };
                    let window = self.window_cutoff(scanned + slice)?;
                    let satisfied = self.run_shape(
                        Shape::FtsDateDriven { window, below },
                        query,
                        needs,
                        i64::MAX,
                        &mut walk,
                        visit,
                    )?;
                    if satisfied {
                        return Ok(());
                    }
                    scanned += walk.stats.scanned;
                    produced += walk.stats.produced;
                    if window == i64::MIN || walk.stats.scanned == 0 || passes > 8 {
                        // The slice reached the bottom of the store, the
                        // window crossed the continuation point (tied
                        // dates), or the estimate stopped improving: the
                        // docid lookup answers the rest exactly.
                        break;
                    }
                    // Continue below the last row seen, or below the whole
                    // empty slice when it produced nothing.
                    below = walk.stats.last_date.unwrap_or(window);
                    // Estimated rows still to scan for `limit` matches,
                    // from the measured match rate; probing continues only
                    // while that is cheaper than the docid-set lookup (the
                    // per-row probe is ~20x one set lookup).
                    let continue_probing = produced > 0
                        && (limit as f64 * scanned as f64 / produced as f64
                            - scanned as f64)
                            * 20.0
                            < docs as f64;
                    if !continue_probing {
                        break;
                    }
                }
                self.run_shape(
                    Shape::FtsLookup { below },
                    query,
                    needs,
                    i64::MAX,
                    &mut walk,
                    visit,
                )?;
            } else {
                let mut walk = Walk::new(filter);
                self.run_shape(
                    Shape::Fts,
                    query,
                    needs,
                    limit.max(1),
                    &mut walk,
                    visit,
                )?;
            }
        } else {
            let mut walk = Walk::new(filter);
            self.run_shape(
                Shape::Plain,
                query,
                needs,
                i64::MAX,
                &mut walk,
                visit,
            )?;
        }
        Ok(())
    }

    /// Arms for an exact folder (`in:`): every account that registered the
    /// folder (filtered to `account` when given), plus the derived placement
    /// folder of the same name.
    /// Arms for an exact `in:`/`folder:` predicate. The predicate matches
    /// the folder and its descendants (mirroring `CPred::InFolder`), so this
    /// enumerates the same set the corpus evaluator would accept: every
    /// account's server folders under `path` (filtered to `account` when
    /// given), plus the derived placements under `path`.
    fn exact_folder_arms(
        &self,
        path: &str,
        account: Option<&str>,
    ) -> Result<FolderArms, Box<dyn Error>> {
        let prefix = format!("{path}/");
        let under = |folder: &str| folder == path || folder.starts_with(&prefix);
        let mut server = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT account, path FROM imap_folders")?;
            for row in stmt.query_map([], |row| {
                Ok(ServerArm { account: row.get(0)?, path: row.get(1)? })
            })? {
                let arm = row?;
                if under(&arm.path) && account.is_none_or(|wanted| arm.account == wanted) {
                    server.push(arm);
                }
            }
        }
        let mut derived = Vec::new();
        {
            let mut stmt = self.conn.prepare("SELECT path FROM folders")?;
            for row in stmt.query_map([], |row| row.get::<_, String>(0))? {
                let folder = row?;
                if under(&folder) {
                    derived.push(folder);
                }
            }
        }
        let unregistered = server.is_empty() && derived.is_empty();
        Ok((server, derived, unregistered))
    }

    /// Runs one SQL shape: rows pass through `filter`; survivors reach
    /// `visit` (which stops the stream by returning `false`). Counts
    /// SQL-produced (deduplicated) rows in `produced`, records the date of
    /// the newest-last row yielded in `stats.last_date` (for keyset
    /// continuation), and returns `true` when `visit` stopped the stream.
    fn run_shape(
        &self,
        shape: Shape,
        query: &SqlQuery,
        needs: &ResidualNeeds,
        limit: i64,
        walk: &mut Walk<'_>,
        visit: &mut dyn FnMut(StreamRow) -> Result<bool, rusqlite::Error>,
    ) -> Result<bool, Box<dyn Error>> {
        // The vocabulary-driven FTS shape goes through the sorter, so it
        // must not carry `body_text`; bodies are fetched per surviving row
        // in the loop below. Every other shape streams straight off an
        // index, where the inline column costs nothing extra.
        let inline_body = needs.body
            && matches!(shape, Shape::Plain | Shape::Server(..) | Shape::ServerAny(..) | Shape::Placement(..) | Shape::Ids);
        let cols = if inline_body {
            format!("{BASE_COLS}, (SELECT body_text FROM message_text \
                 WHERE message_id = m.id)")
        } else if needs.list_columns {
            LIST_COLS.to_string()
        } else {
            BASE_COLS.to_string()
        };
        // The FTS join goes through the sorter, so the limit must reach
        // SQLite to bound it (i64::MAX = effectively unbounded); the other
        // shapes are index streams that simply stop stepping early, and the
        // per-arm cap is safe because the newest `limit` rows overall are
        // always within the newest `limit` rows of each single arm.
        let sql = match &shape {
            Shape::Fts => format!(
                "SELECT {cols} FROM messages_fts \
                 JOIN messages m ON m.id = messages_fts.rowid \
                 WHERE messages_fts MATCH :match {FOLDER_SLOT} {SLOT_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            // Walk `messages` newest-first (date index) and point-probe the
            // FTS index per row: the scan stops after `limit` matches, so
            // common words never drag their whole posting list through a
            // sorter. The window bound keeps rare words from scanning the
            // whole store — the vocabulary shape takes over below it.
            Shape::FtsDateDriven { .. } => format!(
                "SELECT {cols} FROM messages m \
                 WHERE m.date >= :window_date AND m.date <= :below \
                   AND EXISTS (SELECT 1 FROM messages_fts \
                               WHERE messages_fts.rowid = m.id \
                                 AND messages_fts MATCH :match) \
                   {FOLDER_SLOT} {SLOT_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::FtsLookup { .. } => format!(
                "SELECT {cols} FROM messages m \
                 WHERE m.date <= :below \
                   AND m.id IN (SELECT rowid FROM messages_fts \
                                WHERE messages_fts MATCH :match) \
                   {FOLDER_SLOT} {SLOT_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::Plain => format!(
                "SELECT {cols} FROM messages m \
                 WHERE 1 {FOLDER_SLOT} {SLOT_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::Server(_, _) => format!(
                "SELECT {cols} FROM messages m \
                 WHERE m.account = :account AND m.imap_folder = :folder \
                 {ARM_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::ServerAny(_) => format!(
                "SELECT {cols} FROM messages m \
                 WHERE m.imap_folder = :folder {ARM_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::Placement(_) => format!(
                "SELECT {cols} FROM messages m \
                 JOIN placements pl ON pl.message_id = m.id \
                 JOIN folders fo ON fo.id = pl.folder_id \
                 WHERE fo.path = :folder {PLACEMENT_FILTERS} \
                 ORDER BY m.date DESC, m.id DESC LIMIT :limit"
            ),
            Shape::Ids => {
                let text = if query.fts.is_some() {
                    "AND m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH :match)"
                } else {
                    ""
                };
                format!(
                    "SELECT {cols} FROM messages m \
                     WHERE m.id IN (SELECT value FROM json_each(:ids)) {text} \
                     {FOLDER_SLOT} {SLOT_FILTERS} \
                     ORDER BY m.date DESC, m.id DESC LIMIT :limit"
                )
            }
        };
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut values = match &shape {
            Shape::Server(..) | Shape::ServerAny(..) => arm_slot_values(query, needs.now),
            Shape::Placement(..) => slot_values(query, needs.now)
                .into_iter()
                .filter(|(name, _)| *name != ":folder")
                .collect(),
            Shape::Fts
            | Shape::Plain
            | Shape::FtsDateDriven { .. }
            | Shape::FtsLookup { .. }
            | Shape::Ids => slot_values(query, needs.now),
        };
        match &shape {
            Shape::Fts => values.push((":match", query.fts.clone().into())),
            Shape::FtsDateDriven { window, below } => {
                values.push((":match", query.fts.clone().into()));
                values.push((":window_date", (*window).into()));
                values.push((":below", (*below).into()));
            }
            Shape::FtsLookup { below } => {
                values.push((":match", query.fts.clone().into()));
                values.push((":below", (*below).into()));
            }
            Shape::Server(account, folder) => {
                values.push((":account", account.clone().into()));
                values.push((":folder", folder.clone().into()));
            }
            Shape::ServerAny(folder) | Shape::Placement(folder) => {
                values.push((":folder", folder.clone().into()));
            }
            Shape::Plain => {}
            Shape::Ids => {
                let ids = query.ids.as_deref().unwrap_or_default();
                values.push((":ids", serde_json::to_string(ids).unwrap_or_default().into()));
                if query.fts.is_some() {
                    values.push((":match", query.fts.clone().into()));
                }
            }
        }
        values.push((":limit", limit.into()));
        let mut rows = stmt.query(values.as_slice())?;
        // Only when a residual actually reads the text, like `inline_body`
        // above: a `from:`/`subject:` query reaches the same FTS shapes and
        // never looks at a body, and bodies are the one enormous column.
        // `FtsLookup` runs the caller's residual like any other shape;
        // without the body a word found only there judged an empty string,
        // and the message dropped out of the results.
        let mut body_stmt = (needs.body
            && matches!(
                shape,
                Shape::Fts | Shape::FtsDateDriven { .. } | Shape::FtsLookup { .. }
            ))
        .then(|| {
            self.conn
                .prepare_cached("SELECT body_text FROM message_text WHERE message_id = ?1")
        })
        .transpose()?;
        let mut visited = 0i64;
        while visited < limit {
            let Some(row) = rows.next()? else { break };
            walk.stats.scanned += 1;
            let id: i64 = row.get(0)?;
            if !walk.seen.insert(id) {
                continue;
            }
            let parent_id: i64 = row.get(12)?;
            let mut facts = row_to_facts(row, inline_body)?;
            if let Some(stmt) = body_stmt.as_mut() {
                // A message with no `message_text` row has no extracted text
                // — a store filled before the text was split out of
                // `messages`, or one whose raw copy yielded none. That is
                // empty text, not a failure: without `optional` the missing
                // row is an error that fails the whole query, so one such
                // message makes every text search in the store return
                // nothing. The index still carries the message (its sender
                // and subject are indexed separately), so it is exactly the
                // rows a search does find that ask for the body.
                facts.body_text = stmt
                    .query_row(params![id], |row| row.get::<_, Option<String>>(0))
                    .optional()?
                    .flatten()
                    .unwrap_or_default();
            }
            let stream_row = StreamRow { id, parent_id, facts };
            walk.stats.produced += 1;
            walk.stats.last_date = Some(stream_row.facts.date);
            if !(walk.filter)(&stream_row)? {
                continue;
            }
            if !visit(stream_row)? {
                return Ok(true);
            }
            visited += 1;
        }
        Ok(false)
    }

    /// Date of the `count`-th newest message (i64::MIN when the store holds
    /// fewer), bounding a date-driven scan to the newest `count` rows.
    fn window_cutoff(&self, count: i64) -> Result<i64, Box<dyn Error>> {
        let offset = count.saturating_sub(1).max(0);
        let cutoff = self
            .conn
            .query_row(
                "SELECT date FROM messages ORDER BY date DESC LIMIT 1 OFFSET ?1",
                params![offset],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(cutoff.unwrap_or(i64::MIN))
    }

    /// How many documents the query's text matches, capped at `cap`. The
    /// posting-list walk stops at `cap`, so this is cheap for dense words
    /// and near-free for rare ones.
    fn fts_match_count(
        &self,
        query: &SqlQuery,
        cap: i64,
    ) -> Result<i64, Box<dyn Error>> {
        let Some(match_expr) = &query.fts else {
            return Ok(0);
        };
        let found: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM (
                 SELECT 1 FROM messages_fts WHERE messages_fts MATCH ?1 LIMIT ?2
             )",
            params![match_expr, cap],
            |row| row.get(0),
        )?;
        Ok(found)
    }

    /// Tags and derived folders of one message, for residual predicates
    /// (`tag:`, `in:` below a `not`/`or`).
    pub fn load_row_state(&self, id: i64) -> Result<RowState, rusqlite::Error> {
        let mut tags = std::collections::BTreeSet::new();
        {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT tag FROM tags WHERE message_id = ?1 AND manual != 2",
                )?;
            for tag in stmt.query_map(params![id], |row| row.get::<_, String>(0))? {
                tags.insert(tag?);
            }
        }
        let mut folders = std::collections::BTreeSet::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT f.path FROM placements p JOIN folders f ON f.id = p.folder_id \
                 WHERE p.message_id = ?1",
            )?;
            for path in stmt.query_map(params![id], |row| row.get::<_, String>(0))? {
                folders.insert(path?);
            }
        }
        Ok((tags, folders))
    }

    /// [`EmailStore::load_row_state`] for many messages: two queries for the
    /// whole set instead of two per message.
    ///
    /// The display rules ask for this over every row the window has loaded,
    /// on every folder switch and every keystroke in the search box, so the
    /// per-message form was a few hundred round trips per restyle. Every id
    /// asked for is present in the answer, with empty sets when the message
    /// has no tags and no derived folders.
    pub fn load_row_states(
        &self,
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, RowState>, rusqlite::Error> {
        let mut out: std::collections::HashMap<i64, RowState> = ids
            .iter()
            .map(|id| (*id, (Default::default(), Default::default())))
            .collect();
        // Chunked because every id is a bound parameter and SQLite caps how
        // many one statement may carry.
        for_chunks(ids, 500, |chunk, slots| {
            let params = rusqlite::params_from_iter(chunk.iter());
            let mut stmt = self.conn.prepare_cached(&format!(
                "SELECT message_id, tag FROM tags \
                 WHERE message_id IN ({slots}) AND manual != 2"
            ))?;
            let mut rows = stmt.query(params)?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                if let Some((tags, _)) = out.get_mut(&id) {
                    tags.insert(row.get::<_, String>(1)?);
                }
            }

            let params = rusqlite::params_from_iter(chunk.iter());
            let mut stmt = self.conn.prepare_cached(&format!(
                "SELECT p.message_id, f.path FROM placements p \
                 JOIN folders f ON f.id = p.folder_id \
                 WHERE p.message_id IN ({slots})"
            ))?;
            let mut rows = stmt.query(params)?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                if let Some((_, folders)) = out.get_mut(&id) {
                    folders.insert(row.get::<_, String>(1)?);
                }
            }
            Ok::<(), rusqlite::Error>(())
        })?;
        Ok(out)
    }

    /// All headers of one message, for residual header-field predicates.
    /// The messages carrying header `name` with a value `keep` accepts, in
    /// id order: one pass over the by-name index, which covers the read.
    pub fn messages_with_header(
        &self,
        name: &str,
        keep: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Vec<i64>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT message_id, value FROM headers WHERE name = ?1")?;
        let mut rows = stmt.query(params![name])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let value = row.get_ref(1)?;
            let text = value.as_str().map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(1, value.data_type(), Box::new(error))
            })?;
            if keep(text) {
                ids.push(row.get::<_, i64>(0)?);
            }
        }
        ids.dedup();
        Ok(ids)
    }

    pub fn load_row_headers(&self, id: i64) -> Result<Vec<(String, String)>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT name, value FROM headers WHERE message_id = ?1")?;
        let rows = stmt
            .query_map(params![id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One message's manual tags — the derived state classification is
    /// allowed to see (its own output from earlier runs is not).
    pub fn load_row_manual_tags(
        &self,
        id: i64,
    ) -> Result<std::collections::BTreeSet<String>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT tag FROM tags WHERE message_id = ?1 AND manual = 1")?;
        let rows = stmt
            .query_map(params![id], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// One message's manual tag edits: the tags the user added, and the
    /// tags the user took off. What the tag line is opened on.
    pub fn load_row_manual_tag_edits(
        &self,
        id: i64,
    ) -> Result<(Vec<String>, Vec<String>), rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT tag, manual FROM tags \
             WHERE message_id = ?1 AND manual != 0 ORDER BY tag",
        )?;
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for row in stmt.query_map(params![id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (tag, manual) = row?;
            if manual == 2 {
                removed.push(tag);
            } else {
                added.push(tag);
            }
        }
        Ok((added, removed))
    }

    /// Thread ids (`COALESCE(thread_id, id)`) for a set of message ids, for
    /// grouping already-listed rows into conversations.
    pub fn thread_ids_of(
        &self,
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, i64>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT COALESCE(thread_id, id) FROM messages WHERE id = ?1")?;
        let mut out = std::collections::HashMap::with_capacity(ids.len());
        for &id in ids {
            out.insert(id, stmt.query_row(params![id], |row| row.get(0))?);
        }
        Ok(out)
    }
}

/// Whether any structural filter is layered onto the text terms — those
/// lower the effective match density inside a recency window.
fn query_has_structural_filters(query: &SqlQuery) -> bool {
    query.account.is_some()
        || query.folder.is_some()
        || query.tag.is_some()
        || query.seen.is_some()
        || query.flagged.is_some()
        || query.flag_color.is_some()
        || query.answered.is_some()
        || query.draft.is_some()
        || query.size.lo.is_some()
        || query.size.hi.is_some()
        || query.age.lo.is_some()
        || query.age.hi.is_some()
        || query.date.lo.is_some()
        || query.date.hi.is_some()
        || query.today
        || query.has_attachment.is_some()
        || query.thread.is_some()
}

/// Derived state of one message: its tags and its derived folders.
pub type RowState = (
    std::collections::BTreeSet<String>,
    std::collections::BTreeSet<String>,
);

/// One shape run's bookkeeping: rows pulled, rows produced (deduplicated,
/// filter input), and the date of the last row produced — the keyset
/// continuation point.
#[derive(Debug, Default)]
struct WalkStats {
    scanned: i64,
    produced: i64,
    last_date: Option<i64>,
}

/// The per-run state a shape walk carries: the caller's exact residual
/// filter, the cross-pass dedupe set, and the run's stats.
struct Walk<'a> {
    seen: std::collections::HashSet<i64>,
    filter: &'a mut dyn FnMut(&StreamRow) -> Result<bool, rusqlite::Error>,
    stats: WalkStats,
}

impl<'a> Walk<'a> {
    fn new(filter: &'a mut dyn FnMut(&StreamRow) -> Result<bool, rusqlite::Error>) -> Self {
        Walk { seen: Default::default(), filter, stats: WalkStats::default() }
    }
}

/// Which SQL shape executes a query.
#[derive(Debug, Clone)]
enum Shape {
    /// FTS5 vocabulary scan joined back to `messages`.
    Fts,
    /// `messages` walked newest-first between `window` and `below` with a
    /// per-row FTS point probe (one recency slice of the dense-match walk).
    FtsDateDriven { window: i64, below: i64 },
    /// `messages` walked newest-first with membership in a materialized
    /// FTS docid set, continuing at or below `below` (keyset pagination
    /// after [`Shape::FtsDateDriven`] ran out of window).
    FtsLookup { below: i64 },
    /// Whole-`messages` scan in date order.
    Plain,
    /// One server folder's index range scan: both index prefixes are fixed
    /// equalities, so the scan is a pure `(account, imap_folder, date
    /// DESC)` index walk.
    Server(String, String),
    /// Folder scan without an account (only the account-less `list_folder`);
    /// cannot use the folder index, so it degrades to a filtered scan.
    ServerAny(String),
    /// One derived folder's placements-driven scan (a folder-tree view arm).
    Placement(String),
    /// The rows [`SqlQuery::ids`] names, looked up by primary key, with
    /// every other slot and the text match applied to them.
    Ids,
}

/// The folder arms for one folder view: server-folder scans (with their
/// account), derived-folder placements, and whether the folder itself was
/// registered anywhere (when not, the caller adds an unindexed fallback
/// arm).
type FolderArms = (Vec<ServerArm>, Vec<String>, bool);

/// One server-folder arm: the account that registered the folder.
#[derive(Debug, Clone)]
struct ServerArm {
    account: String,
    path: String,
}

/// Column list shared by every query shape. `body_text` is appended by the
/// body-needing variant. Column order is read by [`row_to_facts`].
const BASE_COLS: &str = "m.id, m.date, m.account, m.imap_folder, m.from_name, \
     m.from_addr, m.to_addrs, m.cc_addrs, m.subject, m.flags, m.size_bytes, \
     COALESCE(m.thread_id, m.id), COALESCE(m.parent_id, 0)";

/// [`BASE_COLS`] restricted to what the covering list indexes carry, for
/// [`ResidualNeeds::list_columns`] scans. Same column count and
/// order — `to_addrs` and `cc_addrs` are the ones the indexes do not carry,
/// so they are filled with placeholders rather than dropped, and
/// [`row_to_facts`] reads the row unchanged.
const LIST_COLS: &str = "m.id, m.date, m.account, m.imap_folder, m.from_name, \
     m.from_addr, '', '', m.subject, m.flags, m.size_bytes, \
     COALESCE(m.thread_id, m.id), COALESCE(m.parent_id, 0)";

/// Optional structural filters, bound by name. Every slot is NULL = off.
/// Ranges are encoded as exclusive/inclusive bounds so any comparison
/// operator combination intersects correctly. Statements stay static: only
/// parameter values vary.
const SLOT_FILTERS: &str = "\
 AND (:account IS NULL OR m.account = :account) \
 AND (:tag IS NULL OR EXISTS (SELECT 1 FROM tags t WHERE t.message_id = m.id AND t.tag = :tag AND t.manual != 2)) \
 AND (:seen IS NULL OR ((m.flags & 1) != 0) = (:seen != 0)) \
 AND (:flagged IS NULL OR ((m.flags & 4) != 0) = (:flagged != 0)) \
 AND (:flag_color IS NULL OR ((m.flags >> 8) & 15) = :flag_color) \
 AND (:answered IS NULL OR ((m.flags & 2) != 0) = (:answered != 0)) \
 AND (:draft IS NULL OR ((m.flags & 8) != 0) = (:draft != 0)) \
 AND (:size_lo IS NULL OR m.size_bytes > :size_lo OR (:size_lo_incl != 0 AND m.size_bytes = :size_lo)) \
 AND (:size_hi IS NULL OR m.size_bytes < :size_hi OR (:size_hi_incl != 0 AND m.size_bytes = :size_hi)) \
 AND (:age_lo IS NULL OR :now - m.date > :age_lo OR (:age_lo_incl != 0 AND :now - m.date = :age_lo)) \
 AND (:age_hi IS NULL OR :now - m.date < :age_hi OR (:age_hi_incl != 0 AND :now - m.date = :age_hi)) \
 AND (:date_lo IS NULL OR m.date > :date_lo OR (:date_lo_incl != 0 AND m.date = :date_lo)) \
 AND (:date_hi IS NULL OR m.date < :date_hi OR (:date_hi_incl != 0 AND m.date = :date_hi)) \
 AND (:attachment IS NULL OR :attachment = (EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id))) \
 AND (:thread IS NULL OR COALESCE(m.thread_id, m.id) = :thread)";

/// The exact-folder slot (`in:`/`folder:` predicates), used by the FTS and
/// plain shapes only; folder-tree arms express the folder as their driver.
const FOLDER_SLOT: &str = "\
 AND (:folder IS NULL OR (m.imap_folder = :folder OR EXISTS ( \
     SELECT 1 FROM placements pl JOIN folders fo ON fo.id = pl.folder_id \
     WHERE pl.message_id = m.id AND fo.path = :folder)))";

/// Slot filters for the server-folder arm shapes: the account and folder
/// are fixed equalities in those statements, so their optional slots are
/// absent (a `NULL`-able slot beside them would defeat the index).
const ARM_FILTERS: &str = "\
 AND (:seen IS NULL OR ((m.flags & 1) != 0) = (:seen != 0)) \
 AND (:flagged IS NULL OR ((m.flags & 4) != 0) = (:flagged != 0)) \
 AND (:flag_color IS NULL OR ((m.flags >> 8) & 15) = :flag_color) \
 AND (:answered IS NULL OR ((m.flags & 2) != 0) = (:answered != 0)) \
 AND (:draft IS NULL OR ((m.flags & 8) != 0) = (:draft != 0)) \
 AND (:size_lo IS NULL OR m.size_bytes > :size_lo OR (:size_lo_incl != 0 AND m.size_bytes = :size_lo)) \
 AND (:size_hi IS NULL OR m.size_bytes < :size_hi OR (:size_hi_incl != 0 AND m.size_bytes = :size_hi)) \
 AND (:age_lo IS NULL OR :now - m.date > :age_lo OR (:age_lo_incl != 0 AND :now - m.date = :age_lo)) \
 AND (:age_hi IS NULL OR :now - m.date < :age_hi OR (:age_hi_incl != 0 AND :now - m.date = :age_hi)) \
 AND (:date_lo IS NULL OR m.date > :date_lo OR (:date_lo_incl != 0 AND m.date = :date_lo)) \
 AND (:date_hi IS NULL OR m.date < :date_hi OR (:date_hi_incl != 0 AND m.date = :date_hi)) \
 AND (:attachment IS NULL OR :attachment = (EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id))) \
 AND (:tag IS NULL OR EXISTS (SELECT 1 FROM tags t WHERE t.message_id = m.id AND t.tag = :tag AND t.manual != 2)) \
 AND (:thread IS NULL OR COALESCE(m.thread_id, m.id) = :thread)";

/// Slot filters for the placements-driven arm: same as [`ARM_FILTERS`] plus
/// the optional account. The scan is driven from the folder path through
/// placements to the message row, so a filtered account costs no index.
const PLACEMENT_FILTERS: &str = "\
 AND (:account IS NULL OR m.account = :account) \
 AND (:seen IS NULL OR ((m.flags & 1) != 0) = (:seen != 0)) \
 AND (:flagged IS NULL OR ((m.flags & 4) != 0) = (:flagged != 0)) \
 AND (:flag_color IS NULL OR ((m.flags >> 8) & 15) = :flag_color) \
 AND (:answered IS NULL OR ((m.flags & 2) != 0) = (:answered != 0)) \
 AND (:draft IS NULL OR ((m.flags & 8) != 0) = (:draft != 0)) \
 AND (:size_lo IS NULL OR m.size_bytes > :size_lo OR (:size_lo_incl != 0 AND m.size_bytes = :size_lo)) \
 AND (:size_hi IS NULL OR m.size_bytes < :size_hi OR (:size_hi_incl != 0 AND m.size_bytes = :size_hi)) \
 AND (:age_lo IS NULL OR :now - m.date > :age_lo OR (:age_lo_incl != 0 AND :now - m.date = :age_lo)) \
 AND (:age_hi IS NULL OR :now - m.date < :age_hi OR (:age_hi_incl != 0 AND :now - m.date = :age_hi)) \
 AND (:date_lo IS NULL OR m.date > :date_lo OR (:date_lo_incl != 0 AND m.date = :date_lo)) \
 AND (:date_hi IS NULL OR m.date < :date_hi OR (:date_hi_incl != 0 AND m.date = :date_hi)) \
 AND (:attachment IS NULL OR :attachment = (EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id))) \
 AND (:tag IS NULL OR EXISTS (SELECT 1 FROM tags t WHERE t.message_id = m.id AND t.tag = :tag AND t.manual != 2)) \
 AND (:thread IS NULL OR COALESCE(m.thread_id, m.id) = :thread)";

/// One streamed candidate: row id plus the facts the residual needs.
/// `parent_id` rides alongside rather than inside the facts: the reply link
/// is display structure, not something rules match on.
#[derive(Clone)]
pub struct StreamRow {
    pub id: i64,
    pub parent_id: i64,
    pub facts: crate::rules::rules_engine::eval::MessageFacts,
}

impl StreamRow {
    pub(super) fn into_listed_row(self) -> ListedRow {
        ListedRow {
            id: self.id,
            date: self.facts.date,
            from_name: (!self.facts.from_name.is_empty()).then(|| self.facts.from_name.clone()),
            from_addr: self.facts.from_addr.clone(),
            subject: self.facts.subject.clone(),
            unread: !self.facts.seen,
            flagged: self.facts.flagged,
            flag_color: self.facts.flag_color,
            thread_id: self.facts.thread_id,
            parent_id: self.parent_id,
            folder: self.facts.server_folder.clone(),
            has_attachment: false,
            note: None,
        }
    }
}

/// Builds the named-parameter bindings for [`ARM_FILTERS`] (no account or
/// folder slots — those are fixed equalities in the arm statements).
fn arm_slot_values(
    query: &SqlQuery,
    now: i64,
) -> Vec<(&'static str, rusqlite::types::Value)> {
    let mut values = slot_values(query, now);
    values.retain(|(name, _)| *name != ":account" && *name != ":folder");
    values
}

/// Builds the named-parameter bindings for [`SLOT_FILTERS`].
fn slot_values(
    query: &SqlQuery,
    now: i64,
) -> Vec<(&'static str, rusqlite::types::Value)> {
    use rusqlite::types::Value;
    let flag = |v: Option<bool>| v.map(|b| Value::Integer(b as i64));
    let bounds = |b: &Bounds| {
        (
            b.lo.map(Value::Integer),
            Some(Value::Integer(b.lo_inclusive as i64)),
            b.hi.map(Value::Integer),
            Some(Value::Integer(b.hi_inclusive as i64)),
        )
    };
    let (size_lo, size_lo_i, size_hi, size_hi_i) = bounds(&query.size);
    let (age_lo, age_lo_i, age_hi, age_hi_i) = bounds(&query.age);
    let mut date = query.date;
    if query.today {
        let (start, end) = crate::rules::rules_engine::local_day(now);
        date.absorb(CmpOp::Ge, start);
        date.absorb(CmpOp::Lt, end);
    }
    let (date_lo, date_lo_i, date_hi, date_hi_i) = bounds(&date);
    let text = |v: &Option<String>| {
        v.clone().map(Value::Text).unwrap_or(Value::Null)
    };
    vec![
        (":account", query.account.clone().map(Value::Text)),
        (":tag", Some(text(&query.tag))),
        (":folder", Some(text(&query.folder))),
        (":seen", flag(query.seen)),
        (":flagged", flag(query.flagged)),
        (":flag_color", query.flag_color.map(|color| Value::Integer(color as i64))),
        (":answered", flag(query.answered)),
        (":draft", flag(query.draft)),
        (":size_lo", size_lo),
        (":size_lo_incl", size_lo_i),
        (":size_hi", size_hi),
        (":size_hi_incl", size_hi_i),
        (":now", Some(Value::Integer(now))),
        (":age_lo", age_lo),
        (":age_lo_incl", age_lo_i),
        (":age_hi", age_hi),
        (":age_hi_incl", age_hi_i),
        (":date_lo", date_lo),
        (":date_lo_incl", date_lo_i),
        (":date_hi", date_hi),
        (":date_hi_incl", date_hi_i),
        (":attachment", flag(query.has_attachment)),
        (":thread", query.thread.map(Value::Integer)),
    ]
    .into_iter()
    .map(|(name, value)| (name, value.unwrap_or(Value::Null)))
    .collect()
}
