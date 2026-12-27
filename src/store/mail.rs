use super::Store;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub milestone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub parent: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Recipient {
    pub identity: Identity,
    pub relay: Option<Identity>,
}

impl Recipient {
    fn route(&self) -> &Identity {
        self.relay.as_ref().unwrap_or(&self.identity)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Question,
    Reply,
    Finding,
    Decision,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Outgoing {
    pub key: String,
    pub round: i64,
    pub sender: Identity,
    pub recipients: Vec<Recipient>,
    pub kind: Kind,
    pub text: String,
    pub reply_to: Option<String>,
    pub source_turn: Option<String>,
}

impl Outgoing {
    fn without_worker_labels(mut self) -> Self {
        self.sender.worker = None;
        for recipient in &mut self.recipients {
            recipient.identity.worker = None;
            if let Some(relay) = &mut recipient.relay {
                relay.worker = None;
            }
        }
        self
    }

    pub fn id(&self) -> String {
        let mut hash = Sha256::new();
        hash.update((self.sender.id.len() as u64).to_be_bytes());
        hash.update(&self.sender.id);
        hash.update(&self.key);
        hex::encode(hash.finalize())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Queued,
    Included,
    Presented,
    Acknowledged,
    Uncertain,
    Closed,
}

impl DeliveryState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Included => "included",
            Self::Presented => "presented",
            Self::Acknowledged => "acknowledged",
            Self::Uncertain => "uncertain",
            Self::Closed => "closed",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Change {
    Send(Outgoing),
    Receipt {
        message: String,
        recipient: String,
        state: DeliveryState,
        turn: Option<String>,
    },
    Close {
        recipient: String,
        round: i64,
    },
    CloseRound {
        round: i64,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Delivery {
    pub identity: Identity,
    pub relay: Option<Identity>,
    pub state: DeliveryState,
    pub at: Option<i64>,
    pub turn: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub id: String,
    pub round: i64,
    pub sequence: i64,
    pub sender: Identity,
    pub recipients: Vec<Delivery>,
    pub kind: Kind,
    pub text: String,
    pub reply_to: Option<String>,
    pub reply_author: Option<Identity>,
    pub source_turn: Option<String>,
    pub at: i64,
    pub replies: i64,
}

pub(super) fn create_tables(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mail_messages (
            run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
            id TEXT NOT NULL,
            sequence INTEGER NOT NULL,
            round INTEGER NOT NULL,
            sender TEXT NOT NULL,
            sender_milestone TEXT,
            reply_to TEXT,
            root TEXT,
            at INTEGER NOT NULL,
            body BLOB NOT NULL,
            PRIMARY KEY(run_id, id),
            UNIQUE(run_id, sequence)
        );
        CREATE INDEX IF NOT EXISTS mail_senders ON mail_messages(run_id, sender, sequence);
        CREATE INDEX IF NOT EXISTS mail_sender_milestones ON mail_messages(run_id, sender_milestone, sequence);
        CREATE INDEX IF NOT EXISTS mail_rounds ON mail_messages(run_id, round, sequence);
        CREATE INDEX IF NOT EXISTS mail_threads ON mail_messages(run_id, root, sequence);
        CREATE INDEX IF NOT EXISTS mail_replies ON mail_messages(run_id, reply_to);
        CREATE TABLE IF NOT EXISTS mail_deliveries (
            run_id TEXT NOT NULL,
            message TEXT NOT NULL,
            position INTEGER NOT NULL,
            round INTEGER NOT NULL,
            identity TEXT NOT NULL,
            route TEXT NOT NULL,
            milestone TEXT,
            route_milestone TEXT,
            state TEXT NOT NULL,
            at INTEGER,
            turn TEXT,
            body BLOB NOT NULL,
            PRIMARY KEY(run_id, message, position),
            UNIQUE(run_id, message, identity),
            FOREIGN KEY(run_id, message) REFERENCES mail_messages(run_id, id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS mail_deliveries_identity ON mail_deliveries(run_id, identity, message);
        CREATE INDEX IF NOT EXISTS mail_deliveries_route ON mail_deliveries(run_id, route, message);
        CREATE INDEX IF NOT EXISTS mail_deliveries_milestone ON mail_deliveries(run_id, milestone, message);
        CREATE INDEX IF NOT EXISTS mail_relay_milestone ON mail_deliveries(run_id, route_milestone, message);
        CREATE INDEX IF NOT EXISTS mail_pending ON mail_deliveries(run_id, route, round, message) WHERE state='queued';
        CREATE TABLE IF NOT EXISTS mail_people (
            run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
            id TEXT NOT NULL,
            body BLOB NOT NULL,
            PRIMARY KEY(run_id, id)
        );",
    )?;
    Ok(())
}

fn max_sequence(conn: &Connection, run: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT coalesce(max(sequence),0) FROM mail_messages WHERE run_id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub(super) fn apply(tx: &Transaction, run: &str, changes: &[Change]) -> Result<bool> {
    let mut changed = false;
    let at = jiff::Timestamp::now().as_millisecond();
    for change in changes {
        changed |= match change {
            Change::Send(outgoing) => send(tx, run, outgoing, at)?,
            Change::Receipt {
                message,
                recipient,
                state,
                turn,
            } => receipt(tx, run, message, recipient, *state, turn.as_deref(), at)?,
            Change::Close { recipient, round } => close(tx, run, *round, Some(recipient), at)?,
            Change::CloseRound { round } => close(tx, run, *round, None, at)?,
        };
    }
    Ok(changed)
}

fn save_person(tx: &Transaction, run: &str, person: &Identity) -> Result<()> {
    tx.execute(
        "INSERT INTO mail_people VALUES (?,?,?) ON CONFLICT(run_id,id) DO UPDATE SET body=excluded.body",
        params![run, person.id, serde_json::to_vec(person)?],
    )?;
    Ok(())
}

fn send(tx: &Transaction, run: &str, outgoing: &Outgoing, at: i64) -> Result<bool> {
    let id = outgoing.id();
    let body = serde_json::to_vec(outgoing)?;
    let previous: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM mail_messages WHERE run_id=? AND id=?",
            params![run, id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(previous) = previous {
        ensure!(
            previous == body
                || serde_json::from_slice::<Outgoing>(&previous)?.without_worker_labels()
                    == outgoing.clone().without_worker_labels(),
            "mail retry key already used with different content"
        );
        return Ok(false);
    }
    ensure!(
        !outgoing.key.is_empty()
            && outgoing.key.len() <= 256
            && !outgoing.sender.id.is_empty()
            && !outgoing.text.trim().is_empty()
            && outgoing.text.len() <= 24_000,
        "invalid mail sender, key, or message size"
    );
    ensure!(
        !outgoing.recipients.is_empty() && outgoing.recipients.len() <= 64,
        "select up to 64 message recipients"
    );
    let mut seen = HashSet::new();
    for target in &outgoing.recipients {
        ensure!(
            !target.identity.id.is_empty()
                && !target.route().id.is_empty()
                && seen.insert(&target.identity.id),
            "empty or duplicate message recipient"
        );
    }
    let root = outgoing
        .reply_to
        .as_ref()
        .map(|parent| {
            tx.query_row(
                "SELECT coalesce(root,id) FROM mail_messages WHERE run_id=? AND id=?",
                params![run, parent],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .context("referenced message not found")
        })
        .transpose()?;
    let sequence = max_sequence(tx, run)?
        .checked_add(1)
        .context("mail sequence overflow")?;
    tx.execute(
        "INSERT INTO mail_messages VALUES (?,?,?,?,?,?,?,?,?,?)",
        params![
            run,
            id,
            sequence,
            outgoing.round,
            outgoing.sender.id,
            outgoing.sender.milestone,
            outgoing.reply_to,
            root,
            at,
            body
        ],
    )?;
    save_person(tx, run, &outgoing.sender)?;
    for (position, target) in outgoing.recipients.iter().enumerate() {
        tx.execute(
            "INSERT INTO mail_deliveries VALUES (?,?,?,?,?,?,?,?,'queued',?,NULL,?)",
            params![
                run,
                id,
                i64::try_from(position)?,
                outgoing.round,
                target.identity.id,
                target.route().id,
                target.identity.milestone,
                target.route().milestone,
                at,
                serde_json::to_vec(target)?
            ],
        )?;
        save_person(tx, run, &target.identity)?;
        if let Some(relay) = &target.relay {
            save_person(tx, run, relay)?;
        }
    }
    Ok(true)
}

fn receipt(
    tx: &Transaction,
    run: &str,
    message: &str,
    recipient: &str,
    state: DeliveryState,
    turn: Option<&str>,
    at: i64,
) -> Result<bool> {
    let update = match state {
        DeliveryState::Queued => "state IN ('included','uncertain') AND turn IS ?5",
        DeliveryState::Included => "state='queued'",
        DeliveryState::Presented => "state IN ('queued','included','uncertain')",
        DeliveryState::Acknowledged => "state IN ('queued','included','presented','uncertain')",
        DeliveryState::Uncertain => "state='queued' OR (state='included' AND turn IS ?5)",
        DeliveryState::Closed => "state='queued'",
    };
    let count = tx.execute(
        &format!("UPDATE mail_deliveries SET state=?3, at=?4, turn=CASE WHEN ?3='queued' THEN NULL ELSE ?5 END
            WHERE run_id=?1 AND message=?2 AND route=?6 AND ({update})"),
        params![run,message,state.as_str(),at,turn,recipient],
    )?;
    Ok(count > 0)
}

fn close(
    tx: &Transaction,
    run: &str,
    round: i64,
    recipient: Option<&str>,
    at: i64,
) -> Result<bool> {
    Ok(tx.execute(
        "UPDATE mail_deliveries SET state='closed', at=?1
         WHERE run_id=?2 AND round=?3 AND state='queued'
         AND (?4 IS NULL OR route=?4 OR identity=?4)",
        params![at, run, round, recipient],
    )? > 0)
}

fn load_messages(conn: &Transaction<'_>, run: &str, ids: &[String]) -> Result<Vec<Message>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // Start both indexed lookups from the requested IDs. Without CROSS JOIN,
    // SQLite can scan the entire run. Separate reads avoid copying the full
    // message for each recipient. Array positions preserve repeated IDs.
    let requested = serde_json::to_string(ids)?;
    let mut messages = Vec::with_capacity(ids.len());
    let mut statement = conn.prepare_cached(
        "SELECT m.id, m.sequence, m.at, m.body,
            (SELECT count(*) FROM mail_messages child WHERE child.run_id=m.run_id AND child.reply_to=m.id),
            parent.body
         FROM json_each(?2) wanted
         CROSS JOIN mail_messages m ON m.run_id=?1 AND m.id=wanted.value
         LEFT JOIN mail_messages parent ON parent.run_id=m.run_id AND parent.id=m.reply_to
         ORDER BY wanted.key",
    )?;
    let mut rows = statement.query(params![run, requested])?;
    while let Some(row) = rows.next()? {
        let outgoing: Outgoing = serde_json::from_slice(row.get_ref(3)?.as_blob()?)?;
        let reply_author = row
            .get::<_, Option<Vec<u8>>>(5)?
            .map(|body| serde_json::from_slice::<Outgoing>(&body).map(|parent| parent.sender))
            .transpose()?;
        messages.push(Message {
            id: row.get(0)?,
            sequence: row.get(1)?,
            at: row.get(2)?,
            replies: row.get(4)?,
            round: outgoing.round,
            sender: outgoing.sender,
            recipients: Vec::with_capacity(outgoing.recipients.len()),
            kind: outgoing.kind,
            text: outgoing.text,
            reply_to: outgoing.reply_to,
            reply_author,
            source_turn: outgoing.source_turn,
        });
    }
    ensure!(messages.len() == ids.len(), "message not found");
    let mut statement = conn.prepare_cached(
        "SELECT wanted.key, d.body, d.state, d.at, d.turn
         FROM json_each(?2) wanted
         CROSS JOIN mail_deliveries d ON d.run_id=?1 AND d.message=wanted.value
         ORDER BY wanted.key, d.position",
    )?;
    let mut rows = statement.query(params![run, requested])?;
    while let Some(row) = rows.next()? {
        let index = usize::try_from(row.get::<_, i64>(0)?)?;
        let message = messages
            .get_mut(index)
            .context("invalid delivery position")?;
        let recipient: Recipient = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
        message.recipients.push(Delivery {
            identity: recipient.identity,
            relay: recipient.relay,
            state: serde_json::from_value(Value::String(row.get(2)?))?,
            at: row.get(3)?,
            turn: row.get(4)?,
        });
    }
    Ok(messages)
}

fn load_message(conn: &Transaction<'_>, run: &str, id: &str) -> Result<Message> {
    load_messages(conn, run, &[id.to_owned()])?
        .pop()
        .context("message not found")
}

fn inbox<'a>(
    conn: &Transaction<'_>,
    recipient: &str,
    page: InboxPage<'a>,
    unread: bool,
) -> Result<Vec<Message>> {
    let states = if unread {
        "state IN ('queued','included','presented','uncertain')"
    } else {
        "state='queued'"
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT DISTINCT m.id, m.sequence FROM mail_deliveries d
         JOIN mail_messages m ON m.run_id=d.run_id AND m.id=d.message
         WHERE d.run_id=?1 AND d.route=?2 AND d.round=?3
           AND m.sequence>?4 AND m.sequence<=?5 AND d.{states}
         ORDER BY m.sequence LIMIT ?6",
    ))?;
    let ids = stmt
        .query_map(
            params![
                page.run,
                recipient,
                page.round,
                page.after,
                page.through,
                i64::try_from(page.limit.min(100))?
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    load_messages(conn, page.run, &ids)
}

struct InboxPage<'a> {
    run: &'a str,
    round: i64,
    after: i64,
    through: i64,
    limit: usize,
}

pub(super) fn linked_reply(
    conn: &Connection,
    run: &str,
    id: &str,
    sender_address: &str,
) -> Result<Option<(String, String)>> {
    Ok(conn.query_row(
            "SELECT reply.id, json_extract(cast(reply.body as text),'$.text') FROM mail_messages reply
             JOIN mail_messages original ON original.run_id=reply.run_id AND original.id=reply.reply_to
             JOIN mail_deliveries d ON d.run_id=reply.run_id AND d.message=reply.id AND d.route=original.sender
             WHERE original.run_id=?1 AND original.id=?2 AND reply.sender=?3
               AND json_extract(cast(reply.body as text),'$.kind')='reply'
             ORDER BY reply.sequence LIMIT 1",
            params![run, id, sender_address],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
}

impl Store {
    pub fn mail_message(&self, run: &str, id: &str) -> Result<Message> {
        load_message(&self.lock()?.conn.transaction()?, run, id)
    }

    pub fn mail_max_sequence(&self, run: &str) -> Result<i64> {
        max_sequence(&self.lock()?.conn, run)
    }

    pub fn mail_reply(&self, run: &str, id: &str, sender_address: &str) -> Result<Option<String>> {
        Ok(linked_reply(&self.lock()?.conn, run, id, sender_address)?.map(|(id, _)| id))
    }

    pub fn mail_pending(
        &self,
        run: &str,
        recipient: &str,
        round: i64,
        limit: usize,
    ) -> Result<Vec<Message>> {
        inbox(
            &self.lock()?.conn.transaction()?,
            recipient,
            InboxPage {
                run,
                round,
                after: 0,
                through: i64::MAX,
                limit,
            },
            false,
        )
    }

    pub fn mail_unread(
        &self,
        run: &str,
        recipient: &str,
        round: i64,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Message>> {
        inbox(
            &self.lock()?.conn.transaction()?,
            recipient,
            InboxPage {
                run,
                round,
                after,
                through,
                limit,
            },
            true,
        )
    }

    pub fn mail_wake_ids(
        &self,
        run: &str,
        recipient: &str,
        round: i64,
        known: &[&str],
        limit: usize,
    ) -> Result<Vec<String>> {
        let db = self.lock()?;
        let mut stmt = db.conn.prepare_cached(
            "SELECT DISTINCT m.id, m.sequence FROM mail_deliveries d
             JOIN mail_messages m ON m.run_id=d.run_id AND m.id=d.message
             WHERE d.run_id=?1 AND d.route=?2 AND d.round=?3 AND d.state='queued'
               AND m.id NOT IN (SELECT value FROM json_each(?4))
             ORDER BY m.sequence LIMIT ?5",
        )?;
        Ok(stmt
            .query_map(
                params![
                    run,
                    recipient,
                    round,
                    serde_json::to_string(known)?,
                    i64::try_from(limit)?
                ],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn mail_pending_runs(&self) -> Result<Vec<String>> {
        let db = self.lock()?;
        let mut stmt = db.conn.prepare_cached(
            "SELECT DISTINCT d.run_id FROM mail_deliveries d JOIN runs r ON r.id=d.run_id
             WHERE d.state='queued' AND json_extract(r.body,'$.state') NOT IN ('landed','stopped')
               AND d.round=coalesce(json_extract(r.body,'$.round'),0)
             ORDER BY d.run_id",
        )?;
        Ok(stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
struct Filter {
    agent_a: Option<String>,
    agent_b: Option<String>,
    participant: Option<String>,
    milestone: Option<String>,
    round: Option<i64>,
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    run: String,
    thread: Option<String>,
    filter: Filter,
    through: i64,
    before: i64,
}

#[derive(Default)]
struct Query {
    filter: Filter,
    before: Option<String>,
    ids: Vec<String>,
}

fn query(raw: &str) -> Result<Query> {
    let mut result = Query::default();
    for (key, value) in
        url::form_urlencoded::parse(raw.as_bytes()).filter(|(_, value)| !value.is_empty())
    {
        ensure!(value.len() <= 8192, "invalid message query");
        match key.as_ref() {
            "agent_a" => result.filter.agent_a = Some(value.into_owned()),
            "agent_b" => result.filter.agent_b = Some(value.into_owned()),
            "participant" => result.filter.participant = Some(value.into_owned()),
            "milestone" => result.filter.milestone = Some(value.into_owned()),
            "round" => result.filter.round = Some(value.parse().context("invalid message round")?),
            "before" => result.before = Some(value.into_owned()),
            "ids" => result.ids.extend(value.split(',').map(str::to_owned)),
            "id" => result.ids.push(value.into_owned()),
            _ => (),
        }
    }
    ensure!(
        result.filter.agent_a.is_some() == result.filter.agent_b.is_some(),
        "select both agents"
    );
    ensure!(result.ids.len() <= 100, "select up to 100 messages");
    ensure!(
        result.ids.is_empty() || result.before.is_none(),
        "message IDs cannot use a history cursor"
    );
    Ok(result)
}

fn revision(conn: &Connection, run: &str) -> Result<i64> {
    conn.query_row(
        "SELECT coalesce(json_extract(body,'$.mail_revision'),0) FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )
    .optional()?
    .context("run not found")
}

fn thread_root(conn: &Connection, run: &str, id: &str) -> Result<String> {
    conn.query_row(
        "SELECT coalesce(root,id) FROM mail_messages WHERE run_id=? AND id=?",
        params![run, id],
        |row| row.get(0),
    )
    .optional()?
    .context("message not found")
}

const MAIL_PAIRS: &str = "WITH owners AS (
                 SELECT 'milestone:' || json_extract(task.value,'$.id') AS mailbox,
                        json_extract(task.value,'$.worker') AS worker
                   FROM runs, json_each(runs.body,'$.tasks') task WHERE runs.id=?1
             ), exchanges AS (
                 SELECT m.id, m.sequence, m.sender, d.identity AS recipient,
                        coalesce(json_extract(m.body,'$.sender.worker'),s.worker) AS sender_worker,
                        coalesce(json_extract(d.body,'$.identity.worker'),r.worker) AS recipient_worker,
                        json_extract(m.body,'$.sender.name') AS sender_name,
                        json_extract(d.body,'$.identity.name') AS recipient_name
                 FROM mail_messages m JOIN mail_deliveries d ON d.run_id=m.run_id AND d.message=m.id
                 LEFT JOIN owners s ON s.mailbox=m.sender LEFT JOIN owners r ON r.mailbox=d.identity
                 WHERE m.run_id=?1
             ), pairs AS (
                 SELECT id,sequence,coalesce('worker:' || sender_worker,sender) AS from_agent,
                        coalesce('worker:' || recipient_worker,recipient) AS to_agent,
                        coalesce(sender_worker,sender_name) AS from_name,
                        coalesce(recipient_worker,recipient_name) AS to_name FROM exchanges
             )";

const PAGE_SIZE: usize = 30;

impl Store {
    pub fn mail_connections(&self, run: &str) -> Result<Value> {
        let db = self.lock()?;
        revision(&db.conn, run)?;
        // The sequence is unique per run. SQLite's single MAX picks its
        // corresponding message ID for drill-down, including multicast mail.
        let mut query = db.conn.prepare_cached(
            &format!("{MAIL_PAIRS} SELECT from_agent,to_agent,COUNT(DISTINCT id),id,MAX(sequence),from_name,to_name
             FROM pairs GROUP BY from_agent,to_agent ORDER BY MAX(sequence) DESC"),
        )?;
        let rows = query
            .query_map([run], |row| {
                Ok(json!({
                    "sender":row.get::<_,String>(0)?,"recipient":row.get::<_,String>(1)?,
                    "count":row.get::<_,i64>(2)?,"latest":row.get::<_,String>(3)?,
                    "sender_name":row.get::<_,String>(5)?,"recipient_name":row.get::<_,String>(6)?
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!(rows))
    }

    pub fn mail_history(&self, run: &str, raw_query: &str, thread: Option<&str>) -> Result<Value> {
        let query = query(raw_query)?;
        let mut db = self.lock()?;
        // Read the revision, page and deliveries from the same SQLite snapshot.
        let conn = &db.conn.transaction()?;
        let revision = revision(conn, run)?;
        let root_id = thread.map(|id| thread_root(conn, run, id)).transpose()?;
        if !query.ids.is_empty() {
            ensure!(
                thread.is_none(),
                "use the message list to look up multiple IDs"
            );
            let messages = load_messages(conn, run, &query.ids)?;
            return Ok(
                json!({"messages":messages,"revision":revision,"next":null,"participants":[]}),
            );
        }

        let first_page = query.before.is_none();
        let cursor = match query.before {
            Some(token) => {
                let cursor: Cursor = serde_json::from_slice(
                    &URL_SAFE_NO_PAD
                        .decode(token)
                        .context("invalid message cursor")?,
                )
                .context("invalid message cursor")?;
                ensure!(
                    cursor.run == run
                        && cursor.thread == root_id
                        && cursor.filter == query.filter
                        && cursor.before > 0
                        && cursor.before <= cursor.through,
                    "message cursor does not match the requested history"
                );
                cursor
            }
            None => Cursor {
                run: run.to_owned(),
                thread: root_id.clone(),
                filter: query.filter,
                through: max_sequence(conn, run)?,
                before: i64::MAX,
            },
        };
        let limit = i64::try_from(PAGE_SIZE + 1)?;
        let ids = if let (Some(a), Some(b)) = (&cursor.filter.agent_a, &cursor.filter.agent_b) {
            ensure!(
                root_id.is_none()
                    && cursor.filter.round.is_none()
                    && cursor.filter.milestone.is_none()
                    && cursor.filter.participant.is_none(),
                "a relationship uses only the two selected agents"
            );
            let mut stmt = conn.prepare_cached(&format!(
                "{MAIL_PAIRS}
                SELECT DISTINCT id,sequence FROM pairs WHERE sequence<=?2 AND sequence<?3
                AND ((from_agent=?4 AND to_agent=?5) OR (from_agent=?5 AND to_agent=?4))
                ORDER BY sequence DESC LIMIT ?6"
            ))?;
            stmt.query_map(
                params![run, cursor.through, cursor.before, a, b, limit],
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut stmt = conn.prepare_cached(
                "SELECT m.id FROM mail_messages m
             WHERE m.run_id=?1 AND m.sequence<=?2 AND m.sequence<?3
               AND (?4 IS NULL OR m.root=?4)
               AND (?5 IS NULL OR m.round=?5)
               AND (?6 IS NULL OR m.sender=?6 OR EXISTS (
                 SELECT 1 FROM mail_deliveries d WHERE d.run_id=m.run_id AND d.message=m.id
                   AND (d.identity=?6 OR d.route=?6)
               ))
               AND (?7 IS NULL OR m.sender_milestone=?7 OR EXISTS (
                 SELECT 1 FROM mail_deliveries d WHERE d.run_id=m.run_id AND d.message=m.id
                   AND (d.milestone=?7 OR d.route_milestone=?7)
               ))
             ORDER BY m.sequence DESC LIMIT ?8",
            )?;
            stmt.query_map(
                params![
                    run,
                    cursor.through,
                    cursor.before,
                    root_id,
                    cursor.filter.round,
                    cursor.filter.participant,
                    cursor.filter.milestone,
                    limit
                ],
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let messages = load_messages(conn, run, &ids[..ids.len().min(PAGE_SIZE)])?;
        let mut next = None;
        if ids.len() > PAGE_SIZE
            && let Some(last) = messages.last()
        {
            next = Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
                before: last.sequence,
                ..cursor
            })?));
        }
        let mut participants = Vec::new();
        if first_page && thread.is_none() {
            let mut people =
                conn.prepare_cached("SELECT body FROM mail_people WHERE run_id=? ORDER BY id")?;
            for row in people.query_map([run], |row| row.get::<_, Vec<u8>>(0))? {
                participants.push(serde_json::from_slice::<Identity>(&row?)?);
            }
        }
        let mut page = json!({"messages":messages,"revision":revision,"next":next,"participants":participants});
        if let Some(root) = root_id {
            page["root"] = serde_json::to_value(load_message(conn, run, &root)?)?;
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: &str, milestone: Option<&str>) -> Identity {
        Identity {
            id: id.into(),
            name: id.into(),
            milestone: milestone.map(str::to_owned),
            worker: None,
            parent: None,
        }
    }

    fn destination(id: &str, milestone: Option<&str>) -> Recipient {
        Recipient {
            identity: person(id, milestone),
            relay: None,
        }
    }

    fn outgoing(key: &str) -> Outgoing {
        Outgoing {
            key: key.into(),
            round: 2,
            sender: person("coordinator", None),
            recipients: vec![
                destination("api-worker", Some("api")),
                destination("test-worker", Some("tests")),
                Recipient {
                    identity: Identity {
                        parent: Some("ui-worker".into()),
                        ..person("native-child:inspect", Some("ui"))
                    },
                    relay: Some(person("ui-worker", Some("ui"))),
                },
            ],
            kind: Kind::Decision,
            text: format!("Decision {key}"),
            reply_to: None,
            source_turn: None,
        }
    }

    fn saved_run(store: &Store, id: &str) -> Result<Value> {
        let mut run = json!({"id":id,"state":"working","round":2,"project":"repo"});
        store.save(&mut run, "started", &[])?;
        Ok(run)
    }

    #[test]
    fn send_retry_is_durable_and_bundled_with_run_updates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut run = saved_run(&store, "demo")?;
        let outgoing = outgoing("decision");
        let id = outgoing.id();
        let bad_case = json!({"id":"checks","revision":3});
        assert!(
            store
                .save_with_mail(
                    &mut run,
                    "bad",
                    &[bad_case],
                    &[Change::Send(outgoing.clone())]
                )
                .is_err()
        );
        assert_eq!(store.mail_max_sequence("demo")?, 0);
        assert_eq!(store.snapshot()?["cursor"], 1);

        store.save_with_mail(&mut run, "send", &[], &[Change::Send(outgoing.clone())])?;
        assert_eq!(run["mail_revision"], 1);
        drop(store);
        let store = Store::open(dir.path())?;
        let mut run = store.get("demo")?;
        store.save_with_mail(&mut run, "retry", &[], &[Change::Send(outgoing.clone())])?;
        assert_eq!(run["mail_revision"], 1);
        let mut labeled = outgoing.clone();
        labeled.recipients[0].identity.worker = Some("codex-scout".into());
        store.save_with_mail(
            &mut run,
            "retry after upgrade",
            &[],
            &[Change::Send(labeled)],
        )?;
        assert_eq!(run["mail_revision"], 1);
        let mut altered = outgoing.clone();
        altered.text.push_str(" different content");
        assert!(
            store
                .save_with_mail(&mut run, "retry", &[], &[Change::Send(altered)])
                .is_err()
        );
        assert_eq!(store.mail_message("demo", &id)?.recipients.len(), 3);
        assert_eq!(store.mail_max_sequence("demo")?, 1);

        let mut run = saved_run(&store, "different-run")?;
        assert!(store.mail_message("different-run", &id).is_err());
        store.save_with_mail(&mut run, "send", &[], &[Change::Send(outgoing)])?;
        assert_eq!(store.mail_max_sequence("different-run")?, 1);
        // Older daemons advanced the round without closing queued deliveries.
        run["round"] = json!(3);
        store.save(&mut run, "new-round", &[])?;
        assert_eq!(store.mail_pending_runs()?, ["demo"]);
        let mut first = store.get("demo")?;
        first["state"] = json!("stopped");
        store.save(&mut first, "stopped", &[])?;
        store.delete("demo", first["revision"].as_i64().unwrap())?;
        let db = store.lock()?;
        for table in ["mail_messages", "mail_people", "mail_deliveries"] {
            assert_eq!(
                db.conn.query_row(
                    &format!("SELECT count(*) FROM {table} WHERE run_id='demo'"),
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
        }
        assert_eq!(max_sequence(&db.conn, "different-run")?, 1);
        Ok(())
    }

    #[test]
    fn delivery_tracks_actual_relay_and_uncertain_attempts_without_resending() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut run = saved_run(&store, "demo")?;
        let outgoing = outgoing("decision");
        let id = outgoing.id();
        store.save_with_mail(&mut run, "send", &[], &[Change::Send(outgoing)])?;
        assert_eq!(store.mail_pending_runs()?, ["demo"]);
        assert!(
            store
                .mail_pending("demo", "native-child:inspect", 2, 10)?
                .is_empty()
        );
        assert_eq!(store.mail_pending("demo", "ui-worker", 2, 10)?[0].id, id);

        let receipt = |to: &str, state, turn: &str| Change::Receipt {
            message: id.clone(),
            recipient: to.into(),
            state,
            turn: Some(turn.into()),
        };
        store.save_with_mail(
            &mut run,
            "receipts",
            &[],
            &[
                receipt(
                    "native-child:inspect",
                    DeliveryState::Acknowledged,
                    "child-turn",
                ),
                receipt("api-worker", DeliveryState::Uncertain, "api-turn"),
                receipt("ui-worker", DeliveryState::Presented, "ui-turn"),
            ],
        )?;
        assert!(store.mail_pending("demo", "api-worker", 2, 10)?.is_empty());
        assert_eq!(
            store.mail_unread("demo", "api-worker", 2, 0, 1, 10)?[0].id,
            id
        );
        assert!(
            store
                .mail_unread("demo", "api-worker", 2, 1, 1, 10)?
                .is_empty()
        );
        store.save_with_mail(
            &mut run,
            "stale receipt",
            &[],
            &[receipt("api-worker", DeliveryState::Queued, "wrong-turn")],
        )?;
        assert!(store.mail_pending("demo", "api-worker", 2, 10)?.is_empty());
        let recipients = store.mail_message("demo", &id)?.recipients;
        assert_eq!(recipients[1].state, DeliveryState::Queued);
        assert_eq!(recipients[2].state, DeliveryState::Presented);
        assert_eq!(recipients[2].relay.as_ref().unwrap().id, "ui-worker");

        store.save_with_mail(
            &mut run,
            "ack and close",
            &[],
            &[
                receipt("ui-worker", DeliveryState::Acknowledged, "ui-turn"),
                receipt("api-worker", DeliveryState::Presented, "resumed-turn"),
                Change::CloseRound { round: 2 },
            ],
        )?;
        assert_eq!(run["mail_revision"], 3);
        let recipients = store.mail_message("demo", &id)?.recipients;
        assert_eq!(recipients[0].state, DeliveryState::Presented);
        assert_eq!(recipients[0].turn.as_deref(), Some("resumed-turn"));
        assert_eq!(recipients[1].state, DeliveryState::Closed);
        assert_eq!(recipients[2].state, DeliveryState::Acknowledged);
        assert!(store.mail_pending_runs()?.is_empty());
        assert!(
            store
                .mail_unread("demo", "ui-worker", 2, 0, 1, 10)?
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn connections_count_multicast_once_per_worker() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut run = saved_run(&store, "demo")?;
        run["tasks"] =
            json!([{"id":"api","worker":"Codex Finch"},{"id":"tests","worker":"Codex Finch"}]);
        let mut message = outgoing("multicast");
        message.recipients = vec![
            destination("milestone:api", Some("api")),
            destination("milestone:tests", Some("tests")),
        ];
        for recipient in &mut message.recipients {
            recipient.identity.worker = Some("Codex Finch".into());
        }
        let latest = message.id();
        store.save_with_mail(&mut run, "send", &[], &[Change::Send(message)])?;
        run["tasks"][0]["worker"] = json!("New owner");
        store.save(&mut run, "reassigned", &[])?;
        let edges = store.mail_connections("demo")?;
        assert_eq!(edges.as_array().unwrap().len(), 1);
        assert_eq!(edges[0]["recipient_name"], "Codex Finch");
        assert_eq!(edges[0]["count"], 1);
        assert_eq!(edges[0]["latest"], latest);
        let pair = "agent_a=coordinator&agent_b=worker%3ACodex+Finch";
        let history = store.mail_history("demo", pair, None)?;
        assert_eq!(history["messages"].as_array().unwrap().len(), 1);
        assert_eq!(history["messages"][0]["id"], latest);
        let mut reverse = outgoing("separate-topic");
        reverse.sender = person("milestone:tests", Some("tests"));
        reverse.sender.worker = Some("Codex Finch".into());
        reverse.recipients = vec![destination("coordinator", None)];
        let reverse_id = reverse.id();
        let mut unrelated = outgoing("shared-recipients");
        unrelated.sender = person("other-agent", None);
        unrelated.recipients = vec![
            Recipient {
                identity: reverse.sender.clone(),
                relay: None,
            },
            destination("coordinator", None),
        ];
        store.save_with_mail(
            &mut run,
            "more mail",
            &[],
            &[Change::Send(reverse), Change::Send(unrelated)],
        )?;
        let history = store.mail_history("demo", pair, None)?;
        let ids: Vec<_> = history["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [reverse_id.as_str(), latest.as_str()]);
        let other = store.mail_history(
            "demo",
            "agent_a=coordinator&agent_b=worker%3ANew+owner",
            None,
        )?;
        assert!(other["messages"].as_array().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn receipt_refresh_cost_is_bounded_by_the_request_and_not_the_run() -> Result<()> {
        use rusqlite::{
            StatementStatus,
            trace::{TraceEvent, TraceEventCodes},
        };

        // Compare the same IDs with and without unrelated mail. SQLite instruction
        // counts catch a scan without making the test depend on machine speed.
        fn measure(size: usize) -> Result<usize> {
            let dir = tempfile::tempdir()?;
            let store = Store::open(dir.path())?;
            let mut run = saved_run(&store, "demo")?;
            let changes: Vec<_> = (0..size)
                .map(|i| Change::Send(outgoing(&i.to_string())))
                .collect();
            store.save_with_mail(&mut run, "seed", &[], &changes)?;
            let (cost, counts) = std::sync::mpsc::channel();
            store.lock()?.conn.trace_v2(
                TraceEventCodes::SQLITE_TRACE_PROFILE,
                Some(move |event: TraceEvent<'_>| {
                    if let TraceEvent::Profile(stmt, _) = event {
                        let _ = cost.send(stmt.get_status(StatementStatus::VmStep) as usize);
                    }
                }),
            )?;
            let ids = vec![outgoing("0").id(); 20];
            let page = store.mail_history("demo", &format!("ids={}", ids.join(",")), None)?;
            let messages = page["messages"].as_array().unwrap();
            assert_eq!(messages.len(), ids.len());
            assert!(
                messages
                    .iter()
                    .all(|m| m["id"] == ids[0] && m == &messages[0])
            );
            let steps: Vec<_> = counts.try_iter().collect();
            assert!(
                !steps.is_empty() && steps.len() < ids.len(),
                "executed {} statements for {} messages",
                steps.len(),
                ids.len()
            );
            Ok(steps.into_iter().sum())
        }
        let small = measure(1)?;
        let large = measure(200)?;
        assert!(
            large < small * 2,
            "unrelated mail increased SQLite work from {small} to {large} steps"
        );
        Ok(())
    }

    #[test]
    fn receipt_refresh_accepts_one_hundred_messages_in_requested_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut run = saved_run(&store, "demo")?;
        let messages: Vec<_> = (0..100).map(|i| outgoing(&i.to_string())).collect();
        let ids: Vec<_> = messages.iter().rev().map(Outgoing::id).collect();
        let changes: Vec<_> = messages.into_iter().map(Change::Send).collect();
        store.save_with_mail(&mut run, "seed", &[], &changes)?;
        let query = format!("ids={}", ids.join(","));
        let page = store.mail_history("demo", &query, None)?;
        let rows = page["messages"].as_array().unwrap();
        assert_eq!(rows.len(), ids.len());
        for (row, id) in rows.iter().zip(&ids) {
            assert_eq!(row["id"], *id);
            assert_eq!(row["recipients"][0]["state"], "queued");
        }
        assert!(
            store
                .mail_history("demo", &format!("{query},{}", ids[0]), None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn history_is_scoped_paged_and_read_only_when_replies_and_receipts_change() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut run = saved_run(&store, "demo")?;
        let original = outgoing("first");
        let id = original.id();
        let mut changes = vec![Change::Send(original)];
        for n in 0..PAGE_SIZE {
            changes.push(Change::Send(outgoing(&n.to_string())));
        }
        store.save_with_mail(&mut run, "page setup", &[], &changes)?;
        let first = store.mail_history("demo", "participant=ui-worker&round=2", None)?;
        assert_eq!(first["messages"].as_array().unwrap().len(), PAGE_SIZE);
        assert_eq!(first["participants"].as_array().unwrap().len(), 5);
        let edges = store.mail_connections("demo")?;
        assert_eq!(edges[0]["count"], PAGE_SIZE + 1);
        assert_eq!(edges[0]["latest"], first["messages"][0]["id"]);
        let next = first["next"].as_str().unwrap();
        assert!(
            store
                .mail_history("demo", &format!("before={next}"), None)
                .is_err()
        );

        let reply = Outgoing {
            key: "reply".into(),
            sender: person("ui-worker", Some("ui")),
            recipients: vec![destination("coordinator", None)],
            text: "Got it.".into(),
            kind: Kind::Reply,
            reply_to: Some(id.clone()),
            ..outgoing("unused")
        };
        let reply_id = reply.id();
        store.save_with_mail(
            &mut run,
            "reply",
            &[],
            &[
                Change::Send(reply),
                Change::Receipt {
                    message: id.clone(),
                    recipient: "ui-worker".into(),
                    state: DeliveryState::Acknowledged,
                    turn: Some("ui-turn".into()),
                },
            ],
        )?;
        let pair = "agent_a=ui-worker&agent_b=coordinator";
        let pair_history = store.mail_history("demo", pair, None)?;
        // The native child was the recipient of the multicast, with ui-worker as relay only.
        assert_eq!(pair_history["messages"].as_array().unwrap().len(), 1);
        assert_eq!(pair_history["messages"][0]["id"], reply_id);
        let pair = "agent_a=test-worker&agent_b=coordinator";
        let page = store.mail_history("demo", pair, None)?;
        let token = page["next"].as_str().unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), PAGE_SIZE);
        let last = store.mail_history("demo", &format!("{pair}&before={token}"), None)?;
        assert_eq!(last["messages"][0]["id"], id);
        assert!(
            store
                .mail_history(
                    "demo",
                    &format!("agent_a=api-worker&agent_b=coordinator&before={token}"),
                    None
                )
                .is_err()
        );
        let cursor = store.snapshot()?["cursor"].clone();
        let second = store.mail_history(
            "demo",
            &format!("participant=ui-worker&round=2&before={next}"),
            None,
        )?;
        assert_eq!(second["messages"].as_array().unwrap().len(), 1);
        assert_eq!(second["messages"][0]["id"], id);
        assert_eq!(second["messages"][0]["replies"], 1);
        assert_eq!(
            second["messages"][0]["recipients"][2]["state"],
            "acknowledged"
        );
        assert_eq!(second["revision"], 2);
        assert!(second["next"].is_null());

        let thread = store.mail_history("demo", "", Some(&reply_id))?;
        assert_eq!(thread["root"]["id"], id);
        assert_eq!(thread["messages"][0]["id"], reply_id);
        assert_eq!(thread["messages"][0]["reply_author"]["name"], "coordinator");
        let query = format!("ids={reply_id},{id},{reply_id}");
        let batch = store.mail_history("demo", &query, None)?;
        assert_eq!(batch["messages"][0], thread["messages"][0]);
        assert_eq!(batch["messages"][1], thread["root"]);
        assert_eq!(batch["messages"][2], thread["messages"][0]);
        assert!(
            store
                .mail_history("demo", &format!("{query},missing"), None)
                .is_err()
        );
        assert_eq!(store.mail_reply("demo", &id, "ui-worker")?, Some(reply_id));
        assert!(store.mail_reply("demo", &id, "test-worker")?.is_none());
        assert_eq!(store.snapshot()?["cursor"], cursor);
        Ok(())
    }
}
