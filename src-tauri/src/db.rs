//! The database panel: SQLite files in the project and Postgres servers. It lists tables and
//! their columns and runs queries, returning rows as text for the grid. Postgres passwords are
//! kept in the system's credential store, never in Still's settings.
//!
//! A query runs until it ends or the person stops it, and only the first rows are fetched. For more, a
//! SQLite query runs again and skips what's shown, so it never keeps the file locked. A Postgres query
//! waits instead: a server may give rows in another order the second time.
use crate::workspace::{relative, root, Result};
use futures_util::StreamExt;
use rusqlite::fallible_iterator::FallibleIterator;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, future::Future, pin::Pin, str::FromStr, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::{Duration, Instant}};
use tauri::State;
use tokio_postgres::{SimpleQueryMessage, SimpleQueryRow, SimpleQueryStream};

fn err(error: impl std::fmt::Display) -> String { error.to_string() }

const SERVICE: &str = "dev.still.editor";
const MAX_ROWS: usize = 2000;
/// How long a Postgres query waits for "Load more". It holds a lock on its tables that long.
const WAITS: Duration = Duration::from_secs(300);
/// The start of the error for a query the person stopped, which the page looks for.
const STOPPED: &str = "STOPPED";

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DbConn {
    kind: String,
    /// SQLite: the file, relative to the project.
    path: Option<String>,
    root_path: Option<String>,
    /// Postgres: a postgres:// URL (no password; that comes from the credential store).
    url: Option<String>,
    /// Where the password is kept in the credential store.
    key: Option<String>,
}

#[derive(Serialize, Default)]
pub struct DbColumn { name: String, #[serde(rename = "type")] kind: String, key: bool }

#[derive(Serialize, Default)]
pub struct DbTable { schema: String, name: String, view: bool, columns: Vec<DbColumn> }

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DbResult {
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
    /// Rows changed by the last statement that wasn't a query.
    changed: Option<u64>,
    /// There were more rows than these.
    truncated: bool,
    /// `db_more` can fetch them.
    more: bool,
    /// A transaction was left open, so its changes are gone.
    unsaved: bool,
    millis: u64,
    statements: usize,
}

/// Set when the person stops a query.
#[derive(Default)]
struct Stop { stopped: AtomicBool, bell: tokio::sync::Notify }

impl Stop {
    fn ring(&self) { self.stopped.store(true, Ordering::SeqCst); self.bell.notify_one(); }
    fn rung(&self) -> bool { self.stopped.load(Ordering::SeqCst) }
    async fn wait(&self) { while !self.rung() { self.bell.notified().await } }
}

/// The queries that are running, and the Postgres ones waiting to give more rows, by the page's id.
#[derive(Default, Clone)]
pub struct Queries(Arc<Mutex<Open>>);

#[derive(Default)]
struct Open { running: HashMap<String, Arc<Stop>>, waiting: HashMap<String, (u64, Reading)>, turn: u64 }

impl Queries {
    fn begin(&self, id: &str) -> Result<Arc<Stop>> {
        let stop = Arc::new(Stop::default());
        self.0.lock().map_err(err)?.running.insert(id.to_owned(), stop.clone());
        Ok(stop)
    }

    fn end(&self, id: &str) { if let Ok(mut open) = self.0.lock() { open.running.remove(id); } }

    fn take(&self, id: &str) -> Option<Reading> { self.0.lock().ok()?.waiting.remove(id).map(|(_, reading)| reading) }

    /// Keeps a query for `db_more`, for a while.
    fn keep(&self, id: &str, reading: Reading, waits: Duration) {
        let Ok(mut open) = self.0.lock() else { return };
        open.turn += 1;
        let turn = open.turn;
        open.waiting.insert(id.to_owned(), (turn, reading));
        let (queries, id) = (self.clone(), id.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(waits).await;
            if let Ok(mut open) = queries.0.lock() { if open.waiting.get(&id).is_some_and(|(kept, _)| *kept == turn) { open.waiting.remove(&id); } }
        });
    }
}

/// A database password entry under `service`. The app always uses `SERVICE`; tests use their own.
fn password_entry_in(service: &str, key: &str) -> Result<keyring::Entry> { keyring::Entry::new(service, &format!("db-{key}")).map_err(err) }

/// Passwords for this session only, when the system keychain can't be used.
static SESSION_PASSWORDS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

