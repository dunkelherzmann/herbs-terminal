//! Saved logins and snippets, in one SQLite file (`logins.sqlite3`).
//!
//! Nothing goes into a system key store. With an Administrator Password every secret is sealed with AES-256-GCM
//! under a key derived from it (PBKDF2-HMAC-SHA256, random 16-byte salt); only the salt, the round count and an
//! encrypted check value are stored. Without one, secrets are kept as plain text after an explicit choice.
//!
//! The layout:
//! - `logins(host, port, username, ciphertext, nonce, tag, scheme)`, key `(host, port, username)`; scheme is
//!   `admin` (sealed: ciphertext without tag, 12-byte nonce, 16-byte tag), `plain` (UTF-8 text in `ciphertext`,
//!   empty nonce and tag) or `legacy` (rows sealed with a key this app doesn't have; they can only be discarded).
//! - `passwords(name COLLATE NOCASE, description, ciphertext, nonce, tag, scheme)`: the snippets.
//! - `macros`, the same columns: the recorded macros, each one's steps as text.
//! - `meta(key, value BLOB)`: `protection` (`plain` / `password`), `salt`, `iterations` (decimal text),
//!   `check` (the check phrase sealed and stored as nonce + tag + ciphertext).

use std::fmt;
use std::path::Path;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use rand::RngCore;
use rand::rngs::OsRng;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::Sha256;

use crate::paths;

/// PBKDF2 rounds for a new Administrator Password.
pub const DEFAULT_ROUNDS: u32 = 600_000;
/// The fewest rounds accepted from the app's own database: a lower count there was planted to make the password
/// cheap to guess.
const MIN_ROUNDS: u32 = 100_000;
/// The shortest Administrator Password accepted, in characters.
pub const MIN_ADMIN_PASSWORD_CHARS: usize = 8;

const CHECK_PHRASE: &str = "herbsterminal-admin-password-check-v1";
/// An older format used another prefix; any check value with this suffix that opens proves the password.
const CHECK_SUFFIX: &str = "-admin-password-check-v1";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const SALT_LEN: usize = 16;

// MARK: Errors

/// What an error is about, so messages can say logins or snippets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Logins,
    Snippets,
    Macros,
}

/// Errors from the vault. Messages never contain a password, a snippet's text or key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// The input was refused (the message says why).
    Invalid(String),
    /// Neither an Administrator Password nor plain text has been chosen yet.
    NotChosen(Subject),
    /// An Administrator Password is set and hasn't been entered this session.
    Locked(Subject),
    WrongPassword,
    CurrentPasswordNeeded,
    TooShort,
    AlreadySet,
    /// The salt, round count or check value is missing or unusable.
    SettingsMissing,
    /// A protected value couldn't be read.
    Damaged,
    /// An entry with that name or identity already exists.
    Conflict(String),
    Database(String),
    Io(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = |s: &Subject| match s {
            Subject::Logins => "saved logins",
            Subject::Snippets => "snippets",
            Subject::Macros => "macros",
        };
        match self {
            Self::Invalid(m) | Self::Conflict(m) | Self::Database(m) | Self::Io(m) => f.write_str(m),
            Self::NotChosen(s) => write!(
                f,
                "Choose how to protect {} first: create an Administrator Password or allow plain text.",
                what(s)
            ),
            Self::Locked(s) => write!(f, "Unlock {} with the Administrator Password first.", what(s)),
            Self::WrongPassword => f.write_str("That password isn't correct. Try again."),
            Self::CurrentPasswordNeeded => f.write_str("Enter the current Administrator Password."),
            Self::TooShort => write!(
                f,
                "Use at least {MIN_ADMIN_PASSWORD_CHARS} characters for the Administrator Password."
            ),
            Self::AlreadySet => f.write_str("An Administrator Password is already set."),
            Self::SettingsMissing => f.write_str("The Administrator Password settings are missing."),
            Self::Damaged => f.write_str("A saved password is damaged and can't be read."),
        }
    }
}

impl std::error::Error for VaultError {}

impl From<rusqlite::Error> for VaultError {
    // SQLite's messages never carry bound values, so no secret can leak through them.
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(format!("the saved-logins database failed ({error})"))
    }
}

pub type Result<T, E = VaultError> = std::result::Result<T, E>;

// MARK: Logins and snippets

/// A saved SSH login. A host can have several; host names ignore case.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

/// Identifies a login: the host in lower case, the port and the username (which keeps its case).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoginId {
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl LoginId {
    pub fn new(host: &str, port: u16, username: &str) -> Self {
        Self {
            host: host.to_lowercase(),
            port,
            username: username.to_string(),
        }
    }
}

impl Login {
    pub fn new(host: &str, port: u16, username: &str, password: &str) -> Self {
        Self {
            host: host.to_string(),
            port,
            username: username.to_string(),
            password: password.to_string(),
        }
    }

    pub fn id(&self) -> LoginId {
        LoginId::new(&self.host, self.port, &self.username)
    }

    /// `user@host (port)`, for messages.
    pub fn label(&self) -> String {
        format!("{}@{} ({})", self.username, self.host, self.port)
    }

    /// The checks: a hostname, SSH alias or IP address; a port in 1-65535; a plain username.
    pub fn validate(&self) -> Result<()> {
        if !valid_host(&self.host) {
            return Err(VaultError::Invalid(
                "Enter a valid hostname, SSH alias, or IP address.".into(),
            ));
        }
        if self.port == 0 {
            return Err(VaultError::Invalid("Port must be between 1 and 65535.".into()));
        }
        if !valid_username(&self.username) {
            return Err(VaultError::Invalid("Enter a valid SSH username.".into()));
        }
        Ok(())
    }
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .finish()
    }
}

/// Whether `name` can be logged in with. As in OpenSSH, nothing a shell reads is taken, since ssh hands the name to
/// shells (a ProxyCommand's `%r`, the Windows launcher). `DOMAIN\user`, a Windows host's own form, stays.
pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '\\'])
        && !name.ends_with('\\')
        && name.matches('\\').count() <= 1
        && !name.chars().any(|c| c.is_whitespace() || c.is_control() || "@:&|<>^;`$(){}'\"".contains(c))
}

fn valid_host(host: &str) -> bool {
    if host.contains('\0') {
        return false;
    }
    if host.parse::<std::net::Ipv6Addr>().is_ok() || host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let dns = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    let dotted_number = host.contains('.') && host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    dns && !dotted_number
}

/// Text kept to be typed into a terminal, such as a command or a sudo password. Names ignore case.
#[derive(Clone, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub text: String,
    pub description: String,
}

impl Snippet {
    pub fn new(name: &str, text: &str, description: &str) -> Self {
        Self {
            name: name.to_string(),
            text: text.to_string(),
            description: description.to_string(),
        }
    }

    /// The name in lower case.
    pub fn id(&self) -> String {
        self.name.to_lowercase()
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(VaultError::Invalid("Enter a name.".into()));
        }
        if self.text.is_empty() {
            return Err(VaultError::Invalid("Enter the snippet.".into()));
        }
        Ok(())
    }
}

/// The two kinds of kept text, each in a table of its own: the snippets and the macros.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    Snippets,
    Macros,
}

impl Shelf {
    fn table(self) -> &'static str {
        match self {
            Shelf::Snippets => "passwords",
            Shelf::Macros => "macros",
        }
    }
    fn subject(self) -> Subject {
        match self {
            Shelf::Snippets => Subject::Snippets,
            Shelf::Macros => Subject::Macros,
        }
    }
    fn one(self) -> &'static str {
        match self {
            Shelf::Snippets => "snippet",
            Shelf::Macros => "macro",
        }
    }
}

impl fmt::Debug for Snippet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snippet")
            .field("name", &self.name)
            .field("text", &"<hidden>")
            .field("description", &self.description)
            .finish()
    }
}

/// A readable login and whether it is stored as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedLogin {
    pub login: Login,
    pub plain_text: bool,
}

/// Every login this session can read; the rest are counted, never dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginList {
    /// Ordered by host, then username.
    pub readable: Vec<SavedLogin>,
    /// Encrypted with the Administrator Password, which hasn't been entered.
    pub locked: usize,
    /// Encrypted with a key this app doesn't have: they can only be discarded.
    pub legacy: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSnippet {
    pub snippet: Snippet,
    pub plain_text: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnippetList {
    /// Ordered by name, ignoring case.
    pub readable: Vec<SavedSnippet>,
    pub locked: usize,
}

/// What an import does with a login that is already saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    Overwrite,
    Skip,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportSummary {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
}

// MARK: Protection

/// The stored choice (`meta.protection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// Not chosen yet: the first-use explanation is still due.
    Unset,
    PlainText,
    AdminPassword,
}

