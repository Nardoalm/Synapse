//! Docker-backed execution boundary. The host Docker socket is used only by this backend;
//! it is never mounted in a task container.
use bollard::{
    Docker,
    container::{
        Config, CreateContainerOptions, LogsOptions, RemoveContainerOptions, StartContainerOptions,
        WaitContainerOptions,
    },
    models::HostConfig,
};
use futures_util::StreamExt;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("workspace is invalid")]
    Workspace,
    #[error("sandbox operation failed")]
    Docker,
    #[error("command timed out")]
    Timeout,
}
#[derive(Clone, Debug)]
pub struct Limits {
    pub memory_bytes: i64,
    pub nano_cpus: i64,
    pub pids: i64,
    pub timeout: Duration,
}
pub struct DockerSandbox {
    docker: Docker,
    image: String,
    limits: Limits,
    temp_root: PathBuf,
}
impl DockerSandbox {
    pub fn new(image: String, limits: Limits, temp_root: PathBuf) -> Result<Self, SandboxError> {
        let docker = Docker::connect_with_local_defaults().map_err(|_| SandboxError::Docker)?;
        Ok(Self {
            docker,
            image,
            limits,
            temp_root,
        })
    }
    pub async fn run(
        &self,
        workspace: &Path,
        command: &str,
        args: &[String],
    ) -> Result<String, SandboxError> {
        let workspace = workspace
            .canonicalize()
            .map_err(|_| SandboxError::Workspace)?;
        if !workspace.is_dir() {
            return Err(SandboxError::Workspace);
        }
        tokio::fs::create_dir_all(&self.temp_root)
            .await
            .map_err(|_| SandboxError::Workspace)?;
        let task = self.temp_root.join(Uuid::new_v4().to_string());
        tokio::fs::create_dir(&task)
            .await
            .map_err(|_| SandboxError::Workspace)?;
        let result = self.run_inner(&workspace, &task, command, args).await;
        let _ = tokio::fs::remove_dir_all(&task).await;
        result
    }
    async fn run_inner(
        &self,
        workspace: &Path,
        task: &Path,
        command: &str,
        args: &[String],
    ) -> Result<String, SandboxError> {
        let name = format!("synapse-task-{}", Uuid::new_v4());
        let mut tmpfs = HashMap::new();
        tmpfs.insert("/tmp".to_string(), "rw,noexec,nosuid,size=64m".to_string());
        let host = HostConfig {
            memory: Some(self.limits.memory_bytes),
            nano_cpus: Some(self.limits.nano_cpus),
            pids_limit: Some(self.limits.pids),
            network_mode: Some("none".into()),
            readonly_rootfs: Some(true),
            tmpfs: Some(tmpfs),
            binds: Some(vec![
                format!("{}:/workspace:rw", workspace.display()),
                format!("{}:/task:rw", task.display()),
            ]),
            ..Default::default()
        };
        let config = Config {
            image: Some(self.image.clone()),
            user: Some("10000:10000".into()),
            working_dir: Some("/workspace".into()),
            cmd: Some(
                std::iter::once(command.to_string())
                    .chain(args.iter().cloned())
                    .collect(),
            ),
            host_config: Some(host),
            ..Default::default()
        };
        let id = self
            .docker
            .create_container(
                Some(CreateContainerOptions {
                    name,
                    platform: None,
                }),
                config,
            )
            .await
            .map_err(|_| SandboxError::Docker)?
            .id;
        let run = async {
            self.docker
                .start_container::<String>(&id, None::<StartContainerOptions<String>>)
                .await
                .map_err(|_| SandboxError::Docker)?;
            let mut wait = self.docker.wait_container(
                &id,
                Some(WaitContainerOptions {
                    condition: "not-running",
                }),
            );
            let _ = wait.next().await;
            let mut logs = self.docker.logs::<String>(
                &id,
                Some(LogsOptions {
                    stdout: true,
                    stderr: true,
                    follow: false,
                    ..Default::default()
                }),
            );
            let mut out = String::new();
            while let Some(item) = logs.next().await {
                out.push_str(&item.map_err(|_| SandboxError::Docker)?.to_string());
            }
            Ok::<_, SandboxError>(out)
        };
        let result = tokio::time::timeout(self.limits.timeout, run)
            .await
            .map_err(|_| SandboxError::Timeout)?;
        let _ = self
            .docker
            .remove_container(
                &id,
                Some(RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            )
            .await;
        result
    }
}
