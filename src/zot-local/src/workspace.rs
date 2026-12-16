use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};
use zot_core::{Item, QueryChunk, Workspace, WorkspaceItem, ZotError, ZotResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HybridMode {
    Bm25,
    Semantic,
    Hybrid,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkspaceFile {
    created: String,
    description: String,
    #[serde(default)]
    items: Vec<WorkspaceItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkspaceName(String);

impl WorkspaceName {
    pub fn parse(name: &str) -> ZotResult<Self> {
        static WORKSPACE_NAME_RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| {
                regex::Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$").expect("valid workspace-name regex")
            });
        if WORKSPACE_NAME_RE.is_match(name) {
            Ok(Self(name.to_string()))
        } else {
            Err(ZotError::InvalidInput {
                code: "invalid-workspace-name".to_string(),
                message: format!("Invalid workspace name: {name}"),
                hint: Some("Use kebab-case such as llm-safety".to_string()),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for WorkspaceName {
    type Err = ZotError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl fmt::Display for WorkspaceName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub struct WorkspaceStore {
    root: PathBuf,
}

impl WorkspaceStore {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root: root.unwrap_or_else(default_workspaces_dir),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn exists(&self, name: &WorkspaceName) -> bool {
        self.path_for(name).exists()
    }

    fn path_for(&self, name: &WorkspaceName) -> PathBuf {
        self.root.join(format!("{}.toml", name.as_str()))
    }

    pub fn create(&self, name: &WorkspaceName, description: &str) -> ZotResult<Workspace> {
        let ws = Workspace {
            name: name.as_str().to_string(),
            created: Timestamp::now().to_string(),
            description: description.to_string(),
            items: Vec::new(),
        };
        self.save(&ws)?;
        Ok(ws)
    }

    pub fn save(&self, workspace: &Workspace) -> ZotResult<()> {
        let name = WorkspaceName::parse(&workspace.name)?;
        self.ensure_root()?;
        let data = WorkspaceFile {
            created: workspace.created.clone(),
            description: workspace.description.clone(),
            items: workspace.items.clone(),
        };
        let raw = toml::to_string_pretty(&data).map_err(|err| ZotError::Database {
            code: "workspace-serialize".to_string(),
            message: err.to_string(),
            hint: None,
        })?;
        let path = self.path_for(&name);
        self.ensure_contained(&path)?;
        let mut temp =
            tempfile::NamedTempFile::new_in(&self.root).map_err(|source| ZotError::Io {
                path: self.root.clone(),
                source,
            })?;
        temp.write_all(raw.as_bytes())
            .map_err(|source| ZotError::Io {
                path: temp.path().to_path_buf(),
                source,
            })?;
        temp.as_file_mut()
            .sync_all()
            .map_err(|source| ZotError::Io {
                path: temp.path().to_path_buf(),
                source,
            })?;
        #[cfg(target_os = "windows")]
        if path.exists() {
            std::fs::remove_file(&path).map_err(|source| ZotError::Io {
                path: path.clone(),
                source,
            })?;
        }
        temp.persist(&path).map_err(|err| ZotError::Io {
            path: path.clone(),
            source: err.error,
        })?;
        Ok(())
    }

    pub fn load(&self, name: &WorkspaceName) -> ZotResult<Workspace> {
        let path = self.path_for(name);
        self.ensure_contained_if_root_exists(&path)?;
        let raw = std::fs::read_to_string(&path).map_err(|source| ZotError::Io {
            path: path.clone(),
            source,
        })?;
        let parsed: WorkspaceFile = toml::from_str(&raw).map_err(|err| ZotError::Database {
            code: "workspace-parse".to_string(),
            message: err.to_string(),
            hint: None,
        })?;
        Ok(Workspace {
            name: name.as_str().to_string(),
            created: parsed.created,
            description: parsed.description,
            items: parsed.items,
        })
    }

    pub fn delete(&self, name: &WorkspaceName) -> ZotResult<()> {
        let path = self.path_for(name);
        self.ensure_contained_if_root_exists(&path)?;
        std::fs::remove_file(&path).map_err(|source| ZotError::Io { path, source })
    }

    pub fn list(&self) -> ZotResult<Vec<Workspace>> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut workspaces = Vec::new();
        for entry in std::fs::read_dir(&self.root).map_err(|source| ZotError::Io {
            path: self.root.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| ZotError::Io {
                path: self.root.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(name) = WorkspaceName::parse(name) else {
                continue;
            };
            if let Ok(workspace) = self.load(&name) {
                workspaces.push(workspace);
            }
        }
        workspaces.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(workspaces)
    }

    pub(crate) fn rag_index_path(&self, name: &WorkspaceName) -> ZotResult<PathBuf> {
        self.ensure_root()?;
        let path = self.root.join(format!("{}.idx.sqlite", name.as_str()));
        self.ensure_contained(&path)?;
        Ok(path)
    }

    fn ensure_root(&self) -> ZotResult<()> {
        std::fs::create_dir_all(&self.root).map_err(|source| ZotError::Io {
            path: self.root.clone(),
            source,
        })
    }

    fn ensure_contained_if_root_exists(&self, path: &Path) -> ZotResult<()> {
        if self.root.exists() {
            self.ensure_contained(path)?;
        }
        Ok(())
    }

    fn ensure_contained(&self, path: &Path) -> ZotResult<()> {
        let canonical_root = std::fs::canonicalize(&self.root).map_err(|source| ZotError::Io {
            path: self.root.clone(),
            source,
        })?;
        let parent = path.parent().ok_or_else(|| workspace_path_boundary(path))?;
        let canonical_parent = std::fs::canonicalize(parent).map_err(|source| ZotError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        if canonical_parent != canonical_root {
            return Err(workspace_path_boundary(path));
        }
        if path.exists() {
            let canonical_path = std::fs::canonicalize(path).map_err(|source| ZotError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            if canonical_path.parent() != Some(canonical_root.as_path()) {
                return Err(workspace_path_boundary(path));
            }
        }
        Ok(())
    }

    pub fn add_items(&self, workspace: &mut Workspace, items: &[Item]) -> usize {
        let mut added = 0;
        for item in items {
            if workspace.items.iter().any(|entry| entry.key == item.key) {
                continue;
            }
            workspace.items.push(WorkspaceItem {
                key: item.key.clone(),
                title: item.title.clone(),
                added: Timestamp::now().to_string(),
            });
            added += 1;
        }
        added
    }

    pub fn remove_keys(&self, workspace: &mut Workspace, keys: &[String]) -> usize {
        let before = workspace.items.len();
        workspace.items.retain(|entry| !keys.contains(&entry.key));
        before.saturating_sub(workspace.items.len())
    }
}

pub struct RagIndex {
    conn: Connection,
}

impl RagIndex {
    pub fn open(path: impl AsRef<Path>) -> ZotResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ZotError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(&path).map_err(|err| ZotError::Database {
            code: "rag-open".to_string(),
            message: err.to_string(),
            hint: None,
        })?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
            .map_err(|err| ZotError::Database {
                code: "rag-pragma-wal".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_key TEXT NOT NULL,
                source TEXT NOT NULL,
                content TEXT NOT NULL,
                embedding BLOB
            );
            CREATE TABLE IF NOT EXISTS bm25_terms (
                term TEXT NOT NULL,
                chunk_id INTEGER NOT NULL,
                tf REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_chunks_item ON chunks(item_key);
            CREATE INDEX IF NOT EXISTS idx_terms_term ON bm25_terms(term);
            CREATE TABLE IF NOT EXISTS index_meta (
                key TEXT PRIMARY KEY,
                value TEXT
            );",
        )
        .map_err(|err| ZotError::Database {
            code: "rag-schema".to_string(),
            message: err.to_string(),
            hint: None,
        })?;
        let instance = Self { conn };
        instance.migrate_embedding_to_blob()?;
        Ok(instance)
    }

    /// Migrate legacy v1 indexes where `embedding` was stored as JSON-text.
    /// New indexes are created with BLOB directly; this is a no-op on them.
    fn migrate_embedding_to_blob(&self) -> ZotResult<()> {
        let mut stmt = self
            .conn
            .prepare_cached("PRAGMA table_info(chunks)")
            .map_err(db_err("rag-migrate-info"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })
            .map_err(db_err("rag-migrate-info"))?;
        let mut declared = None;
        for row in rows {
            let (name, decl) = row.map_err(db_err("rag-migrate-info"))?;
            if name == "embedding" {
                declared = Some(decl);
                break;
            }
        }
        drop(stmt);
        let Some(decl) = declared else {
            return Ok(());
        };
        if decl.eq_ignore_ascii_case("BLOB") || decl.is_empty() {
            return Ok(());
        }
        let legacy_rows: Vec<(i64, Option<String>)> = {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT id, embedding FROM chunks
                     WHERE embedding IS NOT NULL AND embedding != ''",
                )
                .map_err(db_err("rag-migrate-select"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .map_err(db_err("rag-migrate-select"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(db_err("rag-migrate-select"))?
        };
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(db_err("rag-migrate-tx"))?;
        tx.execute_batch(
            "ALTER TABLE chunks RENAME COLUMN embedding TO embedding_legacy_json;
             ALTER TABLE chunks ADD COLUMN embedding BLOB;",
        )
        .map_err(db_err("rag-migrate-alter"))?;
        for (id, json) in legacy_rows {
            let Some(json) = json else { continue };
            let Ok(values) = serde_json::from_str::<Vec<f32>>(&json) else {
                continue;
            };
            let bytes = encode_embedding(&values);
            tx.execute(
                "UPDATE chunks SET embedding = ?1 WHERE id = ?2",
                params![bytes, id],
            )
            .map_err(db_err("rag-migrate-update"))?;
        }
        tx.execute_batch("ALTER TABLE chunks DROP COLUMN embedding_legacy_json;")
            .map_err(db_err("rag-migrate-drop"))?;
        tx.commit().map_err(db_err("rag-migrate-commit"))?;
        Ok(())
    }

    /// Run a closure under a single write transaction; commits on success.
    /// Used for bulk reindex to amortize fsync cost.
    pub fn with_write_tx<R, F>(&self, f: F) -> ZotResult<R>
    where
        F: FnOnce() -> ZotResult<R>,
    {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(db_err("rag-write-tx"))?;
        let result = f()?;
        tx.commit().map_err(db_err("rag-write-tx-commit"))?;
        Ok(result)
    }

    fn invalidate_bm25_stats(&self) -> ZotResult<()> {
        self.conn
            .execute("DELETE FROM index_meta WHERE key = 'bm25.avg_doc_len'", [])
            .map_err(db_err("rag-bm25-invalidate"))?;
        Ok(())
    }

    pub fn clear(&self) -> ZotResult<()> {
        self.conn
            .execute_batch("DELETE FROM bm25_terms; DELETE FROM chunks; DELETE FROM index_meta;")
            .map_err(|err| ZotError::Database {
                code: "rag-clear".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        Ok(())
    }

    pub fn insert_chunk(&self, item_key: &str, source: &str, content: &str) -> ZotResult<i64> {
        self.conn
            .execute(
                "INSERT INTO chunks (item_key, source, content) VALUES (?1, ?2, ?3)",
                params![item_key, source, content],
            )
            .map_err(|err| ZotError::Database {
                code: "rag-insert-chunk".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        self.invalidate_bm25_stats()?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn remove_item_chunks(&self, item_key: &str) -> ZotResult<()> {
        self.conn
            .execute(
                "DELETE FROM bm25_terms WHERE chunk_id IN (SELECT id FROM chunks WHERE item_key = ?1)",
                params![item_key],
            )
            .map_err(|err| ZotError::Database {
                code: "rag-delete-terms".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        self.conn
            .execute("DELETE FROM chunks WHERE item_key = ?1", params![item_key])
            .map_err(|err| ZotError::Database {
                code: "rag-delete-chunks".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        self.invalidate_bm25_stats()?;
        Ok(())
    }

    pub fn insert_terms(&self, chunk_id: i64, terms: &HashMap<String, f32>) -> ZotResult<()> {
        let mut stmt = self
            .conn
            .prepare_cached("INSERT INTO bm25_terms (term, chunk_id, tf) VALUES (?1, ?2, ?3)")
            .map_err(db_err("rag-insert-term-prepare"))?;
        for (term, tf) in terms {
            stmt.execute(params![term, chunk_id, tf])
                .map_err(db_err("rag-insert-term"))?;
        }
        Ok(())
    }

    pub fn set_embedding(&self, chunk_id: i64, embedding: &[f32]) -> ZotResult<()> {
        let bytes = encode_embedding(embedding);
        self.conn
            .execute(
                "UPDATE chunks SET embedding = ?1 WHERE id = ?2",
                params![bytes, chunk_id],
            )
            .map_err(|err| ZotError::Database {
                code: "rag-set-embedding".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        Ok(())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> ZotResult<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO index_meta (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .map_err(|err| ZotError::Database {
                code: "rag-set-meta".to_string(),
                message: err.to_string(),
                hint: None,
            })?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> ZotResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM index_meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_err("rag-get-meta"))
    }

    pub fn indexed_keys(&self) -> ZotResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT item_key FROM chunks")
            .map_err(db_err("rag-indexed-keys"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_err("rag-indexed-keys"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-indexed-keys"))
    }

    pub fn chunk_count(&self) -> ZotResult<usize> {
        self.conn
            .query_row("SELECT COUNT(*) FROM chunks", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .map_err(db_err("rag-chunk-count"))
    }

    pub fn embedding_count(&self) -> ZotResult<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chunks WHERE embedding IS NOT NULL AND length(embedding) > 0",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count as usize)
            .map_err(db_err("rag-embedding-count"))
    }

    pub fn query(
        &self,
        question: &str,
        mode: HybridMode,
        embedding: Option<&[f32]>,
        limit: usize,
    ) -> ZotResult<Vec<QueryChunk>> {
        self.query_scoped(question, mode, embedding, None, limit)
    }

    pub fn query_allowed(
        &self,
        question: &str,
        mode: HybridMode,
        embedding: Option<&[f32]>,
        allowed_item_keys: &[&str],
        limit: usize,
    ) -> ZotResult<Vec<QueryChunk>> {
        if allowed_item_keys.is_empty() {
            return Ok(Vec::new());
        }
        self.query_scoped(question, mode, embedding, Some(allowed_item_keys), limit)
    }

    fn query_scoped(
        &self,
        question: &str,
        mode: HybridMode,
        embedding: Option<&[f32]>,
        allowed_item_keys: Option<&[&str]>,
        limit: usize,
    ) -> ZotResult<Vec<QueryChunk>> {
        let bm25 = self.score_bm25(question, allowed_item_keys)?;
        let semantic = if matches!(mode, HybridMode::Semantic | HybridMode::Hybrid) {
            embedding
                .map(|values| self.score_semantic(values, allowed_item_keys))
                .transpose()?
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let merged = match mode {
            HybridMode::Bm25 => bm25,
            HybridMode::Semantic => semantic,
            HybridMode::Hybrid => reciprocal_rank_fusion(&bm25, &semantic),
        };

        Ok(merged.into_iter().take(limit).collect())
    }

    fn score_bm25(
        &self,
        question: &str,
        allowed_item_keys: Option<&[&str]>,
    ) -> ZotResult<Vec<QueryChunk>> {
        let query_terms = tokenize(question);
        if query_terms.is_empty() {
            return Ok(Vec::new());
        }
        let candidate_ids = self.matching_chunk_ids(&query_terms, allowed_item_keys)?;
        if candidate_ids.is_empty() {
            return Ok(Vec::new());
        }
        let chunks = self.load_chunks_by_ids(&candidate_ids)?;
        let avg_doc_len = self.average_doc_len(allowed_item_keys)?;
        let terms_by_chunk = self.load_terms_for_chunks(&candidate_ids)?;
        let mut df = HashMap::new();
        for term in &query_terms {
            let count = self.document_frequency(term, allowed_item_keys)?;
            df.insert(term.clone(), count as f32);
        }

        let total_docs = self.chunk_count_scoped(allowed_item_keys)?.max(1) as f32;
        let mut scored = Vec::new();
        for chunk in chunks {
            let doc_len = tokenize(&chunk.content).len() as f32;
            let terms = terms_by_chunk.get(&chunk.id);
            let mut score = 0.0_f32;
            for term in &query_terms {
                let Some(df_value) = df.get(term) else {
                    continue;
                };
                if *df_value == 0.0 {
                    continue;
                }
                let tf = terms
                    .and_then(|values| values.get(term))
                    .copied()
                    .unwrap_or(0.0);
                let idf = ((total_docs - *df_value + 0.5) / (*df_value + 0.5) + 1.0).ln();
                score +=
                    idf * (tf * 2.5) / (tf + 1.5 * (1.0 - 0.75 + 0.75 * doc_len / avg_doc_len));
            }
            if score > 0.0 {
                scored.push(QueryChunk {
                    item_key: chunk.item_key,
                    source: chunk.source,
                    score,
                    content: chunk.content,
                });
            }
        }
        scored.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(scored)
    }

    fn score_semantic(
        &self,
        embedding: &[f32],
        allowed_item_keys: Option<&[&str]>,
    ) -> ZotResult<Vec<QueryChunk>> {
        let chunks = self.load_all_chunks(allowed_item_keys)?;
        let mut scored = Vec::new();
        for chunk in chunks {
            if let Some(chunk_embedding) = chunk.embedding.as_deref() {
                let score = cosine_similarity(embedding, chunk_embedding);
                scored.push(QueryChunk {
                    item_key: chunk.item_key,
                    source: chunk.source,
                    score,
                    content: chunk.content,
                });
            }
        }
        scored.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(scored)
    }

    fn load_all_chunks(&self, allowed_item_keys: Option<&[&str]>) -> ZotResult<Vec<ChunkRow>> {
        if let Some(keys) = allowed_item_keys {
            return self.load_all_chunks_for_items(keys);
        }
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, item_key, source, content, embedding FROM chunks")
            .map_err(db_err("rag-load-chunks"))?;
        let rows = stmt
            .query_map([], |row| {
                let embedding_raw = row.get::<_, Option<Vec<u8>>>(4)?;
                let embedding = embedding_raw
                    .filter(|bytes| !bytes.is_empty())
                    .and_then(|bytes| decode_embedding(&bytes));
                Ok(ChunkRow {
                    id: row.get::<_, i64>(0)?,
                    item_key: row.get::<_, String>(1)?,
                    source: row.get::<_, String>(2)?,
                    content: row.get::<_, String>(3)?,
                    embedding,
                })
            })
            .map_err(db_err("rag-load-chunks"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-load-chunks"))
    }

    fn load_all_chunks_for_items(&self, allowed_item_keys: &[&str]) -> ZotResult<Vec<ChunkRow>> {
        if allowed_item_keys.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = repeat_placeholders(allowed_item_keys.len());
        let sql = format!(
            "SELECT id, item_key, source, content, embedding FROM chunks WHERE item_key IN ({placeholders})"
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-load-chunks"))?;
        let rows = stmt
            .query_map(params_from_iter(allowed_item_keys.iter().copied()), |row| {
                let embedding_raw = row.get::<_, Option<Vec<u8>>>(4)?;
                let embedding = embedding_raw
                    .filter(|bytes| !bytes.is_empty())
                    .and_then(|bytes| decode_embedding(&bytes));
                Ok(ChunkRow {
                    id: row.get::<_, i64>(0)?,
                    item_key: row.get::<_, String>(1)?,
                    source: row.get::<_, String>(2)?,
                    content: row.get::<_, String>(3)?,
                    embedding,
                })
            })
            .map_err(db_err("rag-load-chunks"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-load-chunks"))
    }

    fn average_doc_len(&self, allowed_item_keys: Option<&[&str]>) -> ZotResult<f32> {
        if let Some(keys) = allowed_item_keys {
            return self.compute_average_doc_len_for_items(keys);
        }
        if let Some(cached) = self
            .get_meta("bm25.avg_doc_len")?
            .and_then(|raw| raw.parse::<f32>().ok())
        {
            return Ok(cached);
        }
        let fresh = self.compute_average_doc_len()?;
        let _ = self.set_meta("bm25.avg_doc_len", &fresh.to_string());
        Ok(fresh)
    }

    fn compute_average_doc_len(&self) -> ZotResult<f32> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT content FROM chunks")
            .map_err(db_err("rag-avg-doc-len"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_err("rag-avg-doc-len"))?;
        let mut total_docs = 0usize;
        let mut total_tokens = 0usize;
        for row in rows {
            let content = row.map_err(db_err("rag-avg-doc-len"))?;
            total_docs += 1;
            total_tokens += tokenize(&content).len();
        }
        if total_docs == 0 {
            Ok(1.0)
        } else {
            Ok(total_tokens as f32 / total_docs as f32)
        }
    }

    fn compute_average_doc_len_for_items(&self, allowed_item_keys: &[&str]) -> ZotResult<f32> {
        if allowed_item_keys.is_empty() {
            return Ok(1.0);
        }
        let placeholders = repeat_placeholders(allowed_item_keys.len());
        let sql = format!("SELECT content FROM chunks WHERE item_key IN ({placeholders})");
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-avg-doc-len"))?;
        let rows = stmt
            .query_map(params_from_iter(allowed_item_keys.iter().copied()), |row| {
                row.get::<_, String>(0)
            })
            .map_err(db_err("rag-avg-doc-len"))?;
        let mut total_docs = 0usize;
        let mut total_tokens = 0usize;
        for row in rows {
            let content = row.map_err(db_err("rag-avg-doc-len"))?;
            total_docs += 1;
            total_tokens += tokenize(&content).len();
        }
        if total_docs == 0 {
            Ok(1.0)
        } else {
            Ok(total_tokens as f32 / total_docs as f32)
        }
    }

    fn matching_chunk_ids(
        &self,
        query_terms: &[String],
        allowed_item_keys: Option<&[&str]>,
    ) -> ZotResult<Vec<i64>> {
        if let Some(keys) = allowed_item_keys {
            return self.matching_chunk_ids_for_items(query_terms, keys);
        }
        let placeholders = repeat_placeholders(query_terms.len());
        let sql =
            format!("SELECT DISTINCT chunk_id FROM bm25_terms WHERE term IN ({placeholders})");
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-bm25-candidates"))?;
        let rows = stmt
            .query_map(params_from_iter(query_terms.iter()), |row| {
                row.get::<_, i64>(0)
            })
            .map_err(db_err("rag-bm25-candidates"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-bm25-candidates"))
    }

    fn matching_chunk_ids_for_items(
        &self,
        query_terms: &[String],
        allowed_item_keys: &[&str],
    ) -> ZotResult<Vec<i64>> {
        if allowed_item_keys.is_empty() {
            return Ok(Vec::new());
        }
        let term_placeholders = repeat_placeholders(query_terms.len());
        let key_placeholders = repeat_placeholders(allowed_item_keys.len());
        let sql = format!(
            "SELECT DISTINCT t.chunk_id
             FROM bm25_terms t
             JOIN chunks c ON c.id = t.chunk_id
             WHERE t.term IN ({term_placeholders})
             AND c.item_key IN ({key_placeholders})"
        );
        let params = query_terms
            .iter()
            .map(String::as_str)
            .chain(allowed_item_keys.iter().copied());
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-bm25-candidates"))?;
        let rows = stmt
            .query_map(params_from_iter(params), |row| row.get::<_, i64>(0))
            .map_err(db_err("rag-bm25-candidates"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-bm25-candidates"))
    }

    fn document_frequency(&self, term: &str, allowed_item_keys: Option<&[&str]>) -> ZotResult<i64> {
        let Some(keys) = allowed_item_keys else {
            return self
                .conn
                .query_row(
                    "SELECT COUNT(DISTINCT chunk_id) FROM bm25_terms WHERE term = ?1",
                    params![term],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map(|count| count.unwrap_or(0))
                .map_err(db_err("rag-bm25-df"));
        };
        if keys.is_empty() {
            return Ok(0);
        }
        let placeholders = repeat_placeholders(keys.len());
        let sql = format!(
            "SELECT COUNT(DISTINCT t.chunk_id)
             FROM bm25_terms t
             JOIN chunks c ON c.id = t.chunk_id
             WHERE t.term = ?
             AND c.item_key IN ({placeholders})"
        );
        let params = std::iter::once(term).chain(keys.iter().copied());
        self.conn
            .query_row(&sql, params_from_iter(params), |row| row.get::<_, i64>(0))
            .optional()
            .map(|count| count.unwrap_or(0))
            .map_err(db_err("rag-bm25-df"))
    }

    fn chunk_count_scoped(&self, allowed_item_keys: Option<&[&str]>) -> ZotResult<usize> {
        let Some(keys) = allowed_item_keys else {
            return self.chunk_count();
        };
        if keys.is_empty() {
            return Ok(0);
        }
        let placeholders = repeat_placeholders(keys.len());
        let sql = format!("SELECT COUNT(*) FROM chunks WHERE item_key IN ({placeholders})");
        self.conn
            .query_row(&sql, params_from_iter(keys.iter().copied()), |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .map_err(db_err("rag-chunk-count"))
    }

    fn load_chunks_by_ids(&self, chunk_ids: &[i64]) -> ZotResult<Vec<ChunkRow>> {
        if chunk_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = repeat_placeholders(chunk_ids.len());
        let sql = format!(
            "SELECT id, item_key, source, content, embedding FROM chunks WHERE id IN ({placeholders})"
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-load-chunks"))?;
        let rows = stmt
            .query_map(params_from_iter(chunk_ids.iter()), |row| {
                let embedding_raw = row.get::<_, Option<Vec<u8>>>(4)?;
                let embedding = embedding_raw
                    .filter(|bytes| !bytes.is_empty())
                    .and_then(|bytes| decode_embedding(&bytes));
                Ok(ChunkRow {
                    id: row.get::<_, i64>(0)?,
                    item_key: row.get::<_, String>(1)?,
                    source: row.get::<_, String>(2)?,
                    content: row.get::<_, String>(3)?,
                    embedding,
                })
            })
            .map_err(db_err("rag-load-chunks"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(db_err("rag-load-chunks"))
    }

    fn load_terms_for_chunks(
        &self,
        chunk_ids: &[i64],
    ) -> ZotResult<HashMap<i64, HashMap<String, f32>>> {
        if chunk_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = repeat_placeholders(chunk_ids.len());
        let sql =
            format!("SELECT chunk_id, term, tf FROM bm25_terms WHERE chunk_id IN ({placeholders})");
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(db_err("rag-load-terms"))?;
        let rows = stmt
            .query_map(params_from_iter(chunk_ids.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, f32>(2)?,
                ))
            })
            .map_err(db_err("rag-load-terms"))?;
        let mut terms = HashMap::<i64, HashMap<String, f32>>::new();
        for row in rows {
            let (chunk_id, term, tf) = row.map_err(db_err("rag-load-terms"))?;
            terms.entry(chunk_id).or_default().insert(term, tf);
        }
        Ok(terms)
    }
}

#[derive(Debug)]
struct ChunkRow {
    id: i64,
    item_key: String,
    source: String,
    content: String,
    embedding: Option<Vec<f32>>,
}

pub fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split_whitespace()
        .map(|word| word.trim_matches(|ch: char| !ch.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub fn compute_term_frequencies(tokens: &[String]) -> HashMap<String, f32> {
    let total = tokens.len() as f32;
    let mut counts = HashMap::new();
    if total == 0.0 {
        return counts;
    }
    for token in tokens {
        *counts.entry(token.clone()).or_insert(0.0) += 1.0;
    }
    for value in counts.values_mut() {
        *value /= total;
    }
    counts
}

pub fn build_metadata_chunk(item: &Item) -> String {
    let authors = item
        .creators
        .iter()
        .map(|creator| creator.full_name())
        .collect::<Vec<_>>()
        .join(", ");
    let mut parts = vec![
        format!("Title: {}", item.title),
        format!("Authors: {authors}"),
    ];
    if let Some(abstract_note) = item.abstract_note.as_deref() {
        parts.push(format!("Abstract: {abstract_note}"));
    }
    if !item.tags.is_empty() {
        parts.push(format!("Tags: {}", item.tags.join(", ")));
    }
    parts.join("\n")
}

pub fn chunk_text(text: &str, paper_title: &str, max_tokens: usize, overlap: usize) -> Vec<String> {
    let words = text.split_whitespace().collect::<Vec<_>>();
    if words.is_empty() {
        return Vec::new();
    }
    let step = max_tokens.saturating_sub(overlap).max(1);
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let end = usize::min(index + max_tokens, words.len());
        let chunk = words[index..end].join(" ");
        chunks.push(format!("[{paper_title}] {chunk}"));
        if end == words.len() {
            break;
        }
        index += step;
    }
    chunks
}

fn default_workspaces_dir() -> PathBuf {
    zot_core::AppConfig::state_dir().join("workspaces")
}

fn repeat_placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(",")
}

fn workspace_path_boundary(path: &Path) -> ZotError {
    ZotError::InvalidInput {
        code: "workspace-path-boundary".to_string(),
        message: format!(
            "Workspace path resolves outside the configured root: {}",
            path.display()
        ),
        hint: Some(
            "Remove workspace symlinks or reparse points that leave the workspace root".to_string(),
        ),
    }
}

fn reciprocal_rank_fusion(left: &[QueryChunk], right: &[QueryChunk]) -> Vec<QueryChunk> {
    let mut scores: BTreeMap<(String, String, String), f32> = BTreeMap::new();
    let mut chunks = BTreeMap::new();
    for (rank, chunk) in left.iter().enumerate() {
        let key = (
            chunk.item_key.clone(),
            chunk.source.clone(),
            chunk.content.clone(),
        );
        *scores.entry(key.clone()).or_insert(0.0) += 1.0 / (60.0 + rank as f32 + 1.0);
        chunks.insert(key, chunk.clone());
    }
    for (rank, chunk) in right.iter().enumerate() {
        let key = (
            chunk.item_key.clone(),
            chunk.source.clone(),
            chunk.content.clone(),
        );
        *scores.entry(key.clone()).or_insert(0.0) += 1.0 / (60.0 + rank as f32 + 1.0);
        chunks.insert(key, chunk.clone());
    }
    let mut merged = scores
        .into_iter()
        .filter_map(|(key, score)| {
            chunks.get(&key).cloned().map(|mut chunk| {
                chunk.score = score;
                chunk
            })
        })
        .collect::<Vec<_>>();
    merged.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    merged
}

fn cosine_similarity(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    let dot = left
        .iter()
        .zip(right.iter())
        .map(|(a, b)| a * b)
        .sum::<f32>();
    let left_norm = left.iter().map(|value| value * value).sum::<f32>().sqrt();
    let right_norm = right.iter().map(|value| value * value).sum::<f32>().sqrt();
    if left_norm == 0.0 || right_norm == 0.0 {
        0.0
    } else {
        dot / (left_norm * right_norm)
    }
}

/// Encode an embedding as little-endian f32 bytes for BLOB storage.
fn encode_embedding(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Decode little-endian f32 bytes stored in a chunk's BLOB column.
fn decode_embedding(bytes: &[u8]) -> Option<Vec<f32>> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
    )
}

fn db_err(code: &'static str) -> impl Fn(rusqlite::Error) -> ZotError {
    move |err| ZotError::Database {
        code: code.to_string(),
        message: err.to_string(),
        hint: None,
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::{
        HybridMode, RagIndex, WorkspaceName, WorkspaceStore, build_metadata_chunk,
        compute_term_frequencies, tokenize,
    };
    use zot_core::{Creator, Item, Workspace, WorkspaceItem};

    #[test]
    fn workspace_store_save_round_trips_updates() {
        let dir = tempdir().expect("tempdir");
        let store = WorkspaceStore::new(Some(dir.path().to_path_buf()));
        let mut workspace = Workspace {
            name: "llm-safety".to_string(),
            created: "2026-01-01T00:00:00Z".to_string(),
            description: "initial".to_string(),
            items: Vec::new(),
        };

        store.save(&workspace).expect("first save");
        workspace.description = "updated".to_string();
        workspace.items.push(WorkspaceItem {
            key: "ATTN001".to_string(),
            title: "Attention Is All You Need".to_string(),
            added: "2026-01-02T00:00:00Z".to_string(),
        });
        store.save(&workspace).expect("overwrite save");

        let name = WorkspaceName::parse("llm-safety").expect("valid name");
        let loaded = store.load(&name).expect("load workspace");
        assert_eq!(loaded.description, "updated");
        assert_eq!(loaded.items.len(), 1);
    }

    #[test]
    fn workspace_name_accepts_only_kebab_case() {
        for valid in ["a", "llm-safety", "workspace-2026"] {
            assert!(
                WorkspaceName::parse(valid).is_ok(),
                "expected valid: {valid}"
            );
        }
        for invalid in [
            "",
            ".",
            "..",
            "../escape",
            "folder/name",
            r"folder\name",
            "/absolute",
            r"C:\absolute",
            r"C:relative",
            r"\\server\share",
            "UpperCase",
            "two--dashes",
            "trailing-",
        ] {
            let err = WorkspaceName::parse(invalid).expect_err("expected invalid name");
            assert_eq!(
                err.payload().code,
                "invalid-workspace-name",
                "input: {invalid}"
            );
        }
    }

    #[test]
    fn save_rejects_unvalidated_workspace_name() {
        let dir = tempdir().expect("tempdir");
        let store = WorkspaceStore::new(Some(dir.path().to_path_buf()));
        let workspace = Workspace {
            name: "../escape".to_string(),
            created: "2026-01-01T00:00:00Z".to_string(),
            description: String::new(),
            items: Vec::new(),
        };

        let err = store.save(&workspace).expect_err("invalid name must fail");
        assert_eq!(err.payload().code, "invalid-workspace-name");
        assert!(!dir.path().join("escape.toml").exists());
    }

    #[cfg(unix)]
    #[test]
    fn load_rejects_workspace_symlink_outside_root() {
        use std::os::unix::fs::symlink;

        let root = tempdir().expect("workspace root");
        let outside = tempdir().expect("outside root");
        let outside_file = outside.path().join("outside.toml");
        std::fs::write(
            &outside_file,
            "created = 'x'\ndescription = ''\nitems = []\n",
        )
        .expect("write outside file");
        symlink(&outside_file, root.path().join("demo.toml")).expect("create symlink");
        let store = WorkspaceStore::new(Some(root.path().to_path_buf()));
        let name = WorkspaceName::parse("demo").expect("valid name");

        let err = store.load(&name).expect_err("external symlink must fail");
        assert_eq!(err.payload().code, "workspace-path-boundary");
    }

    #[test]
    fn rag_index_bm25_query_returns_matching_chunks() {
        let dir = tempdir().expect("tempdir");
        let index = RagIndex::open(dir.path().join("query.idx.sqlite")).expect("open index");

        let first = "transformer attention mechanism".to_string();
        let first_id = index
            .insert_chunk("ATTN001", "metadata", &first)
            .expect("insert first chunk");
        index
            .insert_terms(first_id, &compute_term_frequencies(&tokenize(&first)))
            .expect("insert first terms");

        let second = "protein folding benchmark".to_string();
        let second_id = index
            .insert_chunk("PROT001", "metadata", &second)
            .expect("insert second chunk");
        index
            .insert_terms(second_id, &compute_term_frequencies(&tokenize(&second)))
            .expect("insert second terms");

        let results = index
            .query("attention", HybridMode::Bm25, None, 10)
            .expect("bm25 query");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].item_key, "ATTN001");
    }

    #[test]
    fn metadata_chunk_includes_authors_and_tags() {
        let item = Item {
            key: "ATTN001".to_string(),
            item_type: "journalArticle".to_string(),
            title: "Attention Is All You Need".to_string(),
            creators: vec![Creator {
                first_name: "Ashish".to_string(),
                last_name: "Vaswani".to_string(),
                creator_type: "author".to_string(),
            }],
            abstract_note: Some("We propose a new architecture.".to_string()),
            date: Some("2017".to_string()),
            url: None,
            doi: None,
            tags: vec!["transformer".to_string()],
            collections: Vec::new(),
            date_added: None,
            date_modified: None,
            extra: Default::default(),
        };

        let chunk = build_metadata_chunk(&item);
        assert!(chunk.contains("Authors: Ashish Vaswani"));
        assert!(chunk.contains("Tags: transformer"));
    }

    #[test]
    fn rag_index_open_enables_wal_journal_mode() {
        let dir = tempdir().expect("tempdir");
        let index = RagIndex::open(dir.path().join("wal.idx.sqlite")).expect("open index");
        let mode: String = index
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("query journal_mode");
        assert_eq!(mode.to_lowercase(), "wal");
    }

    #[test]
    fn rag_index_reopen_preserves_prior_chunks_without_clear() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("persistent.idx.sqlite");

        {
            let index = RagIndex::open(&path).expect("initial open");
            index
                .insert_chunk("ATTN001", "metadata", "transformer attention")
                .expect("insert chunk");
            assert_eq!(index.chunk_count().expect("count after insert"), 1);
        }

        let reopened = RagIndex::open(&path).expect("reopen");
        assert_eq!(
            reopened.chunk_count().expect("count after reopen"),
            1,
            "RagIndex::open must not wipe existing chunks"
        );
    }

    #[test]
    fn rag_index_remove_item_chunks_clears_previous_versions() {
        let dir = tempdir().expect("tempdir");
        let index = RagIndex::open(dir.path().join("replace.idx.sqlite")).expect("open index");

        let first = "transformer attention mechanism".to_string();
        let first_id = index
            .insert_chunk("ATTN001", "metadata", &first)
            .expect("insert first chunk");
        index
            .insert_terms(first_id, &compute_term_frequencies(&tokenize(&first)))
            .expect("insert first terms");

        index
            .remove_item_chunks("ATTN001")
            .expect("remove prior item chunks");

        let second = "updated transformer summary".to_string();
        let second_id = index
            .insert_chunk("ATTN001", "metadata", &second)
            .expect("insert replacement chunk");
        index
            .insert_terms(second_id, &compute_term_frequencies(&tokenize(&second)))
            .expect("insert replacement terms");

        assert_eq!(index.chunk_count().expect("chunk count after replace"), 1);
        assert_eq!(index.indexed_keys().expect("indexed keys"), vec!["ATTN001"]);
    }

    #[test]
    fn bm25_average_doc_len_uses_full_corpus() {
        let dir = tempdir().expect("tempdir");
        let index = RagIndex::open(dir.path().join("avg.idx.sqlite")).expect("open index");

        let matching = "attention".to_string();
        let matching_id = index
            .insert_chunk("ATTN001", "metadata", &matching)
            .expect("insert matching chunk");
        index
            .insert_terms(matching_id, &compute_term_frequencies(&tokenize(&matching)))
            .expect("insert matching terms");

        let non_matching = ["protein"; 9].join(" ");
        let non_matching_id = index
            .insert_chunk("PROT001", "metadata", &non_matching)
            .expect("insert non-matching chunk");
        index
            .insert_terms(
                non_matching_id,
                &compute_term_frequencies(&tokenize(&non_matching)),
            )
            .expect("insert non-matching terms");

        assert_eq!(
            index.average_doc_len(None).expect("average doc length"),
            5.0
        );
    }
}