impl Protection {
    fn from_meta(value: &str) -> Self {
        match value {
            "plain" => Self::PlainText,
            "password" => Self::AdminPassword,
            _ => Self::Unset,
        }
    }

    fn as_meta(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::PlainText => "plain",
            Self::AdminPassword => "password",
        }
    }
}

/// Where the vault stands this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultState {
    /// No protection chosen yet: nothing can be saved.
    NotChosen,
    PlainText,
    /// An Administrator Password is set and hasn't been entered.
    Locked,
    Unlocked,
}

// MARK: Crypto

/// An AES-256 key, wiped when dropped.
struct VaultKey([u8; 32]);

impl Drop for VaultKey {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

/// An AES-GCM sealed box: ciphertext, nonce and tag.
struct Sealed {
    ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    tag: Vec<u8>,
}

impl Sealed {
    /// nonce (12) + tag (16) + ciphertext, for values kept as one blob.
    fn combined(&self) -> Vec<u8> {
        [self.nonce.as_slice(), &self.tag, &self.ciphertext].concat()
    }

    fn split(data: &[u8]) -> Option<Self> {
        if data.len() < NONCE_LEN + TAG_LEN {
            return None;
        }
        Some(Self {
            nonce: data[..NONCE_LEN].to_vec(),
            tag: data[NONCE_LEN..NONCE_LEN + TAG_LEN].to_vec(),
            ciphertext: data[NONCE_LEN + TAG_LEN..].to_vec(),
        })
    }
}

impl VaultKey {
    fn derive(password: &str, salt: &[u8], rounds: u32) -> Self {
        let mut key = Self([0; 32]);
        pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, rounds, &mut key.0);
        key
    }

    fn random() -> Self {
        let mut key = Self([0; 32]);
        OsRng.fill_bytes(&mut key.0);
        key
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.0))
    }

    fn seal(&self, plain: &str) -> Result<Sealed> {
        let mut nonce = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce);
        let mut ciphertext = self
            .cipher()
            .encrypt(Nonce::from_slice(&nonce), plain.as_bytes())
            .map_err(|_| VaultError::Damaged)?;
        let tag = ciphertext.split_off(ciphertext.len() - TAG_LEN);
        Ok(Sealed {
            ciphertext,
            nonce: nonce.to_vec(),
            tag,
        })
    }

    fn open_bytes(&self, sealed: &Sealed) -> Option<Vec<u8>> {
        if sealed.nonce.len() != NONCE_LEN || sealed.tag.len() != TAG_LEN {
            return None;
        }
        let mut body = [sealed.ciphertext.as_slice(), &sealed.tag].concat();
        let opened = self
            .cipher()
            .decrypt(Nonce::from_slice(&sealed.nonce), body.as_slice())
            .ok();
        wipe(&mut body);
        opened
    }

    fn open(&self, sealed: &Sealed) -> Option<String> {
        let bytes = self.open_bytes(sealed)?;
        String::from_utf8(bytes).map_err(|e| wipe(&mut e.into_bytes())).ok()
    }
}

fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(&*bytes);
}

fn wipe_string(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    wipe(&mut bytes);
}

fn random_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    salt
}

fn is_check_value(text: &str) -> bool {
    text.ends_with(CHECK_SUFFIX)
}

// MARK: Rows

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scheme {
    Plain,
    Admin,
}

impl Scheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Admin => "admin",
        }
    }
}

/// A column's bytes whatever SQLite stored them as, as `sqlite3_column_blob` returns them.
fn bytes(value: ValueRef<'_>) -> Vec<u8> {
    match value {
        ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
        ValueRef::Null => Vec::new(),
        ValueRef::Integer(i) => i.to_string().into_bytes(),
        ValueRef::Real(r) => r.to_string().into_bytes(),
    }
}

fn text(value: ValueRef<'_>) -> String {
    String::from_utf8_lossy(&bytes(value)).into_owned()
}

fn payload(scheme: Scheme, secret: &str, key: Option<&VaultKey>, subject: Subject) -> Result<Sealed> {
    match scheme {
        Scheme::Admin => key.ok_or(VaultError::Locked(subject))?.seal(secret),
        Scheme::Plain => Ok(Sealed {
            ciphertext: secret.as_bytes().to_vec(),
            nonce: Vec::new(),
            tag: Vec::new(),
        }),
    }
}

fn write_login(conn: &Connection, login: &Login, scheme: Scheme, key: Option<&VaultKey>) -> Result<()> {
    let mut sealed = payload(scheme, &login.password, key, Subject::Logins)?;
    // Host names ignore case; the newest spelling replaces any other.
    conn.execute(
        "DELETE FROM logins WHERE LOWER(host) = LOWER(?1) AND host <> ?1 AND port = ?2 AND username = ?3;",
        params![login.host, login.port, login.username],
    )?;
    let result = conn.execute(
        "INSERT INTO logins (host, port, username, ciphertext, nonce, tag, scheme) VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(host, port, username) DO UPDATE SET
             ciphertext = excluded.ciphertext, nonce = excluded.nonce, tag = excluded.tag, scheme = excluded.scheme;",
        params![
            login.host,
            login.port,
            login.username,
            sealed.ciphertext,
            sealed.nonce,
            sealed.tag,
            scheme.as_str()
        ],
    );
    wipe(&mut sealed.ciphertext);
    result?;
    Ok(())
}

fn write_snippet(conn: &Connection, shelf: Shelf, snippet: &Snippet, scheme: Scheme, key: Option<&VaultKey>) -> Result<()> {
    let mut sealed = payload(scheme, &snippet.text, key, shelf.subject())?;
    // The name ignores case; the newest spelling replaces any other.
    let result = conn.execute(
        &format!(
            "INSERT INTO {} (name, description, ciphertext, nonce, tag, scheme) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(name) DO UPDATE SET name = excluded.name, description = excluded.description,
             ciphertext = excluded.ciphertext, nonce = excluded.nonce, tag = excluded.tag, scheme = excluded.scheme;",
            shelf.table()
        ),
        params![
            snippet.name,
            snippet.description,
            sealed.ciphertext,
            sealed.nonce,
            sealed.tag,
            scheme.as_str()
        ],
    );
    wipe(&mut sealed.ciphertext);
    result?;
    Ok(())
}

fn delete_snippet_row(conn: &Connection, shelf: Shelf, name: &str) -> Result<()> {
    conn.execute(&format!("DELETE FROM {} WHERE name = ? COLLATE NOCASE;", shelf.table()), [name])?;
    Ok(())
}

fn set_meta(conn: &Connection, key: &str, value: &[u8]) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
        params![key, value],
    )?;
    Ok(())
}

fn meta(conn: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?;", [key], |r| {
            Ok(bytes(r.get_ref(0)?))
        })
        .optional()?)
}

fn meta_string(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(meta(conn, key)?.map(|v| String::from_utf8_lossy(&v).into_owned()))
}

fn create_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS logins (
            host TEXT NOT NULL,
            port INTEGER NOT NULL,
            username TEXT NOT NULL,
            ciphertext BLOB NOT NULL,
            nonce BLOB NOT NULL,
            tag BLOB NOT NULL,
            PRIMARY KEY (host, port, username)
        );
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS passwords (
            name TEXT NOT NULL PRIMARY KEY COLLATE NOCASE,
            description TEXT NOT NULL DEFAULT '',
            ciphertext BLOB NOT NULL,
            nonce BLOB NOT NULL,
            tag BLOB NOT NULL,
            scheme TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS macros (
            name TEXT NOT NULL PRIMARY KEY COLLATE NOCASE,
            description TEXT NOT NULL DEFAULT '',
            ciphertext BLOB NOT NULL,
            nonce BLOB NOT NULL,
            tag BLOB NOT NULL,
            scheme TEXT NOT NULL
        );",
    )?;
    // Rows without a scheme, or with `keychain`, can't be read here and are marked `legacy`.
    let mut columns = conn.prepare("PRAGMA table_info(logins);")?;
    let has_scheme = columns
        .query_map([], |r| Ok(text(r.get_ref(1)?)))?
        .filter_map(|c| c.ok())
        .any(|c| c == "scheme");
    drop(columns);
    if !has_scheme {
        conn.execute_batch("ALTER TABLE logins ADD COLUMN scheme TEXT NOT NULL DEFAULT 'legacy';")?;
    }
    conn.execute_batch("UPDATE logins SET scheme = 'legacy' WHERE scheme = 'keychain';")?;
    Ok(())
}