/// Keeps a password in the system keychain; if there isn't one that works, for this session only.
/// Returns where it went: "keychain" or "session".
#[tauri::command]
pub fn db_save_password(key: String, password: String) -> Result<String> {
    save_password_in(SERVICE, key, password)
}

fn save_password_in(service: &str, key: String, password: String) -> Result<String> {
    if password_entry_in(service, &key).and_then(|entry| entry.set_password(&password).map_err(err)).is_ok() { return Ok("keychain".into()) }
    SESSION_PASSWORDS.lock().map_err(err)?.get_or_insert_with(Default::default).insert(key, password);
    Ok("session".into())
}

#[tauri::command]
pub fn db_forget_password(key: String) -> Result<()> {
    forget_password_in(SERVICE, &key)
}

fn forget_password_in(service: &str, key: &str) -> Result<()> {
    if let Ok(mut map) = SESSION_PASSWORDS.lock() { if let Some(map) = map.as_mut() { map.remove(key); } }
    match password_entry_in(service, key)?.delete_credential() { Ok(()) | Err(keyring::Error::NoEntry) => Ok(()), Err(error) => Err(err(error)) }
}

fn saved_password(key: &str) -> Option<String> {
    saved_password_in(SERVICE, key)
}

fn saved_password_in(service: &str, key: &str) -> Option<String> {
    if let Some(password) = SESSION_PASSWORDS.lock().ok().and_then(|map| map.as_ref().and_then(|map| map.get(key).cloned())) { return Some(password) }
    password_entry_in(service, key).ok()?.get_password().ok()
}

// ---- SQLite ----
fn sqlite(conn: &DbConn) -> Result<rusqlite::Connection> {
    let cwd = root(conn.root_path.as_deref().ok_or("No project folder.")?)?;
    let path = cwd.join(relative(conn.path.as_deref().ok_or("No database file.")?)?);
    if !path.is_file() { return Err(format!("{} isn't there any more.", conn.path.as_deref().unwrap_or(""))) }
    // Open what's there; never create an empty database by accident.
    let db = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(err)?;
    db.busy_timeout(Duration::from_secs(4)).map_err(err)?;
    Ok(db)
}

fn sqlite_text(value: rusqlite::types::ValueRef) -> Option<String> {
    use rusqlite::types::ValueRef;
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(number.to_string()),
        // 2.0, not 2, so a REAL reads as one (as sqlite3 prints it).
        ValueRef::Real(number) => Some(if number.is_finite() && number.fract() == 0.0 && number.abs() < 1e15 { format!("{number:.1}") } else { number.to_string() }),
        ValueRef::Text(text) => Some(String::from_utf8_lossy(text).into_owned()),
        ValueRef::Blob(bytes) => Some(format!("<{} bytes>", bytes.len())),
    }
}

fn sqlite_tables(db: &rusqlite::Connection) -> Result<Vec<DbTable>> {
    let mut statement = db.prepare("SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name").map_err(err)?;
    let names: Vec<(String, String)> = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).map_err(err)?.flatten().collect();
    let mut tables = Vec::new();
    for (name, kind) in names {
        let mut info = db.prepare(&format!("PRAGMA table_info(\"{}\")", name.replace('"', "\"\""))).map_err(err)?;
        let columns = info.query_map([], |row| Ok(DbColumn { name: row.get(1)?, kind: row.get::<_, String>(2).unwrap_or_default(), key: row.get::<_, i64>(5).unwrap_or(0) > 0 })).map_err(err)?.flatten().collect();
        tables.push(DbTable { schema: String::new(), name, view: kind == "view", columns });
    }
    Ok(tables)
}

