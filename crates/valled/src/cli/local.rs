//! Explicit local development adapter: one world, one credential-free service,
//! one replica. Reuses Valang and the production planner; no durable inbox or
//! work transport is claimed by this process-only acceptance slice.
use crate::{deploy::planner, proto::deploy::DeploymentConfig};
use anyhow::Context;
use clap::Subcommand;
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::Command,
};
use valang::{CompileOptions, LanguageProfile};
use valle_core::local_service::{LocalServiceArtifact, LocalServiceLaunch, LocalServiceStatus};

#[derive(Debug, Subcommand)]
pub enum LocalCommand {
    /// Compile a world and launch its content-pinned local service via Vworker.
    Deploy {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        artifact: PathBuf,
        #[arg(long)]
        worker: PathBuf,
        /// Private local state directory; keep the path short for Unix sockets.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Inspect the live supervisor, or its terminal outcome.
    Status {
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Drain and reap the service through its supervisor (idempotent).
    Stop {
        #[arg(long)]
        state_dir: PathBuf,
    },
}

pub async fn run(command: LocalCommand) -> anyhow::Result<()> {
    anyhow::ensure!(
        cfg!(target_os = "linux"),
        "local process deployments currently require Linux"
    );
    match command {
        LocalCommand::Deploy {
            file,
            artifact,
            worker,
            state_dir,
        } => {
            let (_lock, root) = lock(&state_dir)?;
            if root.join("current.json").exists() {
                let old = load(&root)?;
                if request(&old.socket, "status").await.is_ok() {
                    anyhow::bail!(
                        "a local deployment is still supervised; stop it before deploying again"
                    );
                }
                // The recorded final result is written only after the child is reaped.
                anyhow::ensure!(
                    terminal(&old).is_ok(),
                    "previous supervisor disappeared without a terminal result; inspect its log before recovery"
                );
            }
            let source = fs::read_to_string(file)?;
            let artifact: LocalServiceArtifact = serde_json::from_slice(&fs::read(artifact)?)?;
            artifact.validate()?;
            let executable = fs::read(&artifact.executable)?;
            artifact.verify(&executable)?;
            let manifest =
                valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
            let config = DeploymentConfig {
                worker_image: "local/vworker".into(),
                plan_bucket: "local-plans".into(),
                minio_endpoint: "http://unused".into(),
                minio_region: "unused".into(),
                minio_access_key: "unused".into(),
                minio_secret_key: "unused".into(),
                minio_allow_http: true,
            };
            let deployments = planner::compile(&manifest.manifest_digest, &manifest, &config)?;
            anyhow::ensure!(
                deployments.len() == 1 && deployments[0].runners.len() == 1,
                "local deployment requires exactly one world and one service runner"
            );
            let deployment = &deployments[0];
            let runner = &deployment.runners[0];
            anyhow::ensure!(
                runner.service.is_some() && runner.replicas == Default::default(),
                "local deployment requires service lane and a fixed replica policy of one"
            );
            anyhow::ensure!(
                runner.plan.routes.is_empty(),
                "local process mode does not dispatch work routes"
            );
            let binding = &runner.plan.bindings[0];
            anyhow::ensure!(
                binding.component_id == artifact.service_id
                    && binding.version.as_ref() == Some(&artifact.version),
                "local artifact does not match the pinned service id and version"
            );
            anyhow::ensure!(
                binding.accepts == artifact.accepts && binding.emits == artifact.emits,
                "local artifact contracts do not match the system"
            );
            let system = manifest
                .systems
                .iter()
                .find(|s| s.id == runner.plan.tram_id)
                .context("missing source system")?;
            let configuration = planner::native_service_configuration(
                deployment.deployment_id,
                system,
                artifact.http.port,
            )?;
            let worker =
                fs::canonicalize(worker).context("local Vworker executable is unavailable")?;
            let revision = root.join(deployment.deployment_id.to_string());
            fs::create_dir(&revision)?;
            let resources = revision.join("resources");
            fs::create_dir(&resources)?;
            let configuration_path = revision.join("service.json");
            write_new(
                &configuration_path,
                &serde_json::to_vec_pretty(&configuration)?,
                0o600,
            )?;
            write_new(
                &revision.join("manifest.json"),
                &serde_json::to_vec_pretty(&manifest)?,
                0o600,
            )?;
            write_new(
                &revision.join("deployment.json"),
                &serde_json::to_vec_pretty(deployment)?,
                0o600,
            )?;
            let binary = revision.join("service");
            write_new(&binary, &executable, 0o700)?;
            let mut pinned_artifact = artifact;
            pinned_artifact.executable = binary;
            let launch = LocalServiceLaunch {
                deployment_id: deployment.deployment_id,
                service_id: runner.plan.tram_id.clone(),
                artifact: pinned_artifact,
                configuration: configuration_path,
                resources,
                socket: revision.join("control.sock"),
            };
            anyhow::ensure!(
                launch.socket.as_os_str().len() < 104,
                "state path is too long for a Unix socket; use a short path under /tmp"
            );
            let launch_path = revision.join("launch.json");
            write_new(&launch_path, &serde_json::to_vec_pretty(&launch)?, 0o600)?;
            let log = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(revision.join("supervisor.log"))?;
            let supervisor = Command::new(worker)
                .arg("supervise-native")
                .arg("--launch")
                .arg(&launch_path)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()?;
            let supervisor_pid = supervisor.id().context("supervisor has no process id")?;
            let mut supervisor = StartupGuard {
                child: supervisor,
                armed: true,
            };
            // Persist the pointer before waiting, so even an interrupted launch can
            // be inspected or stopped through the same control interface.
            let current_tmp = root.join("current.tmp");
            fs::write(&current_tmp, serde_json::to_vec_pretty(&launch)?)?;
            fs::rename(current_tmp, root.join("current.json"))?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(exit) = supervisor.child.try_wait()? {
                    if terminal(&launch).is_err() {
                        let failed = LocalServiceStatus {
                            deployment_id: launch.deployment_id,
                            service_id: launch.service_id.clone(),
                            supervisor_pid,
                            child_pid: None,
                            state: "failed".into(),
                            ready: false,
                            reason: Some(format!("supervisor startup failed: {exit}")),
                        };
                        fs::write(
                            revision.join("status.json"),
                            serde_json::to_vec_pretty(&failed)?,
                        )?;
                    }
                    anyhow::bail!(
                        "local supervisor exited ({exit}); inspect {}",
                        revision.join("supervisor.log").display()
                    );
                }
                if let Ok(status) = request(&launch.socket, "status").await {
                    if status.ready && status.state == "running" {
                        supervisor.armed = false;
                        println!("{}", serde_json::to_string_pretty(&status)?);
                        return Ok(());
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = request(&launch.socket, "stop").await;
                    let _ = tokio::time::timeout(Duration::from_secs(35), supervisor.child.wait())
                        .await;
                    anyhow::bail!(
                        "local deployment did not become ready; inspect {}",
                        revision.join("supervisor.log").display()
                    );
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        LocalCommand::Status { state_dir } => {
            let root = fs::canonicalize(state_dir)?;
            let launch = load(&root)?;
            let status = match request(&launch.socket, "status").await {
                Ok(status) => status,
                Err(_) => terminal(&launch).context("supervisor unavailable with no terminal outcome; deployment is failed or interrupted")?,
            };
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(())
        }
        LocalCommand::Stop { state_dir } => {
            let (_lock, root) = lock(&state_dir)?;
            let launch = load(&root)?;
            if request(&launch.socket, "stop").await.is_err() {
                let status = terminal(&launch)
                    .context("supervisor unavailable; refusing to signal a persisted PID")?;
                println!("{}", serde_json::to_string_pretty(&status)?);
                return Ok(());
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(36);
            loop {
                if let Ok(status) = terminal(&launch) {
                    println!("{}", serde_json::to_string_pretty(&status)?);
                    anyhow::ensure!(
                        status.state == "stopped",
                        "local service shutdown failed: {:?}",
                        status.reason
                    );
                    return Ok(());
                }
                anyhow::ensure!(
                    tokio::time::Instant::now() < deadline,
                    "local service did not stop before the shutdown deadline"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}
fn lock(path: &Path) -> anyhow::Result<(File, PathBuf)> {
    fs::create_dir_all(path)?;
    let root = fs::canonicalize(path)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(root.join("control.lock"))?;
    file.try_lock()
        .context("another local control command is running")?;
    Ok((file, root))
}
fn write_new(path: &Path, bytes: &[u8], mode: u32) -> anyhow::Result<()> {
    use std::io::Write;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(())
}
fn load(root: &Path) -> anyhow::Result<LocalServiceLaunch> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("current.json"),
    )?)?)
}
fn terminal(launch: &LocalServiceLaunch) -> anyhow::Result<LocalServiceStatus> {
    let status: LocalServiceStatus = serde_json::from_slice(&fs::read(
        launch.configuration.with_file_name("status.json"),
    )?)?;
    anyhow::ensure!(
        status.deployment_id == launch.deployment_id
            && !status.ready
            && matches!(status.state.as_str(), "stopped" | "failed"),
        "invalid terminal outcome"
    );
    Ok(status)
}
async fn request(socket: &Path, action: &str) -> anyhow::Result<LocalServiceStatus> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut stream = UnixStream::connect(socket).await?;
        stream.write_all(format!("{action}\n").as_bytes()).await?;
        let mut body = String::new();
        BufReader::new(stream).read_line(&mut body).await?;
        Ok(serde_json::from_str(&body)?)
    })
    .await?
}

// Drop cancels an incomplete startup. A successful deployment explicitly
// disarms the guard so the independently controlled supervisor stays alive.
struct StartupGuard {
    child: tokio::process::Child,
    armed: bool,
}
impl Drop for StartupGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.child.start_kill();
        }
    }
}