// MARK: The vault

/// The login and snippet database, with this session's key while unlocked.
pub struct Vault {
    conn: Connection,
    key: Option<VaultKey>,
    rounds: u32,
    protection: Protection,
    unavailable: Option<String>,
    generation: u64,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("state", &self.state())
            .field("rounds", &self.rounds)
            .field("unavailable", &self.unavailable)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// Opens the app's own database (`paths::logins_db()`), falling back to memory when it can't be opened.
    pub fn open_default() -> Self {
        Self::open(&paths::logins_db())
    }

    /// Opens `path` with the default round count, falling back to memory when it can't be opened.
    pub fn open(path: &Path) -> Self {
        Self::open_with_rounds(path, DEFAULT_ROUNDS)
    }

    /// Like [`Vault::open`], with `rounds` for a new Administrator Password (tests use a low count).
    pub fn open_with_rounds(path: &Path, rounds: u32) -> Self {
        Self::try_open(path, rounds).unwrap_or_else(|error| Self::unavailable(error.to_string()))
    }

    /// Opens `path` (created mode 0600 if missing) or says why it couldn't; `:memory:` opens an in-memory one.
    pub fn try_open(path: &Path, rounds: u32) -> Result<Self> {
        let flags =
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_FULL_MUTEX;
        let conn = Connection::open_with_flags(path, flags)
            .map_err(|e| VaultError::Database(format!("the saved-logins database couldn't be opened ({e})")))?;
        #[cfg(unix)]
        let in_memory = path.as_os_str() == ":memory:";
        #[cfg(unix)]
        if !in_memory {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        // Replaced and deleted passwords are overwritten in the file, not left in its free space.
        conn.execute_batch("PRAGMA secure_delete = ON;")?;
        create_tables(&conn)?;
        #[cfg(unix)]
        if !in_memory {
            // Creating the tables is what makes SQLite write the file.
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let protection = meta_string(&conn, "protection")?.map_or(Protection::Unset, |p| Protection::from_meta(&p));
        Ok(Self {
            conn,
            key: None,
            rounds: rounds.max(1),
            protection,
            unavailable: None,
            generation: 0,
        })
    }

    /// Stands in when the database can't be opened: memory only, never written anywhere, unlocked with a random
    /// key. [`Vault::is_available`] is false, so the UI can disable Manage Logins and say why.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        let conn = Connection::open_in_memory().expect("SQLite can always open an in-memory database");
        create_tables(&conn).expect("SQLite can always create tables in memory");
        Self {
            conn,
            key: Some(VaultKey::random()),
            rounds: DEFAULT_ROUNDS,
            protection: Protection::AdminPassword,
            unavailable: Some(reason.into()),
            generation: 0,
        }
    }

    /// False for the in-memory stand-in.
    pub fn is_available(&self) -> bool {
        self.unavailable.is_none()
    }

    /// Why the database couldn't be opened, for the stand-in.
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// Changes whenever the Administrator Password is created, changed or removed, so windows that show the
    /// vault know to read it again.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn protection(&self) -> Protection {
        self.protection
    }

    pub fn state(&self) -> VaultState {
        match (self.protection, &self.key) {
            (Protection::Unset, _) => VaultState::NotChosen,
            (Protection::PlainText, _) => VaultState::PlainText,
            (Protection::AdminPassword, None) => VaultState::Locked,
            (Protection::AdminPassword, Some(_)) => VaultState::Unlocked,
        }
    }

    pub fn is_locked(&self) -> bool {
        self.state() == VaultState::Locked
    }

    fn write_scheme(&self) -> Scheme {
        if self.protection == Protection::AdminPassword {
            Scheme::Admin
        } else {
            Scheme::Plain
        }
    }

    fn require_writable(&self, subject: Subject) -> Result<()> {
        match self.state() {
            VaultState::NotChosen => Err(VaultError::NotChosen(subject)),
            VaultState::Locked => Err(VaultError::Locked(subject)),
            VaultState::PlainText | VaultState::Unlocked => Ok(()),
        }
    }

    // MARK: Administrator Password

    /// Keeps logins and snippets as plain text, after the user has read why that is a risk.
    pub fn choose_plain_text(&mut self) -> Result<()> {
        if self.protection == Protection::AdminPassword {
            return Err(VaultError::AlreadySet);
        }
        set_meta(&self.conn, "protection", Protection::PlainText.as_meta().as_bytes())?;
        self.protection = Protection::PlainText;
        Ok(())
    }

    /// Creates the Administrator Password, or changes it when one is set (`current` must then be it). Every
    /// readable login and snippet is re-encrypted with the new key in one transaction; a failure changes nothing.
    /// Re-encode outside secrets too: see [`Vault::reprotect`].
    pub fn set_admin_password(&mut self, new: &str, current: Option<&str>) -> Result<()> {
        if new.chars().count() < MIN_ADMIN_PASSWORD_CHARS {
            return Err(VaultError::TooShort);
        }
        if self.protection == Protection::AdminPassword {
            self.unlock(current.ok_or(VaultError::CurrentPasswordNeeded)?)?;
        }
        let salt = random_salt();
        let key = VaultKey::derive(new, &salt, self.rounds);
        let check = key.seal(CHECK_PHRASE)?.combined();
        let mut logins = self.logins()?.readable;
        let mut snippets = self.snippets()?.readable;
        let mut macros = self.macros()?.readable;
        let result = (|| -> Result<()> {
            let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for saved in &logins {
                write_login(&tx, &saved.login, Scheme::Admin, Some(&key))?;
            }
            for saved in &snippets {
                write_snippet(&tx, Shelf::Snippets, &saved.snippet, Scheme::Admin, Some(&key))?;
            }
            for saved in &macros {
                write_snippet(&tx, Shelf::Macros, &saved.snippet, Scheme::Admin, Some(&key))?;
            }
            set_meta(&tx, "salt", &salt)?;
            set_meta(&tx, "iterations", self.rounds.to_string().as_bytes())?;
            set_meta(&tx, "check", &check)?;
            set_meta(&tx, "protection", Protection::AdminPassword.as_meta().as_bytes())?;
            tx.commit()?;
            Ok(())
        })();
        logins.iter_mut().for_each(|s| wipe_string(&mut s.login.password));
        snippets.iter_mut().chain(&mut macros).for_each(|s| wipe_string(&mut s.snippet.text));
        result?;
        self.key = Some(key);
        self.protection = Protection::AdminPassword;
        self.generation += 1;
        // Written afresh, so no plain-text password stays in pages freed before. The password is set either way.
        let _ = self.conn.execute_batch("VACUUM;");
        Ok(())
    }

    /// Removes the Administrator Password after checking `current`: every login and snippet is stored as plain
    /// text again in one transaction, and the salt, round count and check value are deleted.
    pub fn remove_admin_password(&mut self, current: &str) -> Result<()> {
        if self.protection != Protection::AdminPassword {
            return Ok(());
        }
        self.unlock(current)?;
        let mut logins = self.logins()?.readable;
        let mut snippets = self.snippets()?.readable;
        let mut macros = self.macros()?.readable;
        let result = (|| -> Result<()> {
            let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for saved in &logins {
                write_login(&tx, &saved.login, Scheme::Plain, None)?;
            }
            for saved in &snippets {
                write_snippet(&tx, Shelf::Snippets, &saved.snippet, Scheme::Plain, None)?;
            }
            for saved in &macros {
                write_snippet(&tx, Shelf::Macros, &saved.snippet, Scheme::Plain, None)?;
            }
            set_meta(&tx, "protection", Protection::PlainText.as_meta().as_bytes())?;
            tx.execute_batch("DELETE FROM meta WHERE key IN ('salt', 'iterations', 'check');")?;
            tx.commit()?;
            Ok(())
        })();
        logins.iter_mut().for_each(|s| wipe_string(&mut s.login.password));
        snippets.iter_mut().chain(&mut macros).for_each(|s| wipe_string(&mut s.snippet.text));
        result?;
        self.key = None;
        self.protection = Protection::PlainText;
        self.generation += 1;
        Ok(())
    }