/// Runs every statement and returns what the last one gave, without its first `skip` rows. SQLite itself
/// finds where each statement ends: a trigger has semicolons inside.
fn sqlite_query(db: &mut rusqlite::Connection, sql: &str, skip: usize, stop: &Arc<Stop>) -> Result<DbResult> {
    let started = Instant::now();
    let flag = stop.clone();
    db.progress_handler(1000, Some(move || flag.rung())).map_err(err)?;
    let db = &*db;
    let mut result = DbResult::default();
    // Statements that changed something: those that are saved, and those in a transaction still open.
    let (mut saved, mut pending) = (0, 0);
    let mut resumable = false;
    let mut batch = rusqlite::Batch::new(db, sql);
    let outcome = loop {
        if stop.rung() { break Err(STOPPED.to_owned()) }
        let step = batch.next().and_then(|statement| {
            let Some(mut statement) = statement else { return Ok(false) };
            let reads = statement.readonly();
            resumable = reads;
            sqlite_statement(&mut statement, skip, &mut result)?;
            if !reads { pending += 1 }
            Ok(true)
        });
        match step {
            Ok(true) => {
                result.statements += 1;
                if db.is_autocommit() { saved += std::mem::take(&mut pending); }
            }
            Ok(false) => break Ok(()),
            Err(error) if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) => break Err(STOPPED.to_owned()),
            // Until all of it has run, it isn't known whether more statements follow.
            Err(error) => break Err(if result.statements > 0 { format!("Statement {}: {error}", result.statements + 1) } else { err(error) }),
        }
    };
    if let Err(mut message) = outcome {
        if saved > 0 { message.push_str("\nThe statements before it had already run, and their changes are saved."); }
        if pending > 0 { message.push_str("\nThe changes before it in the same transaction weren’t saved."); }
        return Err(message);
    }
    if result.statements == 0 { return Err("There's no SQL to run.".into()) }
    result.more = result.truncated && resumable && result.statements == 1;
    result.unsaved = pending > 0;
    result.millis = started.elapsed().as_millis() as u64;
    Ok(result)
}

fn sqlite_statement(statement: &mut rusqlite::Statement, skip: usize, result: &mut DbResult) -> rusqlite::Result<()> {
    result.truncated = false;
    if statement.column_count() == 0 {
        result.changed = Some(statement.execute([])? as u64);
        result.columns.clear(); result.rows.clear();
        return Ok(());
    }
    result.columns = statement.column_names().into_iter().map(String::from).collect();
    result.changed = None;
    result.rows = Vec::new();
    let (count, reads) = (result.columns.len(), statement.readonly());
    let mut rows = statement.query([])?;
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        seen += 1;
        if seen <= skip { continue }
        if result.rows.len() < MAX_ROWS { result.rows.push((0..count).map(|column| row.get_ref(column).map(sqlite_text).unwrap_or(None)).collect()); continue }
        result.truncated = true;
        // A statement that changes something runs to its end.
        if reads { break }
    }
    Ok(())
}

// ---- Postgres ----
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);
impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> { self.0.signature_verification_algorithms.supported_schemes() }
}

/// Connects the way libpq does: sslmode=require encrypts without checking the certificate
/// (as psql does); verify-ca and verify-full check it against the usual public roots.
async fn postgres(conn: &DbConn) -> Result<Server> {
    let url = conn.url.as_deref().ok_or("No server address.")?;
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut strict = false;
    let params: Vec<String> = query.split('&').filter(|pair| !pair.is_empty()).filter_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == "sslmode" && (value == "verify-ca" || value == "verify-full") { strict = true; return Some("sslmode=require".into()) }
        Some(pair.to_owned())
    }).collect();
    let cleaned = if params.is_empty() { base.to_owned() } else { format!("{base}?{}", params.join("&")) };
    let mut config = tokio_postgres::Config::from_str(&cleaned).map_err(|error| format!("That address doesn't look right: {error}"))?;
    config.connect_timeout(Duration::from_secs(8));
    if config.get_password().is_none() {
        if let Some(password) = conn.key.as_deref().and_then(saved_password) { config.password(password); }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().map_err(err)?;
    let tls = if strict {
        builder.with_root_certificates(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }).with_no_client_auth()
    } else {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AnyCert(provider))).with_no_client_auth()
    };
    let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls);
    let (client, connection) = config.connect(tls.clone()).await.map_err(|error| {
        let text = error.to_string();
        let detail = std::error::Error::source(&error).map(|source| source.to_string()).unwrap_or_default();
        if text.contains("password") || detail.contains("password") { format!("The server refused the login: {}", if detail.is_empty() { text } else { detail }) }
        else { format!("Couldn't connect: {}", if detail.is_empty() { text } else { detail }) }
    })?;
    Ok(Server { client, tls, connection: tokio::spawn(async move { let _ = connection.await; }) })
}

/// A connection to a Postgres server. Dropping it closes it, and the server then undoes what isn't saved.
struct Server { client: tokio_postgres::Client, tls: tokio_postgres_rustls::MakeRustlsConnect, connection: tokio::task::JoinHandle<()> }

impl Drop for Server { fn drop(&mut self) { self.connection.abort(); } }

