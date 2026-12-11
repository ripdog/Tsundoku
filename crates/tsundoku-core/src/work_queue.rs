//! Durable, process-safe work assignment independent of translation or LLM providers.
//!
//! Tasks carry JSON payloads/results and an optional predecessor. SQLite transactions
//! serialize claims and submissions. A queue is staged before it is sealed for workers.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use thiserror::Error;

/// Errors from durable work storage or invalid state transitions.
#[derive(Debug, Error)]
pub enum QueueError {
    /// SQLite storage failure.
    #[error("Work queue storage: {0}")]
    Storage(#[from] rusqlite::Error),
    /// Invalid serialized metadata or payload.
    #[error("Work queue JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// Invalid operation or stale assignment.
    #[error("Work queue: {0}")]
    Invalid(String),
}

/// A task staged by a domain-specific workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSpec {
    /// Stable identifier within this queue.
    pub id: String,
    /// Domain-defined task type.
    pub kind: String,
    /// Instructions and source data, with no provider coupling.
    pub payload: Value,
    /// Task which must complete before this task may be claimed.
    pub predecessor: Option<String>,
}

/// An assignment returned to a worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    /// Assigned task.
    pub task: TaskSpec,
    /// Unique token for this assignment; changes after release and reassignment.
    pub token: String,
    /// Worker label recorded for observability.
    pub worker: String,
    /// Completed predecessor result, for contextual workflows.
    pub predecessor_result: Option<Value>,
}

/// Persisted task state for inspection/export.
#[derive(Debug, Serialize)]
pub struct TaskRecord {
    /// Task definition.
    pub task: TaskSpec,
    /// pending, assigned, or completed.
    pub state: String,
    /// Current or most recent worker.
    pub worker: Option<String>,
    /// Current or completed claim token.
    pub token: Option<String>,
    /// Accepted result, if complete.
    pub result: Option<Value>,
}

/// Queue progress counts.
#[derive(Debug, Serialize)]
pub struct QueueStatus {
    /// Whether task preparation is complete.
    pub sealed: bool,
    /// Total staged tasks.
    pub total: u64,
    /// Tasks awaiting assignment, including blocked tasks.
    pub pending: u64,
    /// Pending tasks whose predecessors are complete.
    pub ready: u64,
    /// Outstanding assignments.
    pub assigned: u64,
    /// Accepted results.
    pub completed: u64,
}

/// Outstanding assignment summary used for recovery and monitoring.
#[derive(Debug, Serialize)]
pub struct AssignmentSummary {
    /// Task ID.
    pub id: String,
    /// Domain-defined task kind.
    pub kind: String,
    /// Assigned worker.
    pub worker: String,
    /// Current claim token.
    pub token: String,
}

/// A SQLite-backed queue. Use on a local filesystem, not a shared network drive.
pub struct WorkQueue {
    conn: Connection,
}

impl WorkQueue {
    /// Creates a queue, refusing to overwrite an existing file.
    pub fn create(path: &Path, metadata: &Value) -> Result<Self, QueueError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temp = tempfile::Builder::new()
            .prefix(".queue-init-")
            .tempfile_in(parent)
            .map_err(|e| QueueError::Invalid(format!("Cannot initialize queue: {e}")))?;
        let conn = Connection::open(temp.path())?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;
            BEGIN IMMEDIATE;
            CREATE TABLE queue (id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL, metadata TEXT NOT NULL, sealed INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE tasks (seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, payload TEXT NOT NULL,
                predecessor TEXT REFERENCES tasks(id), state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','assigned','completed')),
                token TEXT, worker TEXT, result TEXT);
            CREATE INDEX tasks_state ON tasks(state,seq);")?;
        conn.execute(
            "INSERT INTO queue(id,version,metadata) VALUES(1,1,?1)",
            [serde_json::to_string(metadata)?],
        )?;
        conn.execute_batch("COMMIT;")?;
        drop(conn);
        temp.as_file()
            .sync_all()
            .map_err(|e| QueueError::Invalid(e.to_string()))?;
        temp.persist_noclobber(path)
            .map_err(|e| QueueError::Invalid(format!("Cannot create {}: {e}", path.display())))?;
        Self::open(path)
    }