    /// The key `password` gives, if it opens the stored check value (and the check value it opened).
    fn candidate(&self, password: &str) -> Result<(VaultKey, String)> {
        let salt = meta(&self.conn, "salt")?.ok_or(VaultError::SettingsMissing)?;
        let check = meta(&self.conn, "check")?.ok_or(VaultError::SettingsMissing)?;
        let rounds = meta_string(&self.conn, "iterations")?
            .and_then(|r| r.parse::<u32>().ok())
            .filter(|r| *r > 0 && (self.rounds != DEFAULT_ROUNDS || *r >= MIN_ROUNDS))
            .ok_or(VaultError::SettingsMissing)?;
        let key = VaultKey::derive(password, &salt, rounds);
        match Sealed::split(&check).and_then(|sealed| key.open(&sealed)) {
            Some(opened) if is_check_value(&opened) => Ok((key, opened)),
            _ => Err(VaultError::WrongPassword),
        }
    }

    /// Unlocks logins and snippets for this session. A wrong password changes nothing.
    pub fn unlock(&mut self, password: &str) -> Result<()> {
        if self.protection != Protection::AdminPassword {
            return Ok(());
        }
        let (key, opened) = self.candidate(password)?;
        // A check value in an older format is replaced with the current one.
        if opened != CHECK_PHRASE
            && let Ok(sealed) = key.seal(CHECK_PHRASE)
        {
            let _ = set_meta(&self.conn, "check", &sealed.combined());
        }
        self.key = Some(key);
        Ok(())
    }

    /// Forgets the key until the Administrator Password is entered again.
    pub fn lock(&mut self) {
        if self.protection == Protection::AdminPassword && matches!(meta(&self.conn, "salt"), Ok(Some(_))) {
            self.key = None;
        }
    }

    /// Whether `password` is the Administrator Password, without changing the lock state.
    pub fn verify(&self, password: &str) -> bool {
        self.candidate(password).is_ok()
    }

    // MARK: Logins

    /// Every login this session can read, plus counts of those it can't.
    pub fn logins(&self) -> Result<LoginList> {
        let mut stmt = self.conn.prepare(
            "SELECT host, port, username, ciphertext, nonce, tag, scheme FROM logins ORDER BY host, username;",
        )?;
        let mut rows = stmt.query([])?;
        let mut list = LoginList::default();
        while let Some(row) = rows.next()? {
            let host = text(row.get_ref(0)?);
            let port = u16::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
            let username = text(row.get_ref(2)?);
            let mut sealed = Sealed {
                ciphertext: bytes(row.get_ref(3)?),
                nonce: bytes(row.get_ref(4)?),
                tag: bytes(row.get_ref(5)?),
            };
            match text(row.get_ref(6)?).as_str() {
                "plain" => {
                    let password = String::from_utf8_lossy(&sealed.ciphertext).into_owned();
                    list.readable.push(SavedLogin {
                        login: Login {
                            host,
                            port,
                            username,
                            password,
                        },
                        plain_text: true,
                    });
                }
                "admin" => match self.key.as_ref().and_then(|k| k.open(&sealed)) {
                    Some(password) => {
                        list.readable.push(SavedLogin {
                            login: Login {
                                host,
                                port,
                                username,
                                password,
                            },
                            plain_text: false,
                        });
                    }
                    None => list.locked += 1,
                },
                _ => list.legacy += 1,
            }
            wipe(&mut sealed.ciphertext);
        }
        Ok(list)
    }

    /// The readable login with this identity.
    pub fn login(&self, id: &LoginId) -> Result<Option<Login>> {
        Ok(self
            .logins()?
            .readable
            .into_iter()
            .map(|s| s.login)
            .find(|l| l.id() == *id))
    }

    /// The saved password for `username@host:port` (host ignores case), if it is readable.
    pub fn password_for(&self, username: &str, host: &str, port: u16) -> Result<Option<String>> {
        Ok(self.login(&LoginId::new(host, port, username))?.map(|l| l.password))
    }

    /// Every readable login for `host` (ignoring case), on any port.
    pub fn logins_for_host(&self, host: &str) -> Result<Vec<Login>> {
        let host = host.to_lowercase();
        Ok(self
            .logins()?
            .readable
            .into_iter()
            .map(|s| s.login)
            .filter(|l| l.host.to_lowercase() == host)
            .collect())
    }

    /// Adds a login, or replaces the one with the same identity.
    pub fn save_login(&mut self, login: &Login) -> Result<()> {
        login.validate()?;
        self.require_writable(Subject::Logins)?;
        write_login(&self.conn, login, self.write_scheme(), self.key.as_ref())
    }

    /// Saves an edited login; when its host, port or username changed, the `original` entry goes (one transaction).
    pub fn update_login(&mut self, original: &LoginId, login: &Login) -> Result<()> {
        login.validate()?;
        self.require_writable(Subject::Logins)?;
        let scheme = self.write_scheme();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_login(&tx, login, scheme, self.key.as_ref())?;
        if *original != login.id() {
            tx.execute(
                "DELETE FROM logins WHERE LOWER(host) = LOWER(?) AND port = ? AND username = ?;",
                params![original.host, original.port, original.username],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the login with this identity (host ignores case), readable or not.
    pub fn delete_login(&mut self, id: &LoginId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM logins WHERE LOWER(host) = LOWER(?) AND port = ? AND username = ?;",
            params![id.host, id.port, id.username],
        )?;
        Ok(())
    }

    /// Permanently deletes `legacy` logins, which can't be read.
    pub fn discard_legacy(&mut self) -> Result<()> {
        self.conn.execute_batch("DELETE FROM logins WHERE scheme = 'legacy';")?;
        Ok(())
    }

    /// Saves every login or none: all are validated first, then written in one transaction.
    pub fn import_logins(&mut self, logins: &[Login], policy: ConflictPolicy) -> Result<ImportSummary> {
        for login in logins {
            login
                .validate()
                .map_err(|e| VaultError::Invalid(format!("{}: {e}", login.label())))?;
        }
        self.require_writable(Subject::Logins)?;
        let scheme = self.write_scheme();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut summary = ImportSummary::default();
        for login in logins {
            let exists = tx
                .query_row(
                    "SELECT 1 FROM logins WHERE LOWER(host) = LOWER(?) AND port = ? AND username = ? AND scheme <> 'legacy';",
                    params![login.host, login.port, login.username],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            match (exists, policy) {
                (false, _) => summary.added += 1,
                (true, ConflictPolicy::Overwrite) => summary.updated += 1,
                (true, ConflictPolicy::Skip) => {
                    summary.skipped += 1;
                    continue;
                }
                (true, ConflictPolicy::Fail) => {
                    return Err(VaultError::Conflict(format!(
                        "A login for {} already exists.",
                        login.label()
                    )));
                }
            }
            write_login(&tx, login, scheme, self.key.as_ref())?;
        }
        tx.commit()?;
        Ok(summary)
    }

    // MARK: Snippets

    /// Every snippet this session can read, plus a count of those it can't.
    pub fn snippets(&self) -> Result<SnippetList> {
        self.shelf(Shelf::Snippets)
    }

    /// Every macro this session can read, its steps as text (`macros::from_text`), plus a count of the others.
    pub fn macros(&self) -> Result<SnippetList> {
        self.shelf(Shelf::Macros)
    }

    fn shelf(&self, shelf: Shelf) -> Result<SnippetList> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT name, description, ciphertext, nonce, tag, scheme FROM {} ORDER BY name COLLATE NOCASE;",
            shelf.table()
        ))?;
        let mut rows = stmt.query([])?;
        let mut list = SnippetList::default();
        while let Some(row) = rows.next()? {
            let name = text(row.get_ref(0)?);
            let description = text(row.get_ref(1)?);
            let mut sealed = Sealed {
                ciphertext: bytes(row.get_ref(2)?),
                nonce: bytes(row.get_ref(3)?),
                tag: bytes(row.get_ref(4)?),
            };
            if text(row.get_ref(5)?) == "plain" {
                let text = String::from_utf8_lossy(&sealed.ciphertext).into_owned();
                list.readable.push(SavedSnippet {
                    snippet: Snippet {
                        name,
                        text,
                        description,
                    },
                    plain_text: true,
                });
            } else {
                match self.key.as_ref().and_then(|k| k.open(&sealed)) {
                    Some(text) => list.readable.push(SavedSnippet {
                        snippet: Snippet {
                            name,
                            text,
                            description,
                        },
                        plain_text: false,
                    }),
                    None => list.locked += 1,
                }
            }
            wipe(&mut sealed.ciphertext);
        }
        Ok(list)
    }

    /// The readable snippet called `name` (ignoring case).
    pub fn snippet(&self, name: &str) -> Result<Option<Snippet>> {
        let id = name.trim().to_lowercase();
        Ok(self
            .snippets()?
            .readable
            .into_iter()
            .map(|s| s.snippet)
            .find(|s| s.id() == id))
    }

