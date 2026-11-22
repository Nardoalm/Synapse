//! PostgreSQL persistence and selective conversation context.
pub mod task_queue;
use sqlx::{PgPool, postgres::PgPoolOptions};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database operation failed: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
}
pub async fn connect(url: &str, max: u32) -> Result<PgPool, StorageError> {
    Ok(PgPoolOptions::new()
        .max_connections(max)
        .connect(url)
        .await?)
}
pub async fn migrate(pool: &PgPool) -> Result<(), StorageError> {
    sqlx::migrate!().run(pool).await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ContextBudget {
    pub max_messages: usize,
    pub max_chars: usize,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedContext {
    pub messages: Vec<(String, String)>,
    pub memories: Vec<String>,
    pub summary: Option<String>,
}
/// Async semantic search seam; implementation may later use pgvector without changing selection policy.
#[async_trait::async_trait]
pub trait SemanticMemorySearch: Send + Sync {
    async fn search(
        &self,
        owner: &str,
        project: Option<Uuid>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>, StorageError>;
}
pub struct ContextManager {
    pool: PgPool,
    budget: ContextBudget,
    semantic: Option<std::sync::Arc<dyn SemanticMemorySearch>>,
}
impl ContextManager {
    pub fn new(pool: PgPool, budget: ContextBudget) -> Self {
        Self {
            pool,
            budget,
            semantic: None,
        }
    }
    pub fn with_semantic_search(
        mut self,
        search: std::sync::Arc<dyn SemanticMemorySearch>,
    ) -> Self {
        self.semantic = Some(search);
        self
    }
    pub async fn create_session(
        &self,
        owner: &str,
        project: Option<Uuid>,
    ) -> Result<Uuid, StorageError> {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO sessions(id,owner_id,project_id) VALUES($1,$2,$3)")
            .bind(id)
            .bind(owner)
            .bind(project)
            .execute(&self.pool)
            .await?;
        Ok(id)
    }
    pub async fn append_message(
        &self,
        owner: &str,
        session: Uuid,
        role: &str,
        content: &str,
        prompt: u64,
        completion: u64,
    ) -> Result<(), StorageError> {
        sqlx::query("INSERT INTO messages(session_id,role,content,prompt_tokens,completion_tokens) SELECT id,$3,$4,$5,$6 FROM sessions WHERE id=$1 AND owner_id=$2").bind(session).bind(owner).bind(role).bind(content).bind(prompt as i64).bind(completion as i64).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn remember(
        &self,
        owner: &str,
        project: Option<Uuid>,
        category: &str,
        content: &str,
    ) -> Result<Uuid, StorageError> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO memories(id,owner_id,project_id,category,content) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(id)
        .bind(owner)
        .bind(project)
        .bind(category)
        .bind(content)
        .execute(&self.pool)
        .await?;
        Ok(id)
    }
    pub async fn delete_memory(&self, owner: &str, id: Uuid) -> Result<(), StorageError> {
        sqlx::query("DELETE FROM memories WHERE id=$1 AND owner_id=$2")
            .bind(id)
            .bind(owner)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn context(
        &self,
        owner: &str,
        session: Uuid,
        query: &str,
    ) -> Result<SelectedContext, StorageError> {
        let scope: Option<(Option<Uuid>, String)> =
            sqlx::query_as("SELECT project_id,summary FROM sessions WHERE id=$1 AND owner_id=$2")
                .bind(session)
                .bind(owner)
                .fetch_optional(&self.pool)
                .await?;
        let Some((project, summary)) = scope else {
            return Ok(SelectedContext::default());
        };
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT role,content FROM messages WHERE session_id=$1 ORDER BY id DESC LIMIT $2",
        )
        .bind(session)
        .bind(self.budget.max_messages as i64)
        .fetch_all(&self.pool)
        .await?;
        let messages = select_recent(rows, self.budget.max_chars);
        let mut memories:Vec<String>=sqlx::query_scalar("SELECT content FROM memories WHERE owner_id=$1 AND ((category='long_term' AND project_id IS NULL) OR (category='project' AND project_id=$2)) ORDER BY created_at DESC LIMIT 20").bind(owner).bind(project).fetch_all(&self.pool).await?;
        if let Some(search) = &self.semantic {
            memories.extend(search.search(owner, project, query, 10).await?);
        }
        Ok(SelectedContext {
            messages,
            memories,
            summary: (!summary.is_empty()).then_some(summary),
        })
    }
    pub async fn compact(
        &self,
        owner: &str,
        session: Uuid,
        summary: &str,
        through: i64,
    ) -> Result<(), StorageError> {
        sqlx::query("UPDATE sessions SET summary=$3,compacted_through=$4,updated_at=now() WHERE id=$1 AND owner_id=$2").bind(session).bind(owner).bind(summary).bind(through).execute(&self.pool).await?;
        Ok(())
    }
}
fn select_recent(rows: Vec<(String, String)>, budget: usize) -> Vec<(String, String)> {
    let mut used = 0;
    let mut out = Vec::new();
    for (role, text) in rows.into_iter().rev() {
        let size = text.chars().count();
        if used + size > budget {
            break;
        }
        used += size;
        out.push((role, text));
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_budget_selects_recent_only() {
        let rows = vec![
            ("user".into(), "one".into()),
            ("assistant".into(), "two".into()),
            ("user".into(), "three".into()),
        ];
        assert_eq!(
            select_recent(rows, 8),
            vec![
                ("assistant".into(), "two".into()),
                ("user".into(), "three".into())
            ]
        );
    }
    #[test]
    fn zero_budget_returns_no_history() {
        assert!(select_recent(vec![("user".into(), "secret".into())], 0).is_empty());
    }
}