/// Postgres SQL without what's in quotes and comments, in lower case. `None` when that isn't certain.
fn bare(sql: &str) -> Option<String> {
    let chars: Vec<char> = sql.chars().collect();
    let at = |index: usize, text: &str| text.chars().enumerate().all(|(offset, char)| chars.get(index + offset) == Some(&char));
    let word = |char: char| char.is_alphanumeric() || char == '_' || char == '$';
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let char = chars[index];
        if char == '\'' || char == '"' {
            let length = chars[index + 1..].iter().position(|other| *other == char)?;
            // Whether a backslash hides a quote depends on the server's settings.
            if chars[index + 1..index + 1 + length].contains(&'\\') { return None }
            index += length + 2;
        } else if at(index, "--") {
            while index < chars.len() && chars[index] != '\n' { index += 1 }
        } else if at(index, "/*") {
            let mut depth = 0;
            loop {
                if index >= chars.len() { return None }
                if at(index, "/*") { depth += 1; index += 2 } else if at(index, "*/") { depth -= 1; index += 2 } else { index += 1 }
                if depth == 0 { break }
            }
        } else if char == '$' && !(index > 0 && word(chars[index - 1])) && !chars.get(index + 1).is_some_and(|next| next.is_ascii_digit()) {
            let length = chars[index + 1..].iter().position(|other| *other == '$')?;
            let tag: String = chars[index..index + length + 2].iter().collect();
            if !tag[1..tag.len() - 1].chars().all(|char| char.is_alphanumeric() || char == '_') { return None }
            index += length + 2;
            while !at(index, &tag) { index += 1; if index >= chars.len() { return None } }
            index += length + 2;
        } else {
            out.extend(char.to_lowercase());
            index += 1;
            continue;
        }
        out.push(' ');
    }
    Some(out)
}

fn has_word(bare: &str, words: &[&str]) -> bool {
    bare.split(|char: char| !char.is_alphanumeric() && char != '_').any(|word| words.contains(&word))
}

/// One statement that only reads: it can wait halfway without holding back changes or later statements.
fn only_reads(bare: &str) -> bool {
    let mut statements = bare.split(';').map(str::trim).filter(|text| !text.is_empty());
    let (Some(first), None) = (statements.next(), statements.next()) else { return false };
    let start: String = first.trim_start_matches('(').trim_start().chars().take_while(|char| char.is_alphabetic()).collect();
    matches!(start.as_str(), "select" | "values" | "table" | "with") && !has_word(first, &["insert", "update", "delete", "merge", "into"])
}

/// A Postgres query whose rows are being read. The server sends more only as they're taken.
struct Reading {
    server: Server,
    stream: Pin<Box<SimpleQueryStream>>,
    columns: Vec<String>,
    /// A row that was read to see whether there are more.
    ahead: Option<SimpleQueryRow>,
    can_wait: bool,
    /// Ends as one, saved or not, unless the SQL says otherwise.
    whole: bool,
}

fn postgres_error(error: tokio_postgres::Error) -> String {
    std::error::Error::source(&error).map(|source| source.to_string()).unwrap_or_else(|| error.to_string())
}

fn postgres_row(row: &SimpleQueryRow) -> Vec<Option<String>> { (0..row.len()).map(|index| row.get(index).map(String::from)).collect() }

impl Reading {
    async fn start(server: Server, sql: &str) -> Result<Reading> {
        let bare = bare(sql);
        let words = ["begin", "start", "commit", "end", "rollback", "abort", "savepoint", "prepare", "call", "do"];
        let stream = Box::pin(server.client.simple_query_raw(sql).await.map_err(postgres_error)?);
        Ok(Reading { server, stream, columns: Vec::new(), ahead: None, can_wait: bare.as_deref().is_some_and(only_reads), whole: bare.is_some_and(|bare| !has_word(&bare, &words)) })
    }

    /// Reads up to `limit` rows, and then on to the end unless the query can wait.
    async fn page(&mut self, limit: usize) -> Result<DbResult> {
        let mut result = DbResult::default();
        let mut current: Vec<Vec<Option<String>>> = self.ahead.take().iter().map(postgres_row).collect();
        let mut truncated = false;
        while let Some(message) = self.stream.next().await {
            let message = message.map_err(|error| {
                let mut text = postgres_error(error);
                if result.statements > 0 { text = format!("Statement {}: {text}", result.statements + 1); }
                if result.statements > 0 && self.whole { text.push_str("\nThe statements before it weren’t saved either."); }
                text
            })?;
            match message {
                SimpleQueryMessage::RowDescription(description) => { self.columns = description.iter().map(|column| column.name().to_owned()).collect(); current.clear(); truncated = false }
                SimpleQueryMessage::Row(row) if current.len() < limit => current.push(postgres_row(&row)),
                SimpleQueryMessage::Row(row) if self.can_wait => {
                    self.ahead = Some(row);
                    return Ok(DbResult { columns: self.columns.clone(), rows: current, truncated: true, more: true, statements: 1, ..result });
                }
                SimpleQueryMessage::Row(_) => truncated = true,
                SimpleQueryMessage::CommandComplete(count) => {
                    result.statements += 1;
                    result.columns = std::mem::take(&mut self.columns);
                    result.rows = std::mem::take(&mut current);
                    result.truncated = std::mem::take(&mut truncated);
                    result.changed = result.columns.is_empty().then_some(count);
                }
                _ => {}
            }
        }
        if !self.whole { result.unsaved = self.left_open().await; }
        Ok(result)
    }

