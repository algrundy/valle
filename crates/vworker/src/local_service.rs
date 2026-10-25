//! Development process supervisor. Control uses a private Unix socket, never
//! a persisted PID: stale state cannot signal an unrelated process.
use anyhow::Context;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
    process::{Child, Command},
};
use valle_core::local_service::{LocalServiceLaunch, LocalServiceStatus};

pub async fn run(path: &Path) -> anyhow::Result<()> {
    let launch: LocalServiceLaunch = serde_json::from_slice(&tokio::fs::read(path).await?)?;
    launch
        .artifact
        .verify(&tokio::fs::read(&launch.artifact.executable).await?)?;
    let config: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&launch.configuration).await?)?;
    anyhow::ensure!(
        config["deployment_id"] == launch.deployment_id.to_string()
            && config["service_id"] == launch.service_id,
        "local configuration identity mismatch"
    );
    anyhow::ensure!(
        config["runtime"]["listen_address"] == format!("127.0.0.1:{}", launch.artifact.http.port),
        "local listener does not match artifact"
    );
    // Refuse an occupied port before a health response can be mistaken for ours.
    let reservation =
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, launch.artifact.http.port))?;
    let listener = UnixListener::bind(&launch.socket)?;
    let mut command = Command::new(&launch.artifact.executable);
    command
        .args(&launch.artifact.arguments)
        .arg("--config")
        .arg(&launch.configuration)
        .arg("--resources")
        .arg(&launch.resources)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    // Linux also kills the child if the supervisor is killed abruptly. Register
    // before exec, and close the parent-death race before running service code.
    #[cfg(target_os = "linux")]
    unsafe {
        let parent = libc::getpid();
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("supervisor exited"));
            }
            Ok(())
        });
    }
    drop(reservation);
    let mut child = command
        .spawn()
        .context("could not launch local Sact service")?;
    let mut status = LocalServiceStatus {
        deployment_id: launch.deployment_id,
        service_id: launch.service_id.clone(),
        supervisor_pid: std::process::id(),
        child_pid: child.id(),
        state: "starting".into(),
        ready: false,
        reason: None,
    };
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()?;
    let started = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let outcome: anyhow::Result<()> = async {
        loop {
            tokio::select! {
                _ = terminate.recv() => break,
                _ = tokio::signal::ctrl_c() => break,
                connection = listener.accept() => {
                    let (mut stream, _) = connection?;
                    let mut line = String::new();
                    // Bound both the time and size of a local control request.
                    let read = tokio::time::timeout(Duration::from_secs(1),
                        BufReader::new(&mut stream).take(128).read_line(&mut line)).await;
                    if !matches!(read, Ok(Ok(_))) { continue; }
                    let stopping = line.trim() == "stop";
                    if stopping { status.state = "stopping".into(); status.ready = false; }
                    let mut bytes = serde_json::to_vec(&status)?; bytes.push(b'\n');
                    let _ = stream.write_all(&bytes).await;
                    if stopping { break; }
                }
                _ = tick.tick() => {
                    if let Some(exit) = child.try_wait()? {
                        anyhow::bail!("service exited unexpectedly: {exit}");
                    }
                    status.ready = check_health(&http, &launch, &launch.artifact.http.readiness_path, "ready").await;
                    if status.ready { status.state = "running".into(); }
                    if !status.ready && started.elapsed() > Duration::from_secs(15) && status.state == "starting" {
                        anyhow::bail!("service did not become ready within 15 seconds");
                    }
                    if status.state == "running" && !check_health(&http, &launch, &launch.artifact.http.liveness_path, "live").await {
                        anyhow::bail!("service failed its liveness probe");
                    }
                }
            }
        }
        Ok(())
    }.await;
    let stop = stop_child(&mut child).await;
    status.ready = false;
    status.child_pid = None;
    status.state = if outcome.is_ok() && stop.is_ok() {
        "stopped"
    } else {
        "failed"
    }
    .into();
    status.reason = outcome
        .as_ref()
        .err()
        .or(stop.as_ref().err())
        .map(|error| format!("{error:#}"));
    tokio::fs::write(
        path.with_file_name("status.json"),
        serde_json::to_vec_pretty(&status)?,
    )
    .await?;
    tokio::fs::remove_file(&launch.socket).await?;
    outcome.and(stop)
}

async fn check_health(
    http: &reqwest::Client,
    launch: &LocalServiceLaunch,
    path: &str,
    flag: &str,
) -> bool {
    let Ok(mut response) = http
        .get(format!(
            "http://127.0.0.1:{}{path}",
            launch.artifact.http.port
        ))
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > 4096) {
        return false;
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() <= 4096 => body.extend_from_slice(&chunk),
            Ok(None) => break,
            _ => return false,
        }
    }
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return false;
    };
    body["service_id"] == launch.service_id
        && body["deployment_id"] == launch.deployment_id.to_string()
        && body[flag] == true
}

async fn stop_child(child: &mut Child) -> anyhow::Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    if let Some(pid) = child.id() {
        // Child remains owned and unreaped here, so the PID cannot be reused.
        let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        anyhow::ensure!(result == 0, "could not terminate owned service child");
    }
    match tokio::time::timeout(Duration::from_secs(32), child.wait()).await {
        Ok(result) => {
            result?;
        }
        Err(_) => {
            child.kill().await?;
            anyhow::bail!("service exceeded shutdown grace and was killed");
        }
    }
    Ok(())
}
