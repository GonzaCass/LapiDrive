use crate::error::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;

/// Registro persistido del último estado sincronizado de un archivo o carpeta.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SyncItem {
    pub account: String,
    pub rel_path: String,
    pub remote_id: String,
    pub is_dir: bool,
    pub size: u64,
    pub local_mtime: i64,
    pub remote_mtime: i64,
    pub etag: Option<String>,
    pub ctag: Option<String>,
    pub quickxorhash: Option<String>,
    /// `true` = descargado localmente (On-Prem); `false` = solo en la nube (On-Cloud).
    pub local_present: bool,
}

/// Conflicto registrado para que el usuario pueda revisarlo y resolverlo desde la UI.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ConflictRecord {
    pub id: i64,
    pub account: String,
    pub rel_path: String,
    pub conflict_copy: Option<String>,
    pub policy: String,
    pub detected_at: i64,
    pub resolved: bool,
}

pub struct StateDb {
    conn: Connection,
}

impl StateDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS account_state (
                account         TEXT PRIMARY KEY,
                delta_link      TEXT,
                last_sync_at    INTEGER
            );

            CREATE TABLE IF NOT EXISTS sync_items (
                account         TEXT NOT NULL,
                rel_path        TEXT NOT NULL,
                remote_id       TEXT NOT NULL,
                is_dir          INTEGER NOT NULL,
                size            INTEGER NOT NULL,
                local_mtime     INTEGER NOT NULL,
                remote_mtime    INTEGER NOT NULL,
                etag            TEXT,
                ctag            TEXT,
                quickxorhash    TEXT,
                local_present   INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY (account, rel_path)
            );

            CREATE INDEX IF NOT EXISTS idx_sync_items_remote_id
                ON sync_items(account, remote_id);

            CREATE TABLE IF NOT EXISTS conflicts (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                account         TEXT NOT NULL,
                rel_path        TEXT NOT NULL,
                conflict_copy   TEXT,
                policy          TEXT NOT NULL,
                detected_at     INTEGER NOT NULL,
                resolved        INTEGER NOT NULL DEFAULT 0
            );
            ",
        )?;
        // Migración idempotente para bases de datos creadas antes de `local_present`
        let _ = self.conn.execute(
            "ALTER TABLE sync_items ADD COLUMN local_present INTEGER NOT NULL DEFAULT 1",
            [],
        );
        Ok(())
    }

    pub fn get_delta_link(&self, account: &str) -> Result<Option<String>> {
        let res = self
            .conn
            .query_row(
                "SELECT delta_link FROM account_state WHERE account = ?1",
                params![account],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(res.flatten())
    }

    pub fn set_delta_link(&self, account: &str, delta_link: Option<&str>, synced_at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO account_state (account, delta_link, last_sync_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(account) DO UPDATE SET
                 delta_link = excluded.delta_link,
                 last_sync_at = excluded.last_sync_at",
            params![account, delta_link, synced_at],
        )?;
        Ok(())
    }

    pub fn get_last_sync_at(&self, account: &str) -> Result<Option<i64>> {
        let res = self
            .conn
            .query_row(
                "SELECT last_sync_at FROM account_state WHERE account = ?1",
                params![account],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?;
        Ok(res.flatten())
    }

    pub fn upsert_item(&self, item: &SyncItem) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_items (
                account, rel_path, remote_id, is_dir, size,
                local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(account, rel_path) DO UPDATE SET
                remote_id = excluded.remote_id,
                is_dir = excluded.is_dir,
                size = excluded.size,
                local_mtime = excluded.local_mtime,
                remote_mtime = excluded.remote_mtime,
                etag = excluded.etag,
                ctag = excluded.ctag,
                quickxorhash = excluded.quickxorhash,
                local_present = excluded.local_present",
            params![
                item.account,
                item.rel_path,
                item.remote_id,
                item.is_dir as i32,
                item.size as i64,
                item.local_mtime,
                item.remote_mtime,
                item.etag,
                item.ctag,
                item.quickxorhash,
                item.local_present as i32,
            ],
        )?;
        Ok(())
    }

    /// Inserta o actualiza miles de ítems en una sola transacción SQLite (evita miles de fsyncs).
    pub fn upsert_items_batch(&mut self, items: &[SyncItem]) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO sync_items (
                    account, rel_path, remote_id, is_dir, size,
                    local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(account, rel_path) DO UPDATE SET
                    remote_id = excluded.remote_id,
                    is_dir = excluded.is_dir,
                    size = excluded.size,
                    local_mtime = excluded.local_mtime,
                    remote_mtime = excluded.remote_mtime,
                    etag = excluded.etag,
                    ctag = excluded.ctag,
                    quickxorhash = excluded.quickxorhash,
                    local_present = excluded.local_present",
            )?;
            for item in items {
                stmt.execute(params![
                    item.account,
                    item.rel_path,
                    item.remote_id,
                    item.is_dir as i32,
                    item.size as i64,
                    item.local_mtime,
                    item.remote_mtime,
                    item.etag,
                    item.ctag,
                    item.quickxorhash,
                    item.local_present as i32,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_item(&self, account: &str, rel_path: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM sync_items WHERE account = ?1 AND rel_path = ?2",
            params![account, rel_path],
        )?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn delete_item_by_remote_id(&self, account: &str, remote_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM sync_items WHERE account = ?1 AND remote_id = ?2",
            params![account, remote_id],
        )?;
        Ok(())
    }

    pub fn list_items(&self, account: &str) -> Result<HashMap<String, SyncItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT account, rel_path, remote_id, is_dir, size,
                    local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
             FROM sync_items WHERE account = ?1",
        )?;

        let rows = stmt.query_map(params![account], |row| {
            Ok(SyncItem {
                account: row.get(0)?,
                rel_path: row.get(1)?,
                remote_id: row.get(2)?,
                is_dir: row.get::<_, i32>(3)? != 0,
                size: row.get::<_, i64>(4)? as u64,
                local_mtime: row.get(5)?,
                remote_mtime: row.get(6)?,
                etag: row.get(7)?,
                ctag: row.get(8)?,
                quickxorhash: row.get(9)?,
                local_present: row.get::<_, i32>(10)? != 0,
            })
        })?;

        let mut map = HashMap::new();
        for row in rows {
            let item = row?;
            map.insert(item.rel_path.clone(), item);
        }
        Ok(map)
    }

    pub fn get_item(&self, account: &str, rel_path: &str) -> Result<Option<SyncItem>> {
        self.conn
            .query_row(
                "SELECT account, rel_path, remote_id, is_dir, size,
                        local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
                 FROM sync_items WHERE account = ?1 AND rel_path = ?2",
                params![account, rel_path],
                |row| {
                    Ok(SyncItem {
                        account: row.get(0)?,
                        rel_path: row.get(1)?,
                        remote_id: row.get(2)?,
                        is_dir: row.get::<_, i32>(3)? != 0,
                        size: row.get::<_, i64>(4)? as u64,
                        local_mtime: row.get(5)?,
                        remote_mtime: row.get(6)?,
                        etag: row.get(7)?,
                        ctag: row.get(8)?,
                        quickxorhash: row.get(9)?,
                        local_present: row.get::<_, i32>(10)? != 0,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn count_by_location(&self, account: &str) -> Result<(usize, usize)> {
        let on_prem: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sync_items WHERE account = ?1 AND is_dir = 0 AND local_present = 1",
            params![account],
            |row| row.get(0),
        )?;
        let on_cloud: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sync_items WHERE account = ?1 AND is_dir = 0 AND local_present = 0",
            params![account],
            |row| row.get(0),
        )?;
        Ok((on_prem as usize, on_cloud as usize))
    }

    pub fn count_items(&self, account: &str) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sync_items WHERE account = ?1",
            params![account],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn reset_account(&self, account: &str) -> Result<()> {
        self.conn.execute("DELETE FROM sync_items WHERE account = ?1", params![account])?;
        self.conn.execute("DELETE FROM account_state WHERE account = ?1", params![account])?;
        self.conn.execute("DELETE FROM conflicts WHERE account = ?1", params![account])?;
        Ok(())
    }

    pub fn list_recent_items(&self, account: &str, limit: usize) -> Result<Vec<SyncItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT account, rel_path, remote_id, is_dir, size,
                    local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
             FROM sync_items
             WHERE account = ?1 AND is_dir = 0
             ORDER BY remote_mtime DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![account, limit as i64], |row| {
            Ok(SyncItem {
                account: row.get(0)?,
                rel_path: row.get(1)?,
                remote_id: row.get(2)?,
                is_dir: row.get::<_, i32>(3)? != 0,
                size: row.get::<_, i64>(4)? as u64,
                local_mtime: row.get(5)?,
                remote_mtime: row.get(6)?,
                etag: row.get(7)?,
                ctag: row.get(8)?,
                quickxorhash: row.get(9)?,
                local_present: row.get::<_, i32>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Búsqueda instantánea global sobre todo el catálogo indexado (On-Prem + On-Cloud).
    pub fn search_items(&self, account: &str, query: &str, limit: usize) -> Result<Vec<SyncItem>> {
        let pattern = format!("%{}%", query.trim());
        let mut stmt = self.conn.prepare(
            "SELECT account, rel_path, remote_id, is_dir, size,
                    local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
             FROM sync_items
             WHERE account = ?1 AND rel_path LIKE ?2 COLLATE NOCASE
             ORDER BY is_dir DESC, local_present DESC, rel_path ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![account, pattern, limit as i64], |row| {
            Ok(SyncItem {
                account: row.get(0)?,
                rel_path: row.get(1)?,
                remote_id: row.get(2)?,
                is_dir: row.get::<_, i32>(3)? != 0,
                size: row.get::<_, i64>(4)? as u64,
                local_mtime: row.get(5)?,
                remote_mtime: row.get(6)?,
                etag: row.get(7)?,
                ctag: row.get(8)?,
                quickxorhash: row.get(9)?,
                local_present: row.get::<_, i32>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Devuelve todos los archivos (no carpetas) bajo una carpeta prefijo (para descarga/liberación recursiva).
    pub fn list_files_under_folder(&self, account: &str, folder_rel: &str) -> Result<Vec<SyncItem>> {
        let prefix = format!("{}/%", folder_rel.trim_matches('/'));
        let mut stmt = self.conn.prepare(
            "SELECT account, rel_path, remote_id, is_dir, size,
                    local_mtime, remote_mtime, etag, ctag, quickxorhash, local_present
             FROM sync_items
             WHERE account = ?1 AND is_dir = 0 AND rel_path LIKE ?2",
        )?;
        let rows = stmt.query_map(params![account, prefix], |row| {
            Ok(SyncItem {
                account: row.get(0)?,
                rel_path: row.get(1)?,
                remote_id: row.get(2)?,
                is_dir: row.get::<_, i32>(3)? != 0,
                size: row.get::<_, i64>(4)? as u64,
                local_mtime: row.get(5)?,
                remote_mtime: row.get(6)?,
                etag: row.get(7)?,
                ctag: row.get(8)?,
                quickxorhash: row.get(9)?,
                local_present: row.get::<_, i32>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn record_conflict(
        &self,
        account: &str,
        rel_path: &str,
        conflict_copy: Option<&str>,
        policy: &str,
        detected_at: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO conflicts (account, rel_path, conflict_copy, policy, detected_at, resolved)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![account, rel_path, conflict_copy, policy, detected_at],
        )?;
        Ok(())
    }

    pub fn list_conflicts(&self, only_unresolved: bool) -> Result<Vec<ConflictRecord>> {
        let sql = if only_unresolved {
            "SELECT id, account, rel_path, conflict_copy, policy, detected_at, resolved
             FROM conflicts WHERE resolved = 0 ORDER BY detected_at DESC"
        } else {
            "SELECT id, account, rel_path, conflict_copy, policy, detected_at, resolved
             FROM conflicts ORDER BY detected_at DESC LIMIT 100"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |row| {
            Ok(ConflictRecord {
                id: row.get(0)?,
                account: row.get(1)?,
                rel_path: row.get(2)?,
                conflict_copy: row.get(3)?,
                policy: row.get(4)?,
                detected_at: row.get(5)?,
                resolved: row.get::<_, i32>(6)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn resolve_conflict(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE conflicts SET resolved = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn get_conflict(&self, id: i64) -> Result<Option<ConflictRecord>> {
        self.conn
            .query_row(
                "SELECT id, account, rel_path, conflict_copy, policy, detected_at, resolved
                 FROM conflicts WHERE id = ?1",
                params![id],
                |row| {
                    Ok(ConflictRecord {
                        id: row.get(0)?,
                        account: row.get(1)?,
                        rel_path: row.get(2)?,
                        conflict_copy: row.get(3)?,
                        policy: row.get(4)?,
                        detected_at: row.get(5)?,
                        resolved: row.get::<_, i32>(6)? != 0,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_db_roundtrip() {
        let db = StateDb::open_in_memory().unwrap();
        assert!(db.get_delta_link("personal").unwrap().is_none());

        db.set_delta_link("personal", Some("https://graph.microsoft.com/delta?token=abc"), 12345)
            .unwrap();
        assert_eq!(
            db.get_delta_link("personal").unwrap().as_deref(),
            Some("https://graph.microsoft.com/delta?token=abc")
        );

        let item = SyncItem {
            account: "personal".into(),
            rel_path: "docs/readme.md".into(),
            remote_id: "ITEM123".into(),
            is_dir: false,
            size: 512,
            local_mtime: 1000,
            remote_mtime: 1000,
            etag: Some("etag1".into()),
            ctag: Some("ctag1".into()),
            quickxorhash: Some("hash1".into()),
            local_present: true,
        };
        db.upsert_item(&item).unwrap();

        let all = db.list_items("personal").unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all["docs/readme.md"], item);

        db.delete_item("personal", "docs/readme.md").unwrap();
        assert_eq!(db.count_items("personal").unwrap(), 0);
    }
}