    /// Whether changes wait in a transaction that wasn't ended.
    async fn left_open(&self) -> bool {
        // Servers before Postgres 10 don't know the first one. In a transaction, now() is when it began.
        for sql in ["SELECT txid_current_if_assigned() IS NOT NULL", "SELECT now() <> statement_timestamp()"] {
            if let Ok(answer) = self.server.client.simple_query(sql).await {
                return answer.iter().any(|message| matches!(message, SimpleQueryMessage::Row(row) if row.get(0) == Some("t")));
            }
        }
        false
    }

    /// `page`, until the person stops it. The server is asked to stop, and what it says then counts: the
    /// query may just have finished.
    async fn page_or_stop(&mut self, limit: usize, stop: &Stop) -> Result<DbResult> {
        let (cancel, tls) = (self.server.client.cancel_token(), self.server.tls.clone());
        let mut page: Pin<Box<dyn Future<Output = Result<DbResult>> + Send + '_>> = Box::pin(self.page(limit));
        tokio::select! {
            result = &mut page => return result,
            () = stop.wait() => {}
        }
        let answer = tokio::time::timeout(Duration::from_secs(5), async {
            let _ = cancel.cancel_query(tls).await;
            page.await
        }).await;
        match answer { Ok(Ok(result)) => Ok(result), _ => Err(STOPPED.into()) }
    }
}

/// Runs SQL on a server; the second part is the query itself when it has more rows to give.
async fn postgres_query(conn: &DbConn, sql: &str, stop: &Stop) -> Result<(DbResult, Option<Reading>)> {
    let server = tokio::select! {
        server = postgres(conn) => server?,
        () = stop.wait() => return Err(STOPPED.into()),
    };
    let started = Instant::now();
    let mut reading = Reading::start(server, sql).await?;
    let mut result = reading.page_or_stop(MAX_ROWS, stop).await?;
    result.millis = started.elapsed().as_millis() as u64;
    let more = result.more;
    Ok((result, more.then_some(reading)))
}

async fn postgres_tables(server: Server) -> Result<Vec<DbTable>> {
    let sql = "SELECT c.table_schema, c.table_name, t.table_type, c.column_name, c.data_type, \
        EXISTS (SELECT 1 FROM information_schema.table_constraints k JOIN information_schema.key_column_usage u ON k.constraint_name = u.constraint_name AND k.table_schema = u.table_schema \
          WHERE k.constraint_type = 'PRIMARY KEY' AND u.table_schema = c.table_schema AND u.table_name = c.table_name AND u.column_name = c.column_name) \
        FROM information_schema.columns c JOIN information_schema.tables t ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
        WHERE c.table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY c.table_schema, c.table_name, c.ordinal_position";
    let result = Reading::start(server, sql).await?.page(usize::MAX).await?;
    let mut tables: Vec<DbTable> = Vec::new();
    for row in result.rows {
        let text = |index: usize| row.get(index).cloned().flatten().unwrap_or_default();
        let (schema, name) = (text(0), text(1));
        if tables.last().is_none_or(|table| table.schema != schema || table.name != name) {
            tables.push(DbTable { schema: schema.clone(), name: name.clone(), view: text(2) == "VIEW", columns: Vec::new() });
        }
        tables.last_mut().unwrap().columns.push(DbColumn { name: text(3), kind: text(4), key: text(5) == "t" });
    }
    Ok(tables)
}

#[tauri::command]
pub async fn db_tables(conn: DbConn) -> Result<Vec<DbTable>> {
    match conn.kind.as_str() {
        "sqlite" => tauri::async_runtime::spawn_blocking(move || sqlite_tables(&sqlite(&conn)?)).await.map_err(err)?,
        "postgres" => postgres_tables(postgres(&conn).await?).await,
        _ => Err("Unknown kind of database.".into()),
    }
}

