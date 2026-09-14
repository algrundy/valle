//! `kubectl` as a subprocess, and the seam that lets tests replace it.

use std::{process::Stdio, time::Duration};

use async_trait::async_trait;
use serde_json::Value;
use tokio::{io::AsyncWriteExt as _, process::Command};

/// How much of a failed command's standard error is quoted back. Bounded so
/// a pathological `kubectl` failure cannot flood the daemon's logs or a
/// recorded `last_error` column.
const MAX_STDERR: usize = 2_000;

/// One `kubectl` invocation's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The process boundary. Everything above this trait builds argument vectors
/// and parses JSON; only the implementation below actually spawns anything,
/// which is what lets unit tests drive the actuator with a fake cluster.
#[async_trait]
pub trait KubernetesCommandRunner: Send + Sync {
    async fn run(
        &self,
        arguments: &[String],
        stdin: Option<&[u8]>,
    ) -> anyhow::Result<CommandOutput>;
}

/// Runs `kubectl` through `tokio::process::Command`.
///
/// Arguments are passed as an argument vector, never as a command string:
/// there is no shell here, so a runner id or a namespace can never be
/// interpreted as syntax.
pub struct KubectlProcessRunner {
    binary: String,
}

impl KubectlProcessRunner {
    pub fn new(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
        }
    }
}

#[async_trait]
impl KubernetesCommandRunner for KubectlProcessRunner {
    async fn run(
        &self,
        arguments: &[String],
        stdin: Option<&[u8]>,
    ) -> anyhow::Result<CommandOutput> {
        let mut command = Command::new(&self.binary);
        command
            .args(arguments)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            anyhow::anyhow!(
                "could not run `{} {}`: {error}",
                self.binary,
                arguments.join(" ")
            )
        })?;

        if let Some(document) = stdin {
            let mut pipe = child
                .stdin
                .take()
                .ok_or_else(|| anyhow::anyhow!("could not open a stdin pipe to kubectl"))?;
            pipe.write_all(document).await?;
            // Dropping closes the pipe; without it `kubectl apply -f -`
            // waits forever for end of input.
            pipe.shutdown().await?;
            drop(pipe);
        }

        let output = child.wait_with_output().await.map_err(|error| {
            anyhow::anyhow!(
                "could not collect output of `{} {}`: {error}",
                self.binary,
                arguments.join(" ")
            )
        })?;

        Ok(CommandOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

/// The namespaced `kubectl` operations the actuator needs, built over a
/// [`KubernetesCommandRunner`]. Every namespaced operation names its
/// namespace explicitly rather than relying on the current context.
pub struct Kubectl<'a> {
    runner: &'a dyn KubernetesCommandRunner,
    namespace: &'a str,
}

impl<'a> Kubectl<'a> {
    pub fn new(runner: &'a dyn KubernetesCommandRunner, namespace: &'a str) -> Self {
        Self { runner, namespace }
    }

    /// Applies a rendered document through stdin.
    ///
    /// Server-side apply under a stable field manager makes reapplying the
    /// expected specification the repair mechanism. Conflicts are never
    /// forced: another manager owning a field Valled renders is a real
    /// disagreement and must surface, not be overwritten silently.
    pub async fn apply_json(&self, document: &Value) -> anyhow::Result<()> {
        let body = serde_json::to_vec(document)?;
        let output = self
            .execute(
                &[
                    "apply",
                    "--server-side",
                    "--field-manager=valled",
                    "--namespace",
                    self.namespace,
                    "-f",
                    "-",
                ],
                Some(&body),
            )
            .await?;
        anyhow::ensure!(
            output.success,
            "could not apply Kubernetes resources: {}",
            clipped(&output.stderr)
        );
        Ok(())
    }

    /// Reads one or more objects as JSON. `target` names the resource and
    /// any selection flags (`["deployment", "name"]`, or
    /// `["deployment,configmap", "--selector", "..."]`).
    pub async fn get_json(&self, target: &[&str]) -> anyhow::Result<Value> {
        let mut arguments = vec!["get"];
        arguments.extend_from_slice(target);
        arguments.extend_from_slice(&["--namespace", self.namespace, "--output", "json"]);
        let output = self.execute(&arguments, None).await?;
        anyhow::ensure!(
            output.success,
            "could not read `{}`: {}",
            target.join(" "),
            clipped(&output.stderr)
        );
        serde_json::from_str(&output.stdout).map_err(|error| {
            anyhow::anyhow!("could not parse `{}` as JSON: {error}", target.join(" "))
        })
    }

    /// Reads one object, returning `None` when it does not exist rather than
    /// treating absence as failure.
    pub async fn get_optional(&self, kind: &str, name: &str) -> anyhow::Result<Option<Value>> {
        let output = self
            .execute(
                &[
                    "get",
                    kind,
                    name,
                    "--namespace",
                    self.namespace,
                    "--output",
                    "json",
                    "--ignore-not-found",
                ],
                None,
            )
            .await?;
        anyhow::ensure!(
            output.success,
            "could not read {kind}/{name}: {}",
            clipped(&output.stderr)
        );
        if output.stdout.is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&output.stdout)
            .map(Some)
            .map_err(|error| anyhow::anyhow!("could not parse {kind}/{name} as JSON: {error}"))
    }

    /// Deletes every object of `kinds` carrying `selector` and waits for the
    /// deletion to finish. Idempotent: nothing matching is success, which is
    /// what lets undeploy and orphan sweeping be retried freely.
    pub async fn delete_by_selector(
        &self,
        kinds: &str,
        selector: &str,
    ) -> anyhow::Result<Vec<String>> {
        let output = self
            .execute(
                &[
                    "delete",
                    kinds,
                    "--namespace",
                    self.namespace,
                    "--selector",
                    selector,
                    "--ignore-not-found",
                    "--wait=true",
                    "--output",
                    "name",
                ],
                None,
            )
            .await?;
        anyhow::ensure!(
            output.success,
            "could not delete `{kinds}` matching `{selector}`: {}",
            clipped(&output.stderr)
        );
        Ok(output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Waits for one Deployment's rollout to complete, returning the failure
    /// text rather than an error so a caller can attribute it to one runner.
    pub async fn rollout_status(
        &self,
        name: &str,
        timeout: Duration,
    ) -> anyhow::Result<Result<(), String>> {
        let target = format!("deployment/{name}");
        let deadline = format!("{}s", timeout.as_secs().max(1));
        let output = self
            .execute(
                &[
                    "rollout",
                    "status",
                    &target,
                    "--namespace",
                    self.namespace,
                    "--timeout",
                    &deadline,
                ],
                None,
            )
            .await?;
        if output.success {
            return Ok(Ok(()));
        }
        let reason = if output.stderr.is_empty() {
            output.stdout.clone()
        } else {
            output.stderr.clone()
        };
        Ok(Err(format!(
            "rollout of `{target}` did not complete: {}",
            clipped(&reason)
        )))
    }

    async fn execute(
        &self,
        arguments: &[&str],
        stdin: Option<&[u8]>,
    ) -> anyhow::Result<CommandOutput> {
        let owned = arguments
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        self.runner.run(&owned, stdin).await
    }
}

fn clipped(stderr: &str) -> String {
    if stderr.len() <= MAX_STDERR {
        return stderr.to_owned();
    }
    let mut end = MAX_STDERR;
    while !stderr.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… (truncated)", &stderr[..end])
}