    /// The text of the snippet called `name` (ignoring case), if it is readable.
    pub fn snippet_text(&self, name: &str) -> Result<Option<String>> {
        Ok(self.snippet(name)?.map(|s| s.text))
    }

    /// Saves a snippet (its name trimmed). `replacing` is the name it had before an edit: a renamed snippet
    /// replaces the old one. Another snippet with the same name, ignoring case, is refused.
    pub fn save_snippet(&mut self, snippet: &Snippet, replacing: Option<&str>) -> Result<()> {
        let mut snippet = snippet.clone();
        snippet.name = snippet.name.trim().to_string();
        let result = self.save_trimmed(Shelf::Snippets, &snippet, replacing);
        wipe_string(&mut snippet.text);
        result
    }

    /// Saves a macro's steps under `name` (trimmed). Another macro with the same name, ignoring case, is refused.
    pub fn save_macro(&mut self, name: &str, steps: &str) -> Result<()> {
        let mut kept = Snippet::new(name.trim(), steps, "");
        let result = self.save_trimmed(Shelf::Macros, &kept, None);
        wipe_string(&mut kept.text);
        result
    }

    /// Gives a readable macro another name.
    pub fn rename_macro(&mut self, name: &str, new: &str) -> Result<()> {
        let Some(mut steps) = self.macro_steps(name)? else {
            return Err(VaultError::Locked(Subject::Macros));
        };
        let mut kept = Snippet::new(new.trim(), &steps, "");
        let result = self.save_trimmed(Shelf::Macros, &kept, Some(name.trim()));
        wipe_string(&mut kept.text);
        wipe_string(&mut steps);
        result
    }

    /// The steps of the macro called `name` (ignoring case), if it is readable.
    pub fn macro_steps(&self, name: &str) -> Result<Option<String>> {
        let id = name.trim().to_lowercase();
        Ok(self.macros()?.readable.into_iter().map(|s| s.snippet).find(|s| s.id() == id).map(|s| s.text))
    }

    /// The macros' names, which can be read without the Administrator Password.
    pub fn macro_names(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT name FROM macros ORDER BY name COLLATE NOCASE;")?;
        let names = stmt.query_map([], |r| Ok(text(r.get_ref(0)?)))?.filter_map(|n| n.ok()).collect();
        Ok(names)
    }

    /// Deletes the macro called `name` (ignoring case).
    pub fn delete_macro(&mut self, name: &str) -> Result<()> {
        delete_snippet_row(&self.conn, Shelf::Macros, name.trim())
    }

    fn save_trimmed(&mut self, shelf: Shelf, snippet: &Snippet, replacing: Option<&str>) -> Result<()> {
        snippet.validate()?;
        self.require_writable(shelf.subject())?;
        let id = snippet.id();
        let original = replacing.map(str::to_lowercase);
        let taken = self
            .conn
            .query_row(
                &format!("SELECT 1 FROM {} WHERE name = ? COLLATE NOCASE;", shelf.table()),
                [&snippet.name],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if taken && original.as_deref() != Some(id.as_str()) {
            return Err(VaultError::Conflict(format!(
                "A {} is already called “{}”.",
                shelf.one(),
                snippet.name
            )));
        }
        let scheme = self.write_scheme();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(original) = original.as_deref().filter(|o| *o != id) {
            delete_snippet_row(&tx, shelf, original)?;
        }
        write_snippet(&tx, shelf, snippet, scheme, self.key.as_ref())?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes the snippet called `name` (ignoring case).
    pub fn delete_snippet(&mut self, name: &str) -> Result<()> {
        delete_snippet_row(&self.conn, Shelf::Snippets, name.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::Aead;
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
    use rusqlite::{Connection, params};
    use std::path::PathBuf;

    const ROUNDS: u32 = 1_000;

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("logins.sqlite3");
        (dir, path)
    }

    fn open(path: &Path) -> Vault {
        Vault::try_open(path, ROUNDS).expect("open vault")
    }

    fn login(host: &str, port: u16, username: &str, password: &str) -> Login {
        Login::new(host, port, username, password)
    }

    fn file_contains(path: &Path, text: &str) -> bool {
        let data = std::fs::read(path).expect("read db");
        data.windows(text.len()).any(|w| w == text.as_bytes())
    }

    fn passwords(vault: &Vault) -> Vec<String> {
        let mut all: Vec<String> = vault
            .logins()
            .expect("logins")
            .readable
            .into_iter()
            .map(|s| s.login.password)
            .collect();
        all.sort();
        all
    }

    #[test]
    fn nothing_is_saved_until_protection_is_chosen_then_plain_text_is_readable() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        assert_eq!(vault.state(), VaultState::NotChosen);
        let l = login("nas.local", 22, "admin", "plain,pa\"ss");
        assert_eq!(vault.save_login(&l), Err(VaultError::NotChosen(Subject::Logins)));

        vault.choose_plain_text().expect("plain text");
        vault.save_login(&l).expect("save");
        drop(vault);
        let reopened = open(&path);
        assert_eq!(reopened.state(), VaultState::PlainText);
        let list = reopened.logins().expect("logins");
        assert_eq!(
            list.readable,
            vec![SavedLogin {
                login: l,
                plain_text: true
            }]
        );
        assert!(file_contains(&path, "plain,pa\"ss"));
    }

    #[test]
    fn creating_the_admin_password_encrypts_existing_logins_and_locks_at_next_open() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        vault
            .save_login(&login("a.example", 22, "u", "first-secret"))
            .expect("save");
        assert!(file_contains(&path, "first-secret"));

        assert_eq!(vault.set_admin_password("short", None), Err(VaultError::TooShort));
        vault.set_admin_password("correct horse", None).expect("create");
        assert_eq!(vault.state(), VaultState::Unlocked);
        vault
            .save_login(&login("b.example", 2222, "u", "second-secret"))
            .expect("save");
        assert_eq!(vault.logins().expect("logins").readable.len(), 2);
        assert!(vault.logins().expect("logins").readable.iter().all(|s| !s.plain_text));
        drop(vault);

        assert!(!file_contains(&path, "first-secret"));
        assert!(!file_contains(&path, "second-secret"));
        assert!(!file_contains(&path, "correct horse"));

        let mut reopened = open(&path);
        assert_eq!(reopened.state(), VaultState::Locked);
        let list = reopened.logins().expect("logins");
        assert!(list.readable.is_empty());
        assert_eq!(list.locked, 2);
        assert_eq!(reopened.unlock("wrong password"), Err(VaultError::WrongPassword));
        assert_eq!(reopened.state(), VaultState::Locked);
        assert_eq!(
            reopened.save_login(&login("c", 22, "u", "x")),
            Err(VaultError::Locked(Subject::Logins))
        );

        reopened.unlock("correct horse").expect("unlock");
        assert_eq!(passwords(&reopened), vec!["first-secret", "second-secret"]);
        assert!(reopened.verify("correct horse"));
        assert!(!reopened.verify("nope"));

        reopened.lock();
        assert_eq!(reopened.state(), VaultState::Locked);
        assert!(reopened.logins().expect("logins").readable.is_empty());
        // verify never unlocks.
        assert!(reopened.verify("correct horse"));
        assert_eq!(reopened.state(), VaultState::Locked);
    }

    #[test]
    fn plain_text_cannot_be_chosen_over_an_admin_password() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.set_admin_password("12345678", None).expect("create");
        assert_eq!(vault.choose_plain_text(), Err(VaultError::AlreadySet));
    }

    #[test]
    fn changing_the_admin_password_reencrypts_logins_and_snippets() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.set_admin_password("old password", None).expect("create");
        vault.save_login(&login("h", 22, "u", "kept")).expect("save");
        vault
            .save_snippet(&Snippet::new("sudo", "snippet-secret", "for sudo"), None)
            .expect("snippet");
        assert_eq!(
            vault.set_admin_password("new password", None),
            Err(VaultError::CurrentPasswordNeeded)
        );
        assert_eq!(
            vault.set_admin_password("new password", Some("not it")),
            Err(VaultError::WrongPassword)
        );
        vault
            .set_admin_password("new password", Some("old password"))
            .expect("change");
        drop(vault);