/// Runs SQL and returns the first rows of what the last statement gave. `id` is for the commands below.
#[tauri::command]
pub async fn db_query(queries: State<'_, Queries>, id: String, conn: DbConn, sql: String) -> Result<DbResult> {
    let queries = queries.inner().clone();
    let stop = queries.begin(&id)?;
    let result = match conn.kind.as_str() {
        "sqlite" => sqlite_page(conn, sql, 0, stop).await,
        "postgres" => postgres_query(&conn, &sql, &stop).await.map(|(result, reading)| {
            if let Some(reading) = reading { queries.keep(&id, reading, WAITS); }
            result
        }),
        _ => Err("Unknown kind of database.".into()),
    };
    queries.end(&id);
    result
}

async fn sqlite_page(conn: DbConn, sql: String, skip: usize, stop: Arc<Stop>) -> Result<DbResult> {
    tauri::async_runtime::spawn_blocking(move || sqlite_query(&mut sqlite(&conn)?, &sql, skip, &stop)).await.map_err(err)?
}

/// The next rows of a query that has more. `skip`: how many are shown.
#[tauri::command]
pub async fn db_more(queries: State<'_, Queries>, id: String, conn: DbConn, sql: String, skip: usize) -> Result<DbResult> {
    let queries = queries.inner().clone();
    let stop = queries.begin(&id)?;
    let result = if conn.kind == "sqlite" { sqlite_page(conn, sql, skip, stop).await } else {
        match queries.take(&id) {
            None => Err("The server isn’t holding this result any more. Run the query again to see more rows.".into()),
            Some(mut reading) => {
                let result = reading.page_or_stop(MAX_ROWS, &stop).await;
                if result.as_ref().is_ok_and(|result| result.more) { queries.keep(&id, reading, WAITS); }
                result
            }
        }
    };
    queries.end(&id);
    result
}

/// Stops a query the person is waiting for.
#[tauri::command]
pub fn db_stop(queries: State<Queries>, id: String) -> Result<()> {
    if let Some(stop) = queries.0.lock().map_err(err)?.running.get(&id) { stop.ring(); }
    Ok(())
}

/// Lets go of a query that waits to give more rows. One that's running goes on.
#[tauri::command]
pub fn db_release(queries: State<Queries>, id: String) { queries.take(&id); }

#[cfg(test)]
mod check {
    use super::*;

    fn run(db: &mut rusqlite::Connection, sql: &str) -> Result<DbResult> { sqlite_query(db, sql, 0, &Default::default()) }

    fn count(db: &rusqlite::Connection) -> i64 { db.query_row("select count(*) from t", [], |row| row.get(0)).unwrap() }

    #[test]
    fn sqlite_finds_the_end_of_each_statement() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        let result = run(&mut db, "create table t (a, [x;y]); create table log (a);
            create trigger copy after insert on t begin insert into log values (new.a); insert into log values (';'); end;
            /* x; */ insert into t values (1, 'it''s; fine'); -- done; here
            select [x;y], (select count(*) from log) from t; -- the end").unwrap();
        assert_eq!(result.rows, vec![vec![Some("it's; fine".into()), Some("2".into())]]);
        assert_eq!(result.statements, 5);
        assert!(run(&mut db, " ; -- nothing\n").is_err());
    }

