use crate::Config;
use anyhow::{Result, ensure};
use chrono::Utc;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, params};
use std::{
    io::ErrorKind,
    os::unix::{fs::FileTypeExt, net::UnixDatagram},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tokio::sync::watch;

pub const LIFETIME: i64 = 7 * 86400;

pub(crate) fn token() -> String {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(value: &str) -> Vec<u8> {
    digest::digest(&digest::SHA256, value.as_bytes())
        .as_ref()
        .to_vec()
}

pub struct Auth {
    db: Mutex<Connection>,
    wake: PathBuf,
}

#[derive(Clone)]
pub struct Session {
    pub key: Vec<u8>,
    pub expires: i64,
}

impl Auth {
    pub fn open(dir: &Path, config: &Config) -> Result<Self> {
        let db = Connection::open(dir.join("devices.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            PRAGMA foreign_keys=ON;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS owner(id INTEGER PRIMARY KEY CHECK(id=1), scope TEXT);
            CREATE TABLE IF NOT EXISTS codes(device TEXT PRIMARY KEY, code BLOB UNIQUE, expires INTEGER);
            CREATE TABLE IF NOT EXISTS sessions(device TEXT PRIMARY KEY, key BLOB UNIQUE, expires INTEGER);
            CREATE TABLE IF NOT EXISTS tickets(ticket BLOB PRIMARY KEY, key BLOB REFERENCES sessions(key) ON DELETE CASCADE, expires INTEGER);")?;
        let scope = serde_json::to_string(&config.scope())?;
        db.execute("INSERT OR IGNORE INTO owner VALUES(1,?)", [&scope])?;
        ensure!(
            db.query_row("SELECT scope FROM owner", [], |row| row.get::<_, String>(0))? == scope,
            "State belongs to a different environment"
        );
        db.execute_batch("COMMIT")?;
        Ok(Self {
            db: Mutex::new(db),
            wake: dir.join("revoke.sock"),
        })
    }
    pub fn revocations(&self) -> Result<watch::Receiver<()>> {
        if let Ok(meta) = self.wake.symlink_metadata() {
            ensure!(meta.file_type().is_socket(), "Unexpected revocation path");
            std::fs::remove_file(&self.wake)?;
        }
        let socket = tokio::net::UnixDatagram::bind(&self.wake)?;
        let (tx, rx) = watch::channel(());
        tokio::spawn(async move {
            let mut buf = [0];
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    result = socket.recv(&mut buf) => {
                        if result.is_err() || tx.send(()).is_err() { break }
                    }
                }
            }
        });
        Ok(rx)
    }
    pub fn pair(&self, device: &str) -> Result<String> {
        let code = token();
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO codes VALUES(?,?,?)",
            params![device, hash(&code), Utc::now().timestamp() + 900],
        )?;
        Ok(code)
    }
    pub fn revoke(&self, device: &str) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM codes WHERE device=?", [device])?;
        tx.execute("DELETE FROM sessions WHERE device=?", [device])?;
        tx.commit()?;
        drop(db);
        if let Err(e) = UnixDatagram::unbound()?.send_to(&[1], &self.wake)
            && !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused)
        {
            return Err(e.into());
        }
        Ok(())
    }
    pub fn redeem(&self, code: &str) -> Result<String> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let now = Utc::now().timestamp();
        let device: String = tx.query_row(
            "DELETE FROM codes WHERE code=? AND expires>? RETURNING device",
            params![hash(code), now],
            |r| r.get(0),
        )?;
        let access = token();
        tx.execute(
            "INSERT OR REPLACE INTO sessions VALUES(?,?,?)",
            params![device, hash(&access), now + LIFETIME],
        )?;
        tx.commit()?;
        Ok(access)
    }
    pub fn session(&self, bearer: &str) -> Option<Session> {
        let key = hash(bearer);
        let expires = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT expires FROM sessions WHERE key=? AND expires>?",
                params![key, Utc::now().timestamp()],
                |r| r.get(0),
            )
            .ok()?;
        Some(Session { key, expires })
    }
    pub fn valid(&self, s: &Session) -> bool {
        s.expires > Utc::now().timestamp()
            && self
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT 1 FROM sessions WHERE key=? AND expires>?",
                    params![s.key, Utc::now().timestamp()],
                    |_| Ok(()),
                )
                .is_ok()
    }
    pub fn issue(&self, s: &Session) -> Result<String> {
        let db = self.db.lock().unwrap();
        let now = Utc::now().timestamp();
        db.execute("DELETE FROM tickets WHERE expires<=?", [now])?;
        let ticket = token();
        db.execute(
            "INSERT INTO tickets VALUES(?,?,?)",
            params![hash(&ticket), s.key, now + 60],
        )?;
        Ok(ticket)
    }
    pub fn consume(&self, ticket: &str) -> Option<Session> {
        let db = self.db.lock().unwrap();
        let now = Utc::now().timestamp();
        let key: Vec<u8> = db
            .query_row(
                "DELETE FROM tickets WHERE ticket=? AND expires>? RETURNING key",
                params![hash(ticket), now],
                |r| r.get(0),
            )
            .ok()?;
        let expires = db
            .query_row(
                "SELECT expires FROM sessions WHERE key=? AND expires>?",
                params![key, now],
                |r| r.get(0),
            )
            .ok()?;
        Some(Session { key, expires })
    }
}
