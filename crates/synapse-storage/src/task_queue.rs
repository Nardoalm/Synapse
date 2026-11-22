//! Durable task queue primitives. Workers must use leases and idempotency keys for effects.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row, postgres::PgRow};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("database operation failed: {0}")]
    Database(#[from] sqlx::Error),
    #[error("invalid queue limit")]
    InvalidLimit,
    #[error("task not found or not owned")]
    NotFound,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewTask {
    pub owner_id: String,
    pub project_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub description: String,
    pub idempotency_key: String,
    pub priority: i16,
    pub scheduled_at: chrono::DateTime<chrono::Utc>,
    pub token_budget: u64,
    pub resource_budget: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: Uuid,
    pub owner_id: String,
    pub project_id: Option<Uuid>,
    pub description: String,
    pub status: String,
    pub priority: i16,
    pub stage: String,
    pub progress: Value,
    pub checkpoint: Option<Value>,
    pub token_budget: u64,
    pub tokens_used: u64,
    pub attempt: i32,
    pub cancel_requested: bool,
}
fn decode(r: PgRow) -> TaskRecord {
    TaskRecord {
        id: r.get("id"),
        owner_id: r.get("owner_id"),
        project_id: r.get("project_id"),
        description: r.get("description"),
        status: r.get("status"),
        priority: r.get("priority"),
        stage: r.get("stage"),
        progress: r.get("progress"),
        checkpoint: r.get("checkpoint"),
        token_budget: r.get::<i64, _>("token_budget") as u64,
        tokens_used: r.get::<i64, _>("tokens_used") as u64,
        attempt: r.get("attempt"),
        cancel_requested: r.get("cancel_requested"),
    }
}
const COLS: &str = "id,owner_id,project_id,description,status,priority,stage,progress,checkpoint,token_budget,tokens_used,attempt,cancel_requested";
pub struct TaskQueue {
    pool: PgPool,
}
impl TaskQueue {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    pub async fn enqueue(&self, t: NewTask) -> Result<Uuid, QueueError> {
        let id = Uuid::new_v4();
        let row=sqlx::query("INSERT INTO tasks(id,owner_id,project_id,session_id,description,status,idempotency_key,priority,scheduled_at,token_budget,resource_budget) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$8,$9,$10) ON CONFLICT(owner_id,idempotency_key) WHERE idempotency_key IS NOT NULL DO UPDATE SET idempotency_key=EXCLUDED.idempotency_key RETURNING id").bind(id).bind(t.owner_id).bind(t.project_id).bind(t.session_id).bind(t.description).bind(t.idempotency_key).bind(t.priority).bind(t.scheduled_at).bind(t.token_budget as i64).bind(t.resource_budget).fetch_one(&self.pool).await?;
        Ok(row.get("id"))
    }
    pub async fn claim(
        &self,
        worker: &str,
        max_concurrent: i64,
        lease_seconds: i64,
    ) -> Result<Option<TaskRecord>, QueueError> {
        if max_concurrent < 1 || lease_seconds < 1 {
            return Err(QueueError::InvalidLimit);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(912837465)")
            .execute(&mut *tx)
            .await?;
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE status='running' AND lease_until>now()",
        )
        .fetch_one(&mut *tx)
        .await?;
        if active >= max_concurrent {
            tx.commit().await?;
            return Ok(None);
        }
        let sql = format!(
            "WITH candidate AS (SELECT id FROM tasks WHERE status='queued' AND scheduled_at<=now() AND cancel_requested=FALSE ORDER BY priority DESC,scheduled_at,created_at FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE tasks SET status='running',stage='starting',lease_owner=$1,lease_until=now()+($2 * interval '1 second'),attempt=attempt+1,updated_at=now() WHERE id=(SELECT id FROM candidate) RETURNING {COLS}"
        );
        let row = sqlx::query(&sql)
            .bind(worker)
            .bind(lease_seconds)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some(ref r) = row {
            let id: Uuid = r.get("id");
            let attempt: i32 = r.get("attempt");
            sqlx::query("INSERT INTO task_runs(task_id,attempt,worker_id,status) VALUES($1,$2,$3,'running')").bind(id).bind(attempt).bind(worker).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO task_events(task_id,kind,payload) VALUES($1,'claimed',jsonb_build_object('worker',$2))").bind(id).bind(worker).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(row.map(decode))
    }
    pub async fn request_cancel(&self, owner: &str, id: Uuid) -> Result<bool, QueueError> {
        let res=sqlx::query("UPDATE tasks SET cancel_requested=TRUE,status=CASE WHEN status='queued' THEN 'cancelled' ELSE status END,updated_at=now() WHERE id=$1 AND owner_id=$2 AND status IN ('queued','running')").bind(id).bind(owner).execute(&self.pool).await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn checkpoint(
        &self,
        id: Uuid,
        worker: &str,
        stage: &str,
        data: Value,
        progress: Value,
        tokens: u64,
    ) -> Result<(), QueueError> {
        let mut tx = self.pool.begin().await?;
        let res=sqlx::query("UPDATE tasks SET checkpoint=$3,stage=$4,progress=$5,tokens_used=tokens_used+$6,lease_until=now()+interval '60 seconds',updated_at=now() WHERE id=$1 AND lease_owner=$2 AND status='running' AND cancel_requested=FALSE AND tokens_used+$6<=token_budget").bind(id).bind(worker).bind(data).bind(stage).bind(&progress).bind(tokens as i64).execute(&mut *tx).await?;
        if res.rows_affected() == 0 {
            return Err(QueueError::NotFound);
        }
        sqlx::query("INSERT INTO task_events(task_id,kind,payload) VALUES($1,'progress',jsonb_build_object('stage',$2,'progress',$3))").bind(id).bind(stage).bind(progress).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn finish(
        &self,
        id: Uuid,
        worker: &str,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), QueueError> {
        if !["completed", "failed", "cancelled", "waiting_approval"].contains(&status) {
            return Err(QueueError::NotFound);
        }
        let mut tx = self.pool.begin().await?;
        let res=sqlx::query("UPDATE tasks SET status=$3,stage=$3,lease_owner=NULL,lease_until=NULL,finished_at=CASE WHEN $3 IN ('completed','failed','cancelled') THEN now() ELSE finished_at END,updated_at=now() WHERE id=$1 AND lease_owner=$2 AND status='running'").bind(id).bind(worker).bind(status).execute(&mut *tx).await?;
        if res.rows_affected() == 0 {
            return Err(QueueError::NotFound);
        }
        sqlx::query("UPDATE task_runs SET status=$3,error=$4,finished_at=now() WHERE task_id=$1 AND worker_id=$2 AND finished_at IS NULL").bind(id).bind(worker).bind(status).bind(error).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO task_events(task_id,kind,payload) VALUES($1,'finished',jsonb_build_object('status',$2,'error',$3))").bind(id).bind(status).bind(error).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn recover_expired(&self) -> Result<u64, QueueError> {
        let res=sqlx::query("UPDATE tasks SET status=CASE WHEN cancel_requested THEN 'cancelled' ELSE 'queued' END,lease_owner=NULL,lease_until=NULL,stage=CASE WHEN cancel_requested THEN 'cancelled' ELSE 'recovered' END,updated_at=now() WHERE status='running' AND lease_until<now()").execute(&self.pool).await?;
        Ok(res.rows_affected())
    }
    pub async fn get(&self, owner: &str, id: Uuid) -> Result<Option<TaskRecord>, QueueError> {
        let row = sqlx::query(&format!(
            "SELECT {COLS} FROM tasks WHERE owner_id=$1 AND id=$2"
        ))
        .bind(owner)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(decode))
    }
    pub async fn list(&self, owner: &str, limit: i64) -> Result<Vec<TaskRecord>, QueueError> {
        let rows = sqlx::query(&format!(
            "SELECT {COLS} FROM tasks WHERE owner_id=$1 ORDER BY created_at DESC LIMIT $2"
        ))
        .bind(owner)
        .bind(limit.clamp(1, 100))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(decode).collect())
    }
    pub async fn queue(&self, limit: i64) -> Result<Vec<TaskRecord>, QueueError> {
        let rows=sqlx::query(&format!("SELECT {COLS} FROM tasks WHERE status='queued' ORDER BY priority DESC,scheduled_at,created_at LIMIT $1")).bind(limit.clamp(1,100)).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(decode).collect())
    }
}