    #[test]
    fn sqlite_says_what_was_saved() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("create table t (a)").unwrap();
        let error = run(&mut db, "insert into t values (1); insert into nowhere values (2); insert into t values (3)").unwrap_err();
        assert!(error.starts_with("Statement 2: ") && error.contains("their changes are saved"), "{error}");
        assert_eq!(count(&db), 1);
        let error = run(&mut db, "select 1; select * from nowhere").unwrap_err();
        assert!(!error.contains("saved"), "{error}");
        let error = run(&mut db, "begin; insert into t values (2); insert into nowhere values (2)").unwrap_err();
        assert!(error.contains("weren’t saved") && !error.contains("are saved"), "{error}");
        db.execute_batch("rollback").unwrap();
        assert!(run(&mut db, "begin; update t set a = 5").unwrap().unsaved, "left open");
        db.execute_batch("rollback").unwrap();
        assert!(!run(&mut db, "begin; update t set a = 5; commit").unwrap().unsaved);
        assert!(!run(&mut db, "begin; update t set a = 6; rollback").unwrap().unsaved, "the person undid it");
        assert!(!run(&mut db, "begin; select * from t; ").unwrap().unsaved, "nothing to save");
    }

    #[test]
    fn sqlite_gives_rows_in_pages() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("create table t (a)").unwrap();
        let many = |rows: usize| format!("with recursive n(i) as (select 1 union all select i + 1 from n where i < {rows}) select i from n");
        let first = run(&mut db, &many(4500)).unwrap();
        assert!(first.rows.len() == MAX_ROWS && first.truncated && first.more);
        let last = sqlite_query(&mut db, &many(4500), 4000, &Default::default()).unwrap();
        assert_eq!((last.rows.len(), last.rows[0][0].as_deref(), last.more), (500, Some("4001"), false));
        let exact = run(&mut db, &many(MAX_ROWS)).unwrap();
        assert!(exact.rows.len() == MAX_ROWS && !exact.truncated);
        // Running these again would change more, or give another statement's rows.
        let changed = run(&mut db, &format!("insert into t {} returning a", many(2500))).unwrap();
        assert!(changed.truncated && !changed.more);
        assert_eq!(count(&db), 2500, "all of it is saved");
        assert!(!run(&mut db, &format!("select 1; {}", many(2500))).unwrap().more);
    }

    #[test]
    fn sqlite_stops_when_asked() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("create table t (a)").unwrap();
        let stop = Arc::new(Stop::default());
        let bell = stop.clone();
        let ringing = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(200)); bell.ring() });
        let endless = "insert into t values (1); with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";
        let error = sqlite_query(&mut db, endless, 0, &stop).unwrap_err();
        ringing.join().unwrap();
        assert!(error.starts_with(STOPPED) && error.contains("their changes are saved"), "{error}");
        assert_eq!(count(&db), 1);
    }

    #[test]
    fn only_a_single_reading_statement_waits() {
        let waits = |sql: &str| bare(sql).is_some_and(|bare| only_reads(&bare));
        for sql in ["select * from t", " (SELECT 1) ; -- done; really", "with a as (select ';') select updated_at from a", "/* a /* b; */ c */ values (1)", "select $$ a; delete $$, $x$ $$ ; $x$", "select \"update\", 'it''s; so' from t", "select $1"] { assert!(waits(sql), "{sql}"); }
        for sql in ["select 1; select 2", "update t set a = 1 returning a", "with a as (delete from t returning a) select * from a", "select a into b from t", "select * from t for update", "select E'\\'; select 2 --'", "select 'open", "/* open", "select $$ open", "begin", ""] { assert!(!waits(sql), "{sql}"); }
    }

    #[test]
    fn runs_sqlite() {
        let mut db = rusqlite::Connection::open_in_memory().expect("memory db");
        db.execute_batch("create table items (id integer primary key, name text, price real); insert into items (name, price) values ('pen', 1.5), ('ink', null);").expect("setup");
        let tables = sqlite_tables(&db).expect("tables");
        assert_eq!(tables[0].name, "items");
        assert!(tables[0].columns[0].key);
        let result = run(&mut db, "update items set price = 2 where name = 'pen'; select name, price from items order by id").expect("query");
        assert_eq!(result.columns, vec!["name", "price"]);
        assert_eq!(result.rows[0], vec![Some("pen".into()), Some("2.0".into())]);
        assert_eq!(result.rows[1][1], None);
        assert_eq!(result.statements, 2);
    }

    /// With a real server, when STILL_TEST_POSTGRES has the address of one to use.
    #[test]
    fn postgres_reads_in_pages_stops_and_says_what_was_saved() {
        let Ok(url) = std::env::var("STILL_TEST_POSTGRES") else { return };
        let conn = DbConn { kind: "postgres".into(), path: None, root_path: None, url: Some(url), key: None };
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        runtime.block_on(async {
            let run = async |sql: &str| postgres_query(&conn, sql, &Stop::default()).await;
            run("drop table if exists t; create table t (a int)").await.unwrap();
            // Far more rows than fit in memory: only the first are fetched.
            let started = Instant::now();
            let (first, reading) = run("select generate_series(1, 2000000000), repeat('x', 1000)").await.unwrap();
            assert!(first.rows.len() == MAX_ROWS && first.more && started.elapsed() < Duration::from_secs(20));
            let mut reading = reading.unwrap();
            let next = reading.page_or_stop(MAX_ROWS, &Stop::default()).await.unwrap();
            assert_eq!((next.rows.len(), next.rows[0][0].as_deref(), next.columns.len(), next.more), (MAX_ROWS, Some("2001"), 2, true));
            // Kept for a while, then let go.
            let queries = Queries::default();
            queries.keep("a", reading, Duration::from_millis(50));
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert!(queries.take("a").is_none());
            tokio::time::sleep(Duration::from_millis(300)).await;
            let (left, _) = run("select count(*) from pg_stat_activity where query like '%2000000000%' and pid <> pg_backend_pid()").await.unwrap();
            assert_eq!(left.rows[0][0].as_deref(), Some("0"), "the server dropped it");
            let (exact, waiting) = run("select generate_series(1, 2000)").await.unwrap();
            assert!(exact.rows.len() == MAX_ROWS && !exact.truncated && waiting.is_none());
            // Changes run to the end, however many rows they give.
            let (changed, waiting) = run("insert into t select generate_series(1, 5000) returning a").await.unwrap();
            assert!(changed.truncated && !changed.more && waiting.is_none());
            assert_eq!(run("select count(*) from t").await.unwrap().0.rows[0][0].as_deref(), Some("5000"));
            // Stopping.
            let stop = Arc::new(Stop::default());
            let bell = stop.clone();
            tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(300)).await; bell.ring() });
            let started = Instant::now();
            assert_eq!(postgres_query(&conn, "select pg_sleep(30)", &stop).await.err().as_deref(), Some(STOPPED));
            assert!(started.elapsed() < Duration::from_secs(4));
            // What was saved.
            let error = run("delete from t; select * from nowhere").await.err().unwrap();
            assert!(error.starts_with("Statement 2: ") && error.contains("weren’t saved either"), "{error}");
            assert_eq!(run("select count(*) from t").await.unwrap().0.rows[0][0].as_deref(), Some("5000"));
            assert!(run("begin; delete from t").await.unwrap().0.unsaved);
            assert!(!run("begin; delete from t where a = 1; commit").await.unwrap().0.unsaved);
            assert!(!run("begin; select 1").await.unwrap().0.unsaved);
            let tables = postgres_tables(postgres(&conn).await.unwrap()).await.unwrap();
            assert!(tables.iter().any(|table| table.name == "t" && table.columns[0].name == "a"));
            run("drop table t").await.unwrap();
        });
    }
}

