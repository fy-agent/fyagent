//! Device-local ledger. This connection never participates in business SQL
//! dumps, imports, backup replacement, or credential backend I/O.
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;

pub(crate) struct Ledger(Connection);

pub(crate) struct Orphan {
    pub reference: String,
    pub binding: String,
    pub provider: String,
    pub id: String,
    pub name: String,
    pub origin: String,
}

pub(crate) struct Row {
    pub id: String,
    pub name: String,
    pub source: String,
    pub argument: String,
    pub sensitive: bool,
}

pub(crate) struct Set {
    pub owner: String,
    pub definition: String,
    pub origin: String,
    pub version: u64,
    pub rows: Vec<Row>,
}

pub(crate) struct Admission<'a> {
    pub operation: &'a str,
    pub stamp: &'a str,
    pub preview: &'a str,
    pub provider: &'a str,
    pub owner: &'a str,
    pub origin: &'a str,
    pub expected: u64,
}

impl Ledger {
    pub(crate) fn open(path: &Path, write: bool) -> rusqlite::Result<Self> {
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON;PRAGMA temp_store=MEMORY;",
        )?;
        let mut version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 && write {
            conn.execute_batch("BEGIN IMMEDIATE;
            CREATE TABLE header_sets(
              app_id TEXT NOT NULL,provider_id TEXT NOT NULL,owner TEXT NOT NULL,definition TEXT NOT NULL,
              origin TEXT NOT NULL,version INTEGER NOT NULL CHECK(version>0),
              PRIMARY KEY(app_id,provider_id));
            CREATE TABLE header_rules(
              app_id TEXT NOT NULL,provider_id TEXT NOT NULL,row_id TEXT NOT NULL,name TEXT NOT NULL COLLATE NOCASE,
              kind TEXT NOT NULL CHECK(kind IN ('literal','credential','env')),argument TEXT NOT NULL,
              sensitive INTEGER NOT NULL CHECK(sensitive IN (0,1)),
              CHECK(kind!='literal' OR sensitive=0),PRIMARY KEY(app_id,provider_id,row_id),
              UNIQUE(app_id,provider_id,name),FOREIGN KEY(app_id,provider_id) REFERENCES header_sets(app_id,provider_id));
            CREATE TABLE header_operations(
              operation_id TEXT PRIMARY KEY NOT NULL,preview_id TEXT UNIQUE NOT NULL,
              app_id TEXT NOT NULL,provider_id TEXT NOT NULL,owner TEXT NOT NULL,origin TEXT NOT NULL,
              expected_version INTEGER NOT NULL,status TEXT NOT NULL CHECK(status IN ('pending','applied','failed','unknown')));
            CREATE TABLE header_credentials(
              ref_id TEXT PRIMARY KEY NOT NULL,operation_id TEXT NOT NULL,
              app_id TEXT NOT NULL,provider_id TEXT NOT NULL,row_id TEXT NOT NULL,normalized_name TEXT NOT NULL,
              origin TEXT NOT NULL,owner TEXT NOT NULL,binding TEXT NOT NULL,
              status TEXT NOT NULL CHECK(status IN ('pending','ready','orphan','deleted','retired')));
            PRAGMA user_version=1;COMMIT;")?;
            version = 1;
        }
        // Older ledgers cannot prove whether the writer ran. Their unresolved
        // operations remain quarantined until a separate authoritative readback.
        if version == 1 && write {
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                ALTER TABLE header_operations ADD COLUMN stamp TEXT NOT NULL DEFAULT '';
                ALTER TABLE header_operations ADD COLUMN phase TEXT NOT NULL DEFAULT 'publishing'
                  CHECK(phase IN ('allocating','publishing','verified'));
                ALTER TABLE header_operations ADD COLUMN verified_definition TEXT;
                CREATE TABLE header_staged_rules (
                    operation_id TEXT NOT NULL REFERENCES header_operations(operation_id),
                    row_id TEXT NOT NULL, name TEXT NOT NULL COLLATE NOCASE,
                    kind TEXT NOT NULL CHECK(kind IN ('literal','credential','env')),
                    argument TEXT NOT NULL,sensitive INTEGER NOT NULL CHECK(sensitive IN (0,1)),
                    CHECK(kind!='literal' OR sensitive=0),
                    PRIMARY KEY(operation_id,row_id), UNIQUE(operation_id,name));
                PRAGMA user_version=2;COMMIT;",
            )?;
            version = 2;
        }
        if version != 2 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        if write {
            conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA secure_delete=ON;")?;
        }
        Ok(Self(conn))
    }
    pub(crate) fn managed_names(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.0.prepare(
            "SELECT name FROM header_rules WHERE app_id='codex'
                    UNION SELECT normalized_name FROM header_credentials WHERE app_id='codex'
                    UNION SELECT name FROM header_staged_rules",
        )?;
        let names = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(names)
    }
    pub(crate) fn get(&self, provider: &str) -> rusqlite::Result<Option<Set>> {
        let mut set=self.0.query_row(
            "SELECT owner,definition,origin,version FROM header_sets WHERE app_id='codex' AND provider_id=?1",
            [provider],|row|Ok(Set{owner:row.get(0)?,definition:row.get(1)?,origin:row.get(2)?,version:row.get(3)?,rows:Vec::new()})).optional()?;
        if let Some(set) = set.as_mut() {
            let mut stmt=self.0.prepare("SELECT row_id,name,kind,argument,sensitive FROM header_rules WHERE app_id='codex' AND provider_id=?1 ORDER BY rowid")?;
            set.rows = stmt
                .query_map([provider], |r| {
                    Ok(Row {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        source: r.get(2)?,
                        argument: r.get(3)?,
                        sensitive: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(set)
    }

    pub(crate) fn admit(&self, a: &Admission<'_>) -> rusqlite::Result<()> {
        if self.0.execute(
            "INSERT INTO header_operations
                (operation_id,preview_id,app_id,provider_id,owner,origin,expected_version,stamp,status,phase)
              SELECT ?1,?2,'codex',?3,?4,?5,?6,?7,'pending','allocating'
              WHERE NOT EXISTS(SELECT 1 FROM header_operations WHERE app_id='codex' AND provider_id=?3 AND status IN('pending','unknown'))
              AND COALESCE((SELECT version FROM header_sets WHERE app_id='codex' AND provider_id=?3 AND owner=?4),0)=?6
              AND NOT EXISTS(SELECT 1 FROM header_sets WHERE app_id='codex' AND provider_id=?3 AND owner!=?4)",
            params![
                a.operation,
                a.preview,
                a.provider,
                a.owner,
                a.origin,
                a.expected,
                a.stamp
            ],
        )? != 1 {return Err(rusqlite::Error::InvalidQuery);}
        Ok(())
    }
    pub(crate) fn applied(&self, a: &Admission<'_>) -> rusqlite::Result<bool> {
        Self::matches(&self.0, a, "applied")
    }
    fn matches(db: &Connection, a: &Admission<'_>, status: &str) -> rusqlite::Result<bool> {
        db.query_row("SELECT EXISTS(SELECT 1 FROM header_operations WHERE operation_id=?1 AND preview_id=?2 AND app_id='codex' AND provider_id=?3 AND owner=?4 AND origin=?5 AND expected_version=?6 AND stamp=?7 AND status=?8)",
          params![a.operation,a.preview,a.provider,a.owner,a.origin,a.expected,a.stamp,status],|r|r.get(0))
    }
    pub(crate) fn reserve(
        &self,
        a: &Admission<'_>,
        id: &str,
        name: &str,
        reference: &str,
        binding: &str,
    ) -> rusqlite::Result<()> {
        if !Self::matches(&self.0, a, "pending")? {
            return Err(rusqlite::Error::InvalidQuery);
        }
        self.0.execute(
            "INSERT INTO header_credentials VALUES (?1,?2,'codex',?3,?4,?5,?6,?7,?8,'pending')",
            params![
                reference,
                a.operation,
                a.provider,
                id,
                name,
                a.origin,
                a.owner,
                binding
            ],
        )?;
        Ok(())
    }
    pub(crate) fn binding(
        &self,
        provider: &str,
        set: &Set,
        id: &str,
        name: &str,
        reference: &str,
    ) -> rusqlite::Result<Option<String>> {
        self.0.query_row("SELECT binding FROM header_credentials WHERE app_id='codex' AND provider_id=?1 AND row_id=?2 AND normalized_name=?3 AND ref_id=?4 AND owner=?5 AND origin=?6 AND status='ready'",
            params![provider,id,name,reference,set.owner,set.origin],|r|r.get(0)).optional()
    }
    pub(crate) fn finish(
        &mut self,
        a: &Admission<'_>,
        definition: &str,
        rows: &[Row],
    ) -> rusqlite::Result<()> {
        let tx = self.0.transaction()?;
        if !Self::matches(&tx, a, "pending")? {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let changed=tx.execute(
            "INSERT INTO header_sets VALUES('codex',?1,?2,?3,?4,?5+1)
             ON CONFLICT(app_id,provider_id) DO UPDATE SET version=excluded.version,definition=excluded.definition,origin=excluded.origin
             WHERE header_sets.version=?5 AND header_sets.owner=?2",
            params![a.provider,a.owner,definition,a.origin,a.expected])?;
        if changed != 1 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.execute(
            "DELETE FROM header_rules WHERE app_id='codex' AND provider_id=?1",
            [a.provider],
        )?;
        for row in rows {
            tx.execute(
                "INSERT INTO header_rules VALUES('codex',?1,?2,?3,?4,?5,?6)",
                params![
                    a.provider,
                    row.id,
                    row.name,
                    row.source,
                    row.argument,
                    row.sensitive
                ],
            )?;
        }
        tx.execute("UPDATE header_credentials SET status='ready' WHERE operation_id=?1 AND status='pending'",[a.operation])?;
        tx.execute("UPDATE header_credentials SET status='retired' WHERE app_id='codex' AND provider_id=?1 AND status='ready'
            AND ref_id NOT IN (SELECT argument FROM header_rules WHERE app_id='codex' AND provider_id=?1 AND kind='credential')",[a.provider])?;
        if tx.execute("UPDATE header_operations SET status='applied' WHERE operation_id=?1 AND status='pending'",[a.operation])?!=1{
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.commit()
    }
    pub(crate) fn abort(&mut self, operation: &str, unknown: bool) -> rusqlite::Result<()> {
        let tx = self.0.transaction()?;
        let state = if unknown { "unknown" } else { "failed" };
        tx.execute(
            "UPDATE header_operations SET status=?1 WHERE operation_id=?2 AND status='pending'",
            params![state, operation],
        )?;
        if !unknown {
            tx.execute("UPDATE header_credentials SET status='orphan' WHERE operation_id=?1 AND status='pending'",[operation])?;
        }
        tx.commit()
    }
    pub(crate) fn orphans(&self, owner: &str) -> rusqlite::Result<Vec<Orphan>> {
        let mut stmt=self.0.prepare("SELECT ref_id,binding,provider_id,row_id,normalized_name,origin FROM header_credentials WHERE owner=?1 AND status='orphan'")?;
        let found = stmt
            .query_map([owner], |row| {
                Ok(Orphan {
                    reference: row.get(0)?,
                    binding: row.get(1)?,
                    provider: row.get(2)?,
                    id: row.get(3)?,
                    name: row.get(4)?,
                    origin: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(found)
    }
    pub(crate) fn cleared(&self, id: &str) -> rusqlite::Result<()> {
        self.0.execute(
            "UPDATE header_credentials SET status='deleted' WHERE ref_id=?1 AND status='orphan'",
            [id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn admission() -> Admission<'static> {
        Admission {
            operation: "operation-a",
            preview: "preview-a",
            provider: "provider-a",
            owner: "owner-a",
            origin: "https://gateway.invalid",
            expected: 0,
            stamp: "public-only",
        }
    }
    #[test]
    fn an_operation_id_alone_does_not_authorize_a_different_issuer() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().canonicalize().unwrap().join("headers.sqlite3");
        std::fs::File::create(&db).unwrap();
        let mut ledger = Ledger::open(&db, true).unwrap();
        let a = admission();
        ledger.admit(&a).unwrap();
        let forged = Admission {
            owner: "restored",
            ..a
        };
        assert!(ledger.finish(&forged, "definition", &[]).is_err());
        assert!(ledger.get(a.provider).unwrap().is_none());
        assert!(!ledger.applied(&a).unwrap());
        ledger.finish(&a, "definition", &[]).unwrap();
        assert!(ledger.applied(&a).unwrap());
        assert!(!ledger.applied(&forged).unwrap());
        assert!(!ledger
            .applied(&Admission {
                stamp: "another",
                ..a
            })
            .unwrap());
        assert!(!ledger
            .applied(&Admission {
                preview: "another",
                ..a
            })
            .unwrap());
        assert!(!ledger.applied(&Admission { expected: 1, ..a }).unwrap());
    }
}