        let mut reopened = open(&path);
        assert_eq!(reopened.unlock("old password"), Err(VaultError::WrongPassword));
        reopened.unlock("new password").expect("unlock");
        assert_eq!(passwords(&reopened), vec!["kept"]);
        assert_eq!(
            reopened.snippet_text("SUDO").expect("text").as_deref(),
            Some("snippet-secret")
        );
    }

    #[test]
    fn removing_the_admin_password_stores_everything_as_plain_text() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.set_admin_password("old password", None).expect("create");
        vault.save_login(&login("h", 22, "u", "now-plain")).expect("save");
        vault
            .save_snippet(&Snippet::new("cmd", "snippet-plain", ""), None)
            .expect("snippet");
        assert_eq!(vault.remove_admin_password("wrong one"), Err(VaultError::WrongPassword));
        assert_eq!(vault.state(), VaultState::Unlocked);
        vault.remove_admin_password("old password").expect("remove");
        assert_eq!(vault.state(), VaultState::PlainText);
        drop(vault);

        assert!(file_contains(&path, "now-plain"));
        assert!(file_contains(&path, "snippet-plain"));
        let conn = Connection::open(&path).expect("raw");
        let keys: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM meta WHERE key IN ('salt', 'iterations', 'check')",
                [],
                |r| r.get(0),
            )
            .expect("count");
        assert_eq!(keys, 0);
        let reopened = open(&path);
        assert_eq!(reopened.state(), VaultState::PlainText);
        assert!(reopened.logins().expect("logins").readable[0].plain_text);
    }

    #[test]
    fn hosts_ignore_case_and_a_host_keeps_several_logins() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        vault
            .save_login(&login("Server.Example", 22, "root", "one"))
            .expect("save");
        vault
            .save_login(&login("server.example", 22, "root", "two"))
            .expect("save");
        vault
            .save_login(&login("SERVER.example", 22, "deploy", "three"))
            .expect("save");
        vault
            .save_login(&login("server.example", 2222, "root", "four"))
            .expect("save");

        let list = vault.logins().expect("logins").readable;
        assert_eq!(list.len(), 3);
        // The newest spelling replaces any other.
        assert!(
            list.iter()
                .any(|s| s.login.host == "server.example" && s.login.username == "root" && s.login.password == "two")
        );
        assert_eq!(
            vault
                .password_for("root", "SeRvEr.ExAmPlE", 22)
                .expect("lookup")
                .as_deref(),
            Some("two")
        );
        assert_eq!(
            vault.password_for("Root", "server.example", 22).expect("lookup"),
            None,
            "usernames keep case"
        );
        assert_eq!(vault.logins_for_host("SERVER.EXAMPLE").expect("host").len(), 3);
        assert_eq!(login("A.b", 22, "u", "").id(), LoginId::new("a.B", 22, "u"));

        vault
            .delete_login(&LoginId::new("SERVER.EXAMPLE", 22, "root"))
            .expect("delete");
        assert_eq!(vault.password_for("root", "server.example", 22).expect("lookup"), None);
        assert_eq!(vault.logins().expect("logins").readable.len(), 2);
    }

    #[test]
    fn editing_a_login_that_changes_its_identity_replaces_the_old_one() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        let old = login("old.host", 22, "me", "pw");
        vault.save_login(&old).expect("save");
        vault
            .update_login(&old.id(), &login("new.host", 22, "me", "pw2"))
            .expect("update");
        let list = vault.logins().expect("logins").readable;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].login.host, "new.host");
        // An invalid edit leaves the original in place.
        assert!(matches!(
            vault.update_login(&LoginId::new("new.host", 22, "me"), &login("bad host!", 22, "me", "x")),
            Err(VaultError::Invalid(_))
        ));
        assert_eq!(
            vault
                .login(&LoginId::new("NEW.host", 22, "me"))
                .expect("get")
                .map(|l| l.password)
                .as_deref(),
            Some("pw2")
        );
    }

    #[test]
    fn logins_are_validated_like_the_mac_app() {
        for host in [
            "example.com",
            "nas",
            "my_alias",
            "192.168.1.2",
            "::1",
            "fe80::1",
            "a-b.c",
        ] {
            assert!(login(host, 22, "u", "").validate().is_ok(), "{host}");
        }
        for host in [
            "",
            "-a.com",
            "a-.com",
            "a..b",
            "1.2.3",
            "999.1.1.1",
            "a b",
            "a\0b",
            "ex@mple",
        ] {
            assert!(login(host, 22, "u", "").validate().is_err(), "{host:?}");
        }
        assert!(login("h", 0, "u", "").validate().is_err());
        for user in ["", "-o", "a@b", "a b", "a\tb", "a\u{7}b"] {
            assert!(login("h", 22, user, "").validate().is_err(), "{user:?}");
        }
    }

    #[test]
    fn snippets_have_unique_case_insensitive_names_and_encrypted_text() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        assert_eq!(
            vault.save_snippet(&Snippet::new("a", "b", ""), None),
            Err(VaultError::NotChosen(Subject::Snippets))
        );
        vault.set_admin_password("admin password", None).expect("create");
        assert!(matches!(
            vault.save_snippet(&Snippet::new("  ", "text", ""), None),
            Err(VaultError::Invalid(_))
        ));
        assert!(matches!(
            vault.save_snippet(&Snippet::new("n", "", ""), None),
            Err(VaultError::Invalid(_))
        ));
        vault
            .save_snippet(
                &Snippet::new(" Sudo ", "hidden-snippet-text", "visible description"),
                None,
            )
            .expect("save");
        assert!(matches!(
            vault.save_snippet(&Snippet::new("SUDO", "x", ""), None),
            Err(VaultError::Conflict(_))
        ));
        // Editing under a new spelling of the same name replaces it.
        vault
            .save_snippet(
                &Snippet::new("SUDO", "hidden-snippet-text2", "visible description"),
                Some("sudo"),
            )
            .expect("respell");
        vault.save_snippet(&Snippet::new("other", "y", ""), None).expect("save");
        assert!(matches!(
            vault.save_snippet(&Snippet::new("Other", "z", ""), Some("sudo")),
            Err(VaultError::Conflict(_))
        ));
        // Renaming drops the old name.
        vault
            .save_snippet(
                &Snippet::new("root", "hidden-snippet-text3", "visible description"),
                Some("SUDO"),
            )
            .expect("rename");
        let list = vault.snippets().expect("snippets");
        let names: Vec<_> = list.readable.iter().map(|s| s.snippet.name.as_str()).collect();
        assert_eq!(names, vec!["other", "root"]);
        assert!(list.readable.iter().all(|s| !s.plain_text));
        assert_eq!(
            vault.snippet("ROOT").expect("get").map(|s| s.description).as_deref(),
            Some("visible description")
        );
        drop(vault);

        assert!(file_contains(&path, "visible description"));
        assert!(!file_contains(&path, "hidden-snippet-text"));
        let mut reopened = open(&path);
        let locked = reopened.snippets().expect("snippets");
        assert_eq!((locked.readable.len(), locked.locked), (0, 2));
        assert_eq!(
            reopened.save_snippet(&Snippet::new("x", "y", ""), None),
            Err(VaultError::Locked(Subject::Snippets))
        );
        reopened.unlock("admin password").expect("unlock");
        assert_eq!(
            reopened.snippet_text("root").expect("text").as_deref(),
            Some("hidden-snippet-text3")
        );
        reopened.delete_snippet("ROOT").expect("delete");
        assert_eq!(reopened.snippet_text("root").expect("text"), None);
    }

    #[test]
    fn import_is_all_or_nothing_and_follows_the_conflict_policy() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        vault
            .save_login(&login("critical.prod", 22, "sysadmin", "do_not_lose_me"))
            .expect("save");

        let bad = [
            login("valid.host", 22, "alice", "s1"),
            login("bad host", 22, "bob", "s2"),
        ];
        assert!(vault.import_logins(&bad, ConflictPolicy::Overwrite).is_err());
        assert_eq!(vault.logins().expect("logins").readable.len(), 1);

        let batch = [
            login("CRITICAL.prod", 22, "sysadmin", "replaced"),
            login("new.host", 22, "alice", "s1"),
        ];
        assert!(matches!(
            vault.import_logins(&batch, ConflictPolicy::Fail),
            Err(VaultError::Conflict(_))
        ));
        assert_eq!(
            vault.logins().expect("logins").readable.len(),
            1,
            "a conflict rolls back everything"
        );
        let skip = vault.import_logins(&batch, ConflictPolicy::Skip).expect("skip");
        assert_eq!(
            skip,
            ImportSummary {
                added: 1,
                updated: 0,
                skipped: 1
            }
        );
        assert_eq!(
            vault
                .password_for("sysadmin", "critical.prod", 22)
                .expect("get")
                .as_deref(),
            Some("do_not_lose_me")
        );
        let overwrite = vault
            .import_logins(&batch, ConflictPolicy::Overwrite)
            .expect("overwrite");
        assert_eq!(
            overwrite,
            ImportSummary {
                added: 0,
                updated: 2,
                skipped: 0
            }
        );
        assert_eq!(
            vault
                .password_for("sysadmin", "critical.prod", 22)
                .expect("get")
                .as_deref(),
            Some("replaced")
        );
    }

    #[test]
    fn a_database_that_cannot_be_opened_falls_back_to_memory() {
        let (dir, _) = scratch();
        let path = dir.path().join("missing-folder").join("logins.sqlite3");
        let mut vault = Vault::open_with_rounds(&path, ROUNDS);
        assert!(!vault.is_available());
        assert!(vault.unavailable_reason().is_some());
        vault
            .save_login(&login("h", 22, "u", "memory-only"))
            .expect("works in memory");
        assert_eq!(
            vault.password_for("u", "h", 22).expect("get").as_deref(),
            Some("memory-only")
        );
        assert!(!path.exists());

        let (_dir2, good) = scratch();
        let vault = Vault::open_with_rounds(&good, ROUNDS);
        assert!(vault.is_available() && vault.unavailable_reason().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_database_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn secrets_never_show_in_debug_output_or_errors() {
        let l = login("h", 22, "u", "top-secret-pw");
        assert!(!format!("{l:?}").contains("top-secret-pw"));
        let s = Snippet::new("n", "top-secret-pw", "d");
        assert!(!format!("{s:?}").contains("top-secret-pw"));
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.set_admin_password("top-secret-admin", None).expect("create");
        let err = vault
            .set_admin_password("another-secret", Some("top-secret-admin-typo"))
            .expect_err("wrong");
        assert!(!err.to_string().contains("secret"));
    }

    // --- Rows sealed directly, as the file stores them ---

    /// AES-GCM sealed the way the file stores it: ciphertext, nonce and tag as separate pieces.
    fn raw_seal(key: &[u8; 32], nonce: [u8; 12], plain: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let cipher = Aes256Gcm::new_from_slice(key).expect("key");
        let mut out = cipher
            .encrypt(Nonce::from_slice(&nonce), plain.as_bytes())
            .expect("seal");
        let tag = out.split_off(out.len() - 16);
        (out, nonce.to_vec(), tag)
    }

    fn raw_key(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
        let mut key = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt, rounds, &mut key);
        key
    }

    /// The `CREATE TABLE` statements, written out by hand rather than by the vault module.
    fn raw_schema(conn: &Connection) {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS logins (
                host TEXT NOT NULL, port INTEGER NOT NULL, username TEXT NOT NULL,
                ciphertext BLOB NOT NULL, nonce BLOB NOT NULL, tag BLOB NOT NULL,
                PRIMARY KEY (host, port, username));
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS passwords (
                name TEXT NOT NULL PRIMARY KEY COLLATE NOCASE, description TEXT NOT NULL DEFAULT '',
                ciphertext BLOB NOT NULL, nonce BLOB NOT NULL, tag BLOB NOT NULL, scheme TEXT NOT NULL);
            ALTER TABLE logins ADD COLUMN scheme TEXT NOT NULL DEFAULT 'legacy';",
        )
        .expect("schema");
    }

    #[test]
    fn a_database_written_by_the_mac_app_opens_unchanged() {
        let (_dir, path) = scratch();
        let salt = [7u8; 16];
        let key = raw_key("mac admin pw", &salt, 2_000);
        {
            let conn = Connection::open(&path).expect("raw");
            raw_schema(&conn);
            let (c, n, t) = raw_seal(&key, [1; 12], "mac-secret");
            conn.execute(
                "INSERT INTO logins VALUES ('Mac.Host', 22, 'herb', ?1, ?2, ?3, 'admin')",
                params![c, n, t],
            )
            .expect("row");
            conn.execute(
                "INSERT INTO logins VALUES ('plain.host', 2200, 'p', ?1, ?2, ?3, 'plain')",
                params![b"plain-pw".to_vec(), Vec::<u8>::new(), Vec::<u8>::new()],
            )
            .expect("row");
            let (c, n, t) = raw_seal(&key, [2; 12], "snippet-mac");
            conn.execute(
                "INSERT INTO passwords VALUES ('Sudo', 'desc', ?1, ?2, ?3, 'admin')",
                params![c, n, t],
            )
            .expect("snippet");
            // A check value in the older format: another prefix, same suffix; stored as nonce + tag + ciphertext.
            let (c, n, t) = raw_seal(&key, [3; 12], "hterm-admin-password-check-v1");
            let check = [n, t, c].concat();
            for (k, v) in [
                ("salt", salt.to_vec()),
                ("iterations", b"2000".to_vec()),
                ("check", check.clone()),
                ("protection", b"password".to_vec()),
            ] {
                conn.execute("INSERT INTO meta VALUES (?1, ?2)", params![k, v])
                    .expect("meta");
            }
        }

        let mut vault = open(&path);
        assert_eq!(vault.state(), VaultState::Locked);
        let locked = vault.logins().expect("logins");
        assert_eq!((locked.readable.len(), locked.locked), (1, 1));
        assert_eq!(vault.unlock("wrong"), Err(VaultError::WrongPassword));
        vault
            .unlock("mac admin pw")
            .expect("unlock with the stored round count");
        assert_eq!(
            vault.password_for("herb", "mac.host", 22).expect("get").as_deref(),
            Some("mac-secret")
        );
        assert_eq!(
            vault.password_for("p", "plain.host", 2200).expect("get").as_deref(),
            Some("plain-pw")
        );
        assert_eq!(
            vault.snippet_text("sudo").expect("text").as_deref(),
            Some("snippet-mac")
        );
        drop(vault);

        // The old check value was replaced with the current phrase, still under the same key.
        let conn = Connection::open(&path).expect("raw");
        let check: Vec<u8> = conn
            .query_row("SELECT value FROM meta WHERE key = 'check'", [], |r| r.get(0))
            .expect("check");
        let cipher = Aes256Gcm::new_from_slice(&key).expect("key");
        let opened = cipher
            .decrypt(
                Nonce::from_slice(&check[..12]),
                [&check[28..], &check[12..28]].concat().as_slice(),
            )
            .expect("open");
        assert_eq!(opened, b"herbsterminal-admin-password-check-v1");
    }

    #[test]
    fn a_database_written_here_has_the_mac_app_layout() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.set_admin_password("rust admin pw", None).expect("create");
        vault
            .save_login(&login("Rust.Host", 22, "herb", "rust-secret"))
            .expect("save");
        vault
            .save_snippet(&Snippet::new("Cmd", "snippet-rust", "about"), None)
            .expect("snippet");
        drop(vault);

        // Read it back by hand, without the vault module.
        let conn = Connection::open(&path).expect("raw");
        let meta = |k: &str| -> Vec<u8> {
            conn.query_row("SELECT value FROM meta WHERE key = ?1", [k], |r| r.get(0))
                .expect(k)
        };
        assert_eq!(meta("protection"), b"password");
        assert_eq!(meta("iterations"), ROUNDS.to_string().as_bytes());
        let salt = meta("salt");
        assert_eq!(salt.len(), 16);
        let key = raw_key("rust admin pw", &salt, ROUNDS);
        let cipher = Aes256Gcm::new_from_slice(&key).expect("key");
        let open_split = |c: &[u8], n: &[u8], t: &[u8]| -> String {
            assert_eq!((n.len(), t.len()), (12, 16));
            String::from_utf8(
                cipher
                    .decrypt(Nonce::from_slice(n), [c, t].concat().as_slice())
                    .expect("open"),
            )
            .expect("utf8")
        };
        let check = meta("check");
        assert_eq!(
            open_split(&check[28..], &check[..12], &check[12..28]),
            "herbsterminal-admin-password-check-v1"
        );
        let (host, port, user, c, n, t, scheme): (String, i64, String, Vec<u8>, Vec<u8>, Vec<u8>, String) = conn
            .query_row(
                "SELECT host, port, username, ciphertext, nonce, tag, scheme FROM logins",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .expect("row");
        assert_eq!(
            (host.as_str(), port, user.as_str(), scheme.as_str()),
            ("Rust.Host", 22, "herb", "admin")
        );
        assert_eq!(open_split(&c, &n, &t), "rust-secret");
        let (name, desc, c, n, t, scheme): (String, String, Vec<u8>, Vec<u8>, Vec<u8>, String) = conn
            .query_row(
                "SELECT name, description, ciphertext, nonce, tag, scheme FROM passwords",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .expect("snippet");
        assert_eq!(
            (name.as_str(), desc.as_str(), scheme.as_str()),
            ("Cmd", "about", "admin")
        );
        assert_eq!(open_split(&c, &n, &t), "snippet-rust");
    }

    #[test]
    fn unreadable_logins_from_earlier_builds_are_counted_and_can_be_discarded() {
        let (_dir, path) = scratch();
        {
            let conn = Connection::open(&path).expect("raw");
            conn.execute_batch("CREATE TABLE logins (host TEXT NOT NULL, port INTEGER NOT NULL, username TEXT NOT NULL, ciphertext BLOB NOT NULL, nonce BLOB NOT NULL, tag BLOB NOT NULL, PRIMARY KEY (host, port, username));").expect("old table");
            let (c, n, t) = raw_seal(&[9; 32], [0; 12], "legacy-secret");
            conn.execute(
                "INSERT INTO logins VALUES ('old.host', 22, 'me', ?1, ?2, ?3)",
                params![c, n, t],
            )
            .expect("row");
        }
        let mut vault = open(&path);
        let list = vault.logins().expect("logins");
        assert_eq!((list.legacy, list.readable.len()), (1, 0));
        vault.set_admin_password("admin password", None).expect("create");
        assert_eq!(vault.logins().expect("logins").legacy, 1);
        vault.save_login(&login("new.host", 22, "me", "fresh")).expect("save");
        vault.discard_legacy().expect("discard");
        let list = vault.logins().expect("logins");
        assert_eq!(list.legacy, 0);
        assert_eq!(
            list.readable.iter().map(|s| s.login.host.as_str()).collect::<Vec<_>>(),
            vec!["new.host"]
        );
    }

    #[test]
    fn key_derivation_and_sealing_match_the_standard_algorithms() {
        // RFC 7914 section 11, PBKDF2-HMAC-SHA256 ("passwd", "salt", 1 round), first 32 bytes.
        let key = VaultKey::derive("passwd", b"salt", 1);
        assert_eq!(
            key.0,
            [
                0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f, 0xec, 0x16, 0x91, 0xc2, 0x25, 0x44, 0xb6, 0x05, 0xf9,
                0x41, 0x85, 0x21, 0x6d, 0xde, 0x04, 0x65, 0xe6, 0x8b, 0x9d, 0x57, 0xc2, 0x0d, 0xac, 0xbc
            ]
        );
        // GCM specification test case 14: zero key, zero nonce, 16 zero bytes.
        let zero = VaultKey([0; 32]);
        let sealed = Sealed {
            ciphertext: vec![
                0xce, 0xa7, 0x40, 0x3d, 0x4d, 0x60, 0x6b, 0x6e, 0x07, 0x4e, 0xc5, 0xd3, 0xba, 0xf3, 0x9d, 0x18,
            ],
            nonce: vec![0; 12],
            tag: vec![
                0xd0, 0xd1, 0xc8, 0xa7, 0x99, 0x99, 0x6b, 0xf0, 0x26, 0x5b, 0x98, 0xb5, 0xd4, 0x8a, 0xb9, 0x19,
            ],
        };
        assert_eq!(zero.open_bytes(&sealed).expect("open"), vec![0u8; 16]);
        let round = zero.seal("héllo").expect("seal");
        assert_eq!((round.nonce.len(), round.tag.len()), (12, 16));
        assert_eq!(zero.open(&round).as_deref(), Some("héllo"));
        assert_eq!(
            Sealed::split(&round.combined()).and_then(|s| zero.open(&s)).as_deref(),
            Some("héllo")
        );
    }

    #[test]
    fn macros_are_sealed_renamed_and_follow_the_administrator_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logins.sqlite3");
        let on_disk = || String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        let mut vault = Vault::open_with_rounds(&path, ROUNDS);
        assert!(matches!(vault.save_macro("Deploy", "SECRETSTEPS"), Err(VaultError::NotChosen(Subject::Macros))));
        vault.set_admin_password("test-password", None).unwrap();
        vault.save_macro("  Deploy ", "SECRETSTEPS").unwrap();
        assert!(matches!(vault.save_macro("deploy", "OTHER"), Err(VaultError::Conflict(_))));
        assert!(!on_disk().contains("SECRETSTEPS"));
        assert!(vault.snippets().unwrap().readable.is_empty(), "macros aren't snippets");

        vault.save_macro("Backup", "MORE").unwrap();
        assert!(matches!(vault.rename_macro("Deploy", "backup"), Err(VaultError::Conflict(_))));
        vault.rename_macro("deploy", "Deploy web").unwrap();
        assert_eq!(vault.macro_names().unwrap(), ["Backup", "Deploy web"]);
        assert_eq!(vault.macro_steps("DEPLOY WEB").unwrap().as_deref(), Some("SECRETSTEPS"));

        // Locked (and after a relaunch) only the names can be read; a new password keeps the steps readable.
        drop(vault);
        let mut vault = Vault::open_with_rounds(&path, ROUNDS);
        assert_eq!(vault.macro_steps("Backup").unwrap(), None);
        assert_eq!(vault.macros().unwrap().locked, 2);
        assert!(vault.rename_macro("Backup", "X").is_err());
        assert!(matches!(vault.save_macro("New", "S"), Err(VaultError::Locked(Subject::Macros))));
        vault.set_admin_password("second-password", Some("test-password")).unwrap();
        assert_eq!(vault.macro_steps("Deploy web").unwrap().as_deref(), Some("SECRETSTEPS"));
        vault.lock();
        vault.unlock("second-password").unwrap();
        assert_eq!(vault.macro_steps("Backup").unwrap().as_deref(), Some("MORE"));
        vault.remove_admin_password("second-password").unwrap();
        assert!(vault.macros().unwrap().readable.iter().all(|m| m.plain_text));
        vault.delete_macro("backup").unwrap();
        assert_eq!(vault.macro_names().unwrap(), ["Deploy web"]);
    }

    #[test]
    fn usernames_hold_nothing_a_shell_reads() {
        for user in ["herb", "herb.c-2_x", "DOMAIN\\herb", "ünï"] {
            assert!(login("h", 22, user, "").validate().is_ok(), "{user}");
        }
        for c in "&|<>^;`$(){}'\"@: \n\t\0".chars() {
            let user = format!("a{c}b");
            assert!(login("h", 22, &user, "").validate().is_err(), "{user:?}");
        }
        for user in ["", "-x", "\\herb", "DOMAIN\\", "a\\b\\c"] {
            assert!(!valid_username(user), "{user}");
        }
    }

    #[test]
    fn no_plain_text_stays_in_the_file_once_there_is_a_password() {
        let (_dir, path) = scratch();
        // Passwords left in the file's free space, as a connection that doesn't overwrite them leaves them.
        {
            let vault = open(&path);
            vault.conn.execute_batch("PRAGMA secure_delete = OFF;").expect("pragma");
            for n in 0..40 {
                let old = login(&format!("old{n}"), 22, "u", &format!("gone-secret-{n}-{}", "y".repeat(400)));
                write_login(&vault.conn, &old, Scheme::Plain, None).expect("row");
            }
            vault.conn.execute_batch("DELETE FROM logins;").expect("delete");
        }
        assert!(file_contains(&path, "gone-secret"));
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        for n in 0..40 {
            vault.save_login(&login(&format!("h{n}"), 22, "u", &format!("plain-secret-{n}-{}", "x".repeat(n * 9)))).expect("save");
        }
        assert!(file_contains(&path, "plain-secret"));
        vault.set_admin_password("long enough", None).expect("set");
        assert!(!file_contains(&path, "plain-secret"));
        assert!(!file_contains(&path, "gone-secret"));
        assert_eq!(vault.logins().expect("logins").readable.len(), 40);
    }

    #[test]
    fn a_deleted_password_leaves_the_file() {
        let (_dir, path) = scratch();
        let mut vault = open(&path);
        vault.choose_plain_text().expect("plain");
        let gone = login("h", 22, "u", "deleted-secret");
        vault.save_login(&gone).expect("save");
        assert!(file_contains(&path, "deleted-secret"));
        vault.delete_login(&gone.id()).expect("delete");
        assert!(!file_contains(&path, "deleted-secret"));
    }

    #[test]
    fn a_low_round_count_is_refused_in_the_apps_own_database() {
        let (_dir, path) = scratch();
        open(&path).set_admin_password("long enough", None).expect("set");
        let mut vault = Vault::open(&path);
        assert_eq!(vault.unlock("long enough"), Err(VaultError::SettingsMissing));
        assert!(open(&path).unlock("long enough").is_ok());
    }
}