/// Windows Credential Manager checks for database passwords, on a disposable entry under a separate
/// service name (real database passwords are never touched); no stored value is ever printed.
#[cfg(all(test, windows))]
mod credential_manager_tests {
    use super::{forget_password_in, password_entry_in, save_password_in, saved_password_in, SESSION_PASSWORDS};

    const TEST_SERVICE: &str = "dev.still.editor.test";

    /// Removes the test password from Credential Manager and the session list when the test ends.
    struct Disposable(String);

    impl Drop for Disposable {
        fn drop(&mut self) {
            if let Ok(entry) = password_entry_in(TEST_SERVICE, &self.0) { let _ = entry.delete_credential(); }
            if let Ok(mut map) = SESSION_PASSWORDS.lock() { if let Some(map) = map.as_mut() { map.remove(&self.0); } }
        }
    }

    fn marker(label: &str) -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        format!("STILLTEST-{label}-{}-{nanos:x}", std::process::id())
    }

    #[test]
    fn database_password_save_read_update_forget() {
        let key = format!("tester@localhost:5432/stilltest-{}", std::process::id());
        let _cleanup = Disposable(key.clone());
        let _ = forget_password_in(TEST_SERVICE, &key);
        let first = marker("db-first");
        assert_eq!(save_password_in(TEST_SERVICE, key.clone(), first.clone()).expect("save"), "keychain", "the password should go to Credential Manager, not the session fallback");
        assert!(saved_password_in(TEST_SERVICE, &key).as_deref() == Some(first.as_str()), "the saved password didn't read back unchanged");
        let second = marker("db-second");
        assert_eq!(save_password_in(TEST_SERVICE, key.clone(), second.clone()).expect("update"), "keychain");
        assert!(saved_password_in(TEST_SERVICE, &key).as_deref() == Some(second.as_str()), "the update didn't replace the first password");
        forget_password_in(TEST_SERVICE, &key).expect("forget");
        assert!(saved_password_in(TEST_SERVICE, &key).is_none(), "the password is still there after forgetting it");
        forget_password_in(TEST_SERVICE, &key).expect("forgetting twice counts as done");
    }
}
