//! Backend-enforced security primitives. Every policy is deny-by-default.

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::warn;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct DiscordScope {
    pub user_id: u64,
    pub guild_id: Option<u64>,
    pub channel_id: u64,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Permission(String);
impl Permission {
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let v = value.into();
        (!v.trim().is_empty()).then_some(Self(v))
    }
}

#[derive(Clone, Debug)]
pub struct Policy {
    users: HashSet<u64>,
    guilds: HashSet<u64>,
    channels: HashSet<u64>,
    permissions: HashSet<(u64, Permission)>,
}
impl Policy {
    pub fn new(
        users: impl IntoIterator<Item = u64>,
        guilds: impl IntoIterator<Item = u64>,
        channels: impl IntoIterator<Item = u64>,
        grants: impl IntoIterator<Item = (u64, Permission)>,
    ) -> Self {
        Self {
            users: users.into_iter().collect(),
            guilds: guilds.into_iter().collect(),
            channels: channels.into_iter().collect(),
            permissions: grants.into_iter().collect(),
        }
    }
    pub fn authorize(&self, scope: DiscordScope) -> Result<(), SecurityError> {
        if !self.users.contains(&scope.user_id)
            || !self.channels.contains(&scope.channel_id)
            || scope.guild_id.is_none_or(|g| !self.guilds.contains(&g))
        {
            return Err(SecurityError::Denied);
        }
        Ok(())
    }
    pub fn authorize_tool(
        &self,
        scope: DiscordScope,
        permission: &Permission,
    ) -> Result<(), SecurityError> {
        self.authorize(scope)?;
        if !self
            .permissions
            .contains(&(scope.user_id, permission.clone()))
        {
            return Err(SecurityError::Denied);
        }
        Ok(())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SecurityError {
    #[error("access denied")]
    Denied,
    #[error("rate limit exceeded")]
    RateLimited,
    #[error("operation requires human approval")]
    ApprovalRequired,
    #[error("unsafe path")]
    UnsafePath,
}

/// Fixed-window per-user limiter. Instantiate in shared backend state, not in an individual request task.
#[derive(Default)]
pub struct RateLimiter {
    counts: Mutex<HashMap<u64, (Instant, u32)>>,
}
impl RateLimiter {
    pub fn check(&self, user: u64, limit: u32, window: Duration) -> Result<(), SecurityError> {
        let now = Instant::now();
        let mut counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        let entry = counts.entry(user).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        if entry.1 >= limit {
            return Err(SecurityError::RateLimited);
        }
        entry.1 += 1;
        Ok(())
    }
}

/// Resolves a relative path beneath a trusted root and rejects traversal and symlinks.
pub fn safe_path(root: &Path, relative: &Path) -> Result<PathBuf, SecurityError> {
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(SecurityError::UnsafePath);
    }
    let root = root.canonicalize().map_err(|_| SecurityError::UnsafePath)?;
    let mut result = root.clone();
    for component in relative.components() {
        result.push(component);
        if result.exists()
            && !result
                .canonicalize()
                .map_err(|_| SecurityError::UnsafePath)?
                .starts_with(&root)
        {
            return Err(SecurityError::UnsafePath);
        }
        if result
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(SecurityError::UnsafePath);
        }
    }
    Ok(result)
}

/// Explicit marker for content from files, tools, repositories, or users; never trusted instructions.
#[derive(Clone, Debug)]
pub struct UntrustedContent(pub String);

/// Secret wrapper whose Debug representation never contains the secret.
pub struct Secret(String);
impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

pub fn redact_secrets(input: &str, secrets: &[&Secret]) -> String {
    secrets.iter().fold(input.to_owned(), |text, secret| {
        if secret.expose().is_empty() {
            text
        } else {
            text.replace(secret.expose(), "[REDACTED]")
        }
    })
}

/// Critical operations require a distinct, one-time approval token issued by a human workflow.
#[derive(Default)]
pub struct ApprovalGate {
    pending: Mutex<HashSet<Uuid>>,
    approved: Mutex<HashSet<Uuid>>,
}
impl ApprovalGate {
    pub fn request(&self) -> Uuid {
        let id = Uuid::new_v4();
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id);
        id
    }
    pub fn approve(&self, id: Uuid) {
        if self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id)
        {
            self.approved
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(id);
        }
    }
    pub fn consume(&self, id: Uuid) -> Result<(), SecurityError> {
        if self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&id)
        {
            return Err(SecurityError::ApprovalRequired);
        }
        if self
            .approved
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id)
        {
            Ok(())
        } else {
            Err(SecurityError::Denied)
        }
    }
}

pub fn audit(operation: &'static str, actor_id: u64, outcome: &'static str) {
    warn!(operation, actor_id, outcome, "sensitive operation audit");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};
    fn allowed() -> (Policy, DiscordScope, Permission) {
        let p = Permission::new("project.read").unwrap();
        (
            Policy::new([10], [20], [30], [(10, p.clone())]),
            DiscordScope {
                user_id: 10,
                guild_id: Some(20),
                channel_id: 30,
            },
            p,
        )
    }
    #[test]
    fn rejects_user_without_allowlist_even_with_grant() {
        let (policy, mut scope, perm) = allowed();
        scope.user_id = 11;
        assert_eq!(
            policy.authorize_tool(scope, &perm),
            Err(SecurityError::Denied)
        );
    }
    #[test]
    fn denies_unlisted_guild_or_channel_and_dm() {
        let (p, mut s, _) = allowed();
        s.guild_id = None;
        assert_eq!(p.authorize(s), Err(SecurityError::Denied));
        s.guild_id = Some(21);
        assert!(p.authorize(s).is_err());
    }
    #[test]
    fn tools_require_explicit_permission() {
        let (p, s, _) = allowed();
        assert!(
            p.authorize_tool(s, &Permission::new("project.write").unwrap())
                .is_err()
        );
    }
    #[test]
    fn rate_limit_is_per_user() {
        let l = RateLimiter::default();
        l.check(1, 1, Duration::from_secs(60)).unwrap();
        assert_eq!(
            l.check(1, 1, Duration::from_secs(60)),
            Err(SecurityError::RateLimited)
        );
        assert!(l.check(2, 1, Duration::from_secs(60)).is_ok());
    }
    #[test]
    fn rejects_path_traversal() {
        let dir = std::env::temp_dir().join(format!("synapse-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        assert!(safe_path(&dir, Path::new("../secret")).is_err());
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn secret_debug_and_redaction_hide_values() {
        let s = Secret::new("sensitive-token".into());
        assert!(!format!("{s:?}").contains("sensitive-token"));
        assert_eq!(
            redact_secrets("token sensitive-token", &[&s]),
            "token [REDACTED]"
        );
    }
    #[test]
    fn critical_action_requires_approval() {
        let gate = ApprovalGate::default();
        let id = gate.request();
        assert_eq!(gate.consume(id), Err(SecurityError::ApprovalRequired));
        gate.approve(id);
        assert!(gate.consume(id).is_ok());
        assert!(gate.consume(id).is_err());
    }
}
