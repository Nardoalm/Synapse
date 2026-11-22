//! Authorized Git workspace operations and GitHub API boundary.
use git2::{BranchType, DiffOptions, Repository, Signature};
use octocrab::Octocrab;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("repository operation failed")]
    Git(#[from] git2::Error),
    #[error("repository is not authorized")]
    Unauthorized,
    #[error("protected branch operation denied")]
    ProtectedBranch,
    #[error("approval required")]
    Approval,
    #[error("Git identity must be explicitly validated")]
    Identity,
    #[error("operation failed")]
    Operation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizedRepository {
    pub owner: String,
    pub name: String,
    pub local_path: PathBuf,
    pub default_branch: String,
    pub protected_branches: HashSet<String>,
}
#[derive(Clone, Debug)]
pub struct GitIdentity {
    pub name: String,
    pub email: String,
    pub explicitly_validated: bool,
}
#[derive(Clone, Debug)]
pub struct ChangeReview {
    pub diff: String,
    pub identity: GitIdentity,
    pub approval_id: Uuid,
}
#[derive(Clone, Debug)]
pub struct CommitResult {
    pub oid: String,
    pub diff: String,
}
#[derive(Default)]
pub struct ApprovalStore {
    pending: Mutex<HashSet<Uuid>>,
    approved: Mutex<HashSet<Uuid>>,
}
impl ApprovalStore {
    pub fn request(&self) -> Uuid {
        let x = Uuid::new_v4();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(x);
        x
    }
    pub fn approve(&self, x: Uuid) {
        if self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&x)
        {
            self.approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(x);
        }
    }
    pub fn consume(&self, x: Uuid) -> Result<(), GitError> {
        if self
            .approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&x)
        {
            Ok(())
        } else {
            Err(GitError::Approval)
        }
    }
}
pub struct GitService {
    repositories: Mutex<Vec<AuthorizedRepository>>,
    approvals: Arc<ApprovalStore>,
    identity: Mutex<Option<GitIdentity>>,
}
impl GitService {
    pub fn new() -> Self {
        Self {
            repositories: Mutex::new(Vec::new()),
            approvals: Arc::new(ApprovalStore::default()),
            identity: Mutex::new(None),
        }
    }
    pub fn set_identity(
        &self,
        name: String,
        email: String,
        explicitly_validated: bool,
    ) -> Result<(), GitError> {
        if !explicitly_validated || name.trim().is_empty() || email.trim().is_empty() {
            return Err(GitError::Identity);
        }
        *self.identity.lock().unwrap_or_else(|e| e.into_inner()) = Some(GitIdentity {
            name,
            email,
            explicitly_validated,
        });
        Ok(())
    }
    pub fn register(&self, r: AuthorizedRepository) {
        self.repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(r)
    }
    fn repository(&self, owner: &str, name: &str) -> Result<AuthorizedRepository, GitError> {
        self.repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|r| r.owner == owner && r.name == name)
            .cloned()
            .ok_or(GitError::Unauthorized)
    }
    pub fn projects(&self) -> Vec<AuthorizedRepository> {
        self.repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn clone_authorized(
        &self,
        owner: &str,
        name: &str,
        path: &Path,
        url: &str,
    ) -> Result<PathBuf, GitError> {
        self.repository(owner, name)?;
        if path.exists() {
            return Err(GitError::Operation);
        }
        let repo = Repository::clone(url, path)?;
        drop(repo);
        Ok(path.to_path_buf())
    }
    pub fn branches(&self, owner: &str, name: &str) -> Result<Vec<String>, GitError> {
        let r = self.repository(owner, name)?;
        let repo = Repository::open(r.local_path)?;
        Ok(repo
            .branches(Some(BranchType::Local))?
            .filter_map(Result::ok)
            .filter_map(|(b, _)| b.name().ok().flatten().map(str::to_owned))
            .collect())
    }
    pub fn create_task_branch(
        &self,
        owner: &str,
        name: &str,
        task: Uuid,
    ) -> Result<String, GitError> {
        let r = self.repository(owner, name)?;
        let repo = Repository::open(r.local_path)?;
        let head = repo.head()?.peel_to_commit()?;
        let branch = format!("synapse/task-{}", task.simple());
        repo.branch(&branch, &head, false)?;
        Ok(branch)
    }
    pub fn select_branch(&self, owner: &str, name: &str, branch: &str) -> Result<(), GitError> {
        let r = self.repository(owner, name)?;
        if r.protected_branches.contains(branch) || branch == r.default_branch {
            return Err(GitError::ProtectedBranch);
        }
        let repo = Repository::open(r.local_path)?;
        let reference = format!("refs/heads/{branch}");
        let obj = repo.revparse_single(&reference)?;
        repo.checkout_tree(&obj, None)?;
        repo.set_head(&reference)?;
        Ok(())
    }
    pub fn diff(&self, owner: &str, name: &str) -> Result<String, GitError> {
        let r = self.repository(owner, name)?;
        let repo = Repository::open(r.local_path)?;
        let mut opts = DiffOptions::new();
        let diff = repo.diff_tree_to_workdir_with_index(None, Some(&mut opts))?;
        let mut out = String::new();
        diff.print(git2::DiffFormat::Patch, |_, _, line| {
            out.push_str(std::str::from_utf8(line.content()).unwrap_or("[non-utf8 diff]"));
            true
        })?;
        Ok(out)
    }
    pub fn history(&self, owner: &str, name: &str, limit: usize) -> Result<Vec<String>, GitError> {
        let r = self.repository(owner, name)?;
        let repo = Repository::open(r.local_path)?;
        let mut rev = repo.revwalk()?;
        rev.push_head()?;
        Ok(rev
            .take(limit)
            .filter_map(Result::ok)
            .filter_map(|o| repo.find_commit(o).ok())
            .map(|c| {
                format!(
                    "{} {}",
                    c.id(),
                    c.summary().ok().flatten().unwrap_or_default()
                )
            })
            .collect())
    }
    pub fn prepare_commit(
        &self,
        owner: &str,
        name: &str,
        message: &str,
    ) -> Result<ChangeReview, GitError> {
        let _r = self.repository(owner, name)?;
        let identity = self
            .identity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|i| i.explicitly_validated)
            .ok_or(GitError::Identity)?;
        let diff = self.diff(owner, name)?;
        if diff.is_empty() {
            return Err(GitError::Operation);
        }
        let _ = message;
        Ok(ChangeReview {
            diff,
            identity,
            approval_id: self.approvals.request(),
        })
    }
    pub fn commit_approved(
        &self,
        owner: &str,
        name: &str,
        message: &str,
        review: ChangeReview,
    ) -> Result<CommitResult, GitError> {
        let r = self.repository(owner, name)?;
        if r.protected_branches.contains(
            Repository::open(&r.local_path)?
                .head()?
                .shorthand()
                .unwrap_or_default(),
        ) || Repository::open(&r.local_path)?.head()?.shorthand().ok()
            == Some(r.default_branch.as_str())
        {
            return Err(GitError::ProtectedBranch);
        }
        let current = self.diff(owner, name)?;
        if current != review.diff {
            return Err(GitError::Operation);
        }
        if !review.identity.explicitly_validated {
            return Err(GitError::Identity);
        }
        self.approvals.consume(review.approval_id)?;
        let repo = Repository::open(&r.local_path)?;
        let sig = Signature::now(&review.identity.name, &review.identity.email)?;
        let mut index = repo.index()?;
        index.add_all(["*"], git2::IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = repo.find_tree(tree_id)?;
        let parent = repo.head()?.peel_to_commit()?;
        let oid = repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])?;
        Ok(CommitResult {
            oid: oid.to_string(),
            diff: current,
        })
    }
    pub fn approval_store(&self) -> Arc<ApprovalStore> {
        self.approvals.clone()
    }
}
impl Default for GitService {
    fn default() -> Self {
        Self::new()
    }
}