    /// Opens an existing queue and checks its schema version.
    pub fn open(path: &Path) -> Result<Self, QueueError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        let version: i64 =
            conn.query_row("SELECT version FROM queue WHERE id=1", [], |r| r.get(0))?;
        if version != 1 {
            return Err(QueueError::Invalid(format!(
                "Unsupported schema version {version}"
            )));
        }
        Ok(Self { conn })
    }

    /// Returns immutable workflow metadata.
    pub fn metadata(&self) -> Result<Value, QueueError> {
        let raw: String =
            self.conn
                .query_row("SELECT metadata FROM queue WHERE id=1", [], |r| r.get(0))?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// Atomically stages a group of tasks. Predecessors must exist or occur earlier in this batch.
    pub fn add_tasks(&mut self, tasks: &[TaskSpec]) -> Result<(), QueueError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sealed: bool = tx.query_row("SELECT sealed FROM queue WHERE id=1", [], |r| r.get(0))?;
        if sealed {
            return Err(QueueError::Invalid("Queue is already sealed".into()));
        }
        for task in tasks {
            if task.id.is_empty() || task.kind.is_empty() {
                return Err(QueueError::Invalid("Empty task ID or kind".into()));
            }
            if task.predecessor.as_deref() == Some(&task.id) {
                return Err(QueueError::Invalid("A task cannot depend on itself".into()));
            }
            tx.execute(
                "INSERT INTO tasks(id,kind,payload,predecessor) VALUES(?1,?2,?3,?4)",
                params![
                    task.id,
                    task.kind,
                    serde_json::to_string(&task.payload)?,
                    task.predecessor
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Enables claims after all tasks have been staged.
    pub fn seal(&mut self) -> Result<(), QueueError> {
        self.conn
            .execute("UPDATE queue SET sealed=1 WHERE id=1", [])?;
        Ok(())
    }

    /// Returns a task by ID, including its persistent assignment/result.
    pub fn task(&self, id: &str) -> Result<Option<TaskRecord>, QueueError> {
        let raw = self.conn.query_row("SELECT id,kind,payload,predecessor,state,worker,token,result FROM tasks WHERE id=?1", [id], |r| {
            Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,
                r.get::<_,String>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?))
        }).optional()?;
        raw.map(
            |(id, kind, payload, predecessor, state, worker, token, result)| {
                Ok(TaskRecord {
                    task: TaskSpec {
                        id,
                        kind,
                        payload: serde_json::from_str(&payload)?,
                        predecessor,
                    },
                    state,
                    worker,
                    token,
                    result: result.map(|s| serde_json::from_str(&s)).transpose()?,
                })
            },
        )
        .transpose()
    }

    /// Claims the oldest eligible task. Assignments never expire automatically.
    pub fn claim(&mut self, worker: &str) -> Result<Option<Assignment>, QueueError> {
        if worker.trim().is_empty() {
            return Err(QueueError::Invalid("Worker label must not be empty".into()));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sealed: bool = tx.query_row("SELECT sealed FROM queue WHERE id=1", [], |r| r.get(0))?;
        if !sealed {
            return Err(QueueError::Invalid(
                "Preparation is incomplete; resume prepare first".into(),
            ));
        }
        let row = tx.query_row("SELECT t.id,t.kind,t.payload,t.predecessor,p.result FROM tasks t
            LEFT JOIN tasks p ON p.id=t.predecessor
            WHERE t.state='pending' AND (t.predecessor IS NULL OR p.state='completed') ORDER BY t.seq LIMIT 1", [], |r| {
                Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?))
            }).optional()?;
        let Some((id, kind, payload, predecessor, previous)) = row else {
            return Ok(None);
        };
        let token: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let assignment = Assignment {
            task: TaskSpec {
                id: id.clone(),
                kind,
                payload: serde_json::from_str(&payload)?,
                predecessor,
            },
            token: token.clone(),
            worker: worker.into(),
            predecessor_result: previous.map(|s| serde_json::from_str(&s)).transpose()?,
        };
        tx.execute(
            "UPDATE tasks SET state='assigned',token=?1,worker=?2 WHERE id=?3",
            params![token, worker, id],
        )?;
        tx.commit()?;
        Ok(Some(assignment))
    }

    /// Accepts a result only for the current claim. Identical repeated submissions are idempotent.
    pub fn submit(&mut self, id: &str, token: &str, result: &Value) -> Result<(), QueueError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT state,token,result FROM tasks WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((state, current, previous)) = row else {
            return Err(QueueError::Invalid(format!("Unknown task {id}")));
        };
        if current.as_deref() != Some(token) {
            return Err(QueueError::Invalid("Stale or invalid claim token".into()));
        }
        if state == "completed"
            && previous
                .map(|s| serde_json::from_str::<Value>(&s))
                .transpose()?
                .as_ref()
                == Some(result)
        {
            return Ok(());
        }
        if state != "assigned" {
            return Err(QueueError::Invalid(
                "Task is not assigned (or a different result was already accepted)".into(),
            ));
        }
        tx.execute(
            "UPDATE tasks SET state='completed',result=?1 WHERE id=?2",
            params![serde_json::to_string(result)?, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Explicitly requeues an assignment, invalidating its token.
    pub fn release(&mut self, id: &str, token: &str) -> Result<(), QueueError> {
        let changed = self.conn.execute("UPDATE tasks SET state='pending',token=NULL,worker=NULL WHERE id=?1 AND token=?2 AND state='assigned'", params![id,token])?;
        if changed != 1 {
            return Err(QueueError::Invalid(
                "Task is not assigned or token is stale".into(),
            ));
        }
        Ok(())
    }

    /// Lists outstanding assignments without copying potentially large source payloads.
    pub fn assignments(&self) -> Result<Vec<AssignmentSummary>, QueueError> {
        let mut query = self.conn.prepare(
            "SELECT id,kind,worker,token FROM tasks WHERE state='assigned' ORDER BY seq",
        )?;
        Ok(query
            .query_map([], |r| {
                Ok(AssignmentSummary {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    worker: r.get(2)?,
                    token: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Returns aggregate progress; ready is zero until preparation is sealed.
    pub fn status(&self) -> Result<QueueStatus, QueueError> {
        Ok(self.conn.query_row("SELECT q.sealed,COUNT(t.id),
            COUNT(CASE WHEN t.state='pending' THEN 1 END),
            COUNT(CASE WHEN q.sealed=1 AND t.state='pending' AND (t.predecessor IS NULL OR p.state='completed') THEN 1 END),
            COUNT(CASE WHEN t.state='assigned' THEN 1 END),COUNT(CASE WHEN t.state='completed' THEN 1 END)
            FROM queue q LEFT JOIN tasks t ON 1=1 LEFT JOIN tasks p ON p.id=t.predecessor WHERE q.id=1", [], |r| {
            // SQLite COUNT is a nonnegative signed integer.
            Ok(QueueStatus {sealed:r.get(0)?,total:r.get::<_,i64>(1)? as u64,pending:r.get::<_,i64>(2)? as u64,ready:r.get::<_,i64>(3)? as u64,assigned:r.get::<_,i64>(4)? as u64,completed:r.get::<_,i64>(5)? as u64})
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn spec(id: &str, predecessor: Option<&str>) -> TaskSpec {
        TaskSpec {
            id: id.into(),
            kind: "test".into(),
            payload: json!({"source":id}),
            predecessor: predecessor.map(str::to_string),
        }
    }
    #[test]
    fn durable_lifecycle_and_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.db");
        let mut q = WorkQueue::create(&path, &json!({"job":"test"})).unwrap();
        q.add_tasks(&[spec("a", None), spec("b", Some("a")), spec("c", None)])
            .unwrap();
        assert!(q.claim("agent").is_err());
        q.seal().unwrap();
        let a = q.claim("one").unwrap().unwrap();
        assert_eq!(q.claim("two").unwrap().unwrap().task.id, "c");
        assert!(q.claim("three").unwrap().is_none());
        drop(q);
        let mut q = WorkQueue::open(&path).unwrap();
        assert_eq!(q.task("a").unwrap().unwrap().state, "assigned");
        q.submit("a", &a.token, &json!("translated")).unwrap();
        q.submit("a", &a.token, &json!("translated")).unwrap();
        assert!(q.submit("a", &a.token, &json!("different")).is_err());
        let b = q.claim("one").unwrap().unwrap();
        assert_eq!(b.predecessor_result, Some(json!("translated")));
        q.release("b", &b.token).unwrap();
        let new = q.claim("two").unwrap().unwrap();
        assert_ne!(b.token, new.token);
        assert!(q.submit("b", &b.token, &json!("stale")).is_err());
        assert!(q.release("a", &a.token).is_err());
        assert_eq!(q.status().unwrap().completed, 1);
    }
    #[test]
    fn concurrent_claims_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.db");
        let mut q = WorkQueue::create(&path, &json!({})).unwrap();
        q.add_tasks(
            &(0..20)
                .map(|n| spec(&n.to_string(), None))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        q.seal().unwrap();
        let workers: Vec<_> = (0..20)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    WorkQueue::open(&path)
                        .unwrap()
                        .claim("worker")
                        .unwrap()
                        .unwrap()
                        .task
                        .id
                })
            })
            .collect();
        let ids: std::collections::HashSet<_> =
            workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert_eq!(ids.len(), 20);
    }
    #[test]
    fn generic_json_results_and_safe_creation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.db");
        let mut q = WorkQueue::create(&path, &json!({"workflow":"other"})).unwrap();
        assert!(WorkQueue::create(&path, &json!({"overwrite":true})).is_err());
        assert_eq!(q.metadata().unwrap(), json!({"workflow":"other"}));
        assert!(WorkQueue::open(&dir.path().join("missing.db")).is_err());
        assert!(!dir.path().join("missing.db").exists());
        assert!(q.add_tasks(&[spec("self", Some("self"))]).is_err());
        q.add_tasks(&[spec("structured", None)]).unwrap();
        q.seal().unwrap();
        assert!(q.add_tasks(&[spec("late", None)]).is_err());
        let assignment = q.claim("worker").unwrap().unwrap();
        let result = json!({"items":[{"original":"말포이","english":"Malfoy"}]});
        q.submit("structured", &assignment.token, &result).unwrap();
        assert_eq!(q.task("structured").unwrap().unwrap().result, Some(result));
    }

    #[test]
    fn staging_batch_rolls_back_on_bad_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let mut q = WorkQueue::create(&dir.path().join("queue.db"), &json!({})).unwrap();
        assert!(
            q.add_tasks(&[spec("a", None), spec("b", Some("missing"))])
                .is_err()
        );
        assert_eq!(q.status().unwrap().total, 0);
    }
}