/// GitHub App tokens should be minted by an external short-lived credential broker and passed here.
pub struct GitHubClient {
    client: Octocrab,
}
impl GitHubClient {
    pub fn with_temporary_token(token: &str) -> Result<Self, GitError> {
        let client = Octocrab::builder()
            .personal_token(token.to_owned())
            .build()
            .map_err(|_| GitError::Operation)?;
        Ok(Self { client })
    }
    pub async fn issues(&self, owner: &str, repo: &str) -> Result<Vec<String>, GitError> {
        let page = self
            .client
            .issues(owner, repo)
            .list()
            .send()
            .await
            .map_err(|_| GitError::Operation)?;
        Ok(page
            .items
            .into_iter()
            .map(|i| format!("#{} {}", i.number, i.title))
            .collect())
    }
    pub async fn create_pull_request(
        &self,
        owner: &str,
        repo: &str,
        title: &str,
        head: &str,
        base: &str,
    ) -> Result<String, GitError> {
        let pr = self
            .client
            .pulls(owner, repo)
            .create(title, head, base)
            .send()
            .await
            .map_err(|_| GitError::Operation)?;
        pr.html_url
            .map(|url| url.to_string())
            .ok_or(GitError::Operation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn rejects_unregistered_repo() {
        let s = GitService::new();
        assert!(matches!(s.branches("a", "b"), Err(GitError::Unauthorized)));
    }
    #[test]
    fn identity_requires_explicit_validation() {
        let s = GitService::new();
        assert!(matches!(
            s.set_identity("n".into(), "e@x".into(), false),
            Err(GitError::Identity)
        ));
    }
    #[test]
    fn approval_is_required_once() {
        let a = ApprovalStore::default();
        let id = a.request();
        assert!(a.consume(id).is_err());
        a.approve(id);
        assert!(a.consume(id).is_ok());
        assert!(a.consume(id).is_err());
    }
    #[test]
    fn branch_operations_use_task_namespace() {
        let dir = tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = Signature::now("test", "test@example.com").unwrap();
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
        let service = GitService::new();
        service.register(AuthorizedRepository {
            owner: "o".into(),
            name: "r".into(),
            local_path: dir.path().into(),
            default_branch: "master".into(),
            protected_branches: HashSet::from(["master".into()]),
        });
        let b = service
            .create_task_branch("o", "r", Uuid::new_v4())
            .unwrap();
        assert!(b.starts_with("synapse/task-"));
        assert!(service.select_branch("o", "r", "master").is_err());
    }
}
