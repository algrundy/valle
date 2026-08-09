use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, pull::Config as PullConfig},
    message::AckKind,
};
use async_trait::async_trait;
use futures::StreamExt;
use proto::work::WorkEnvelope;
use tokio::sync::{mpsc, oneshot};

use crate::{Delivery, FailureDisposition, WorkBus};

static DELIVERY_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct NatsExtractBusConfig {
    pub server_url: String,
    pub stream: String,
    pub consumer: String,
    pub filter_subject: String,
    pub maximum_deliveries: i64,
}

#[derive(Clone)]
pub struct NatsExtractBus {
    commands: mpsc::Sender<Command>,
}

enum Command {
    Receive(oneshot::Sender<anyhow::Result<Option<Delivery>>>),
    Acknowledge {
        token: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    Fail {
        token: String,
        disposition: FailureDisposition,
        reason: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
}

impl NatsExtractBus {
    pub async fn connect(configuration: NatsExtractBusConfig) -> anyhow::Result<Self> {
        anyhow::ensure!(
            configuration.maximum_deliveries > 0,
            "maximum NATS deliveries must be positive"
        );
        let client = async_nats::connect(&configuration.server_url).await?;
        let context = jetstream::new(client);
        let stream = context.get_stream(&configuration.stream).await?;
        let consumer = stream
            .get_or_create_consumer(
                &configuration.consumer,
                PullConfig {
                    durable_name: Some(configuration.consumer.clone()),
                    filter_subject: configuration.filter_subject,
                    ack_policy: AckPolicy::Explicit,
                    max_deliver: configuration.maximum_deliveries,
                    ..Default::default()
                },
            )
            .await?;
        let messages = consumer.messages().await?;
        let (commands, receiver) = mpsc::channel(64);
        tokio::spawn(run_actor(receiver, messages));
        Ok(Self { commands })
    }

    async fn request<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<anyhow::Result<T>>) -> Command,
    ) -> anyhow::Result<T> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| anyhow::anyhow!("NATS extract bus stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("NATS extract bus dropped its response"))?
    }
}

#[async_trait]
impl WorkBus for NatsExtractBus {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>> {
        self.request(Command::Receive).await
    }

    async fn acknowledge(&self, token: &str) -> anyhow::Result<()> {
        let token = token.to_owned();
        self.request(|reply| Command::Acknowledge { token, reply })
            .await
    }

    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()> {
        let token = token.to_owned();
        let reason = reason.to_owned();
        self.request(|reply| Command::Fail {
            token,
            disposition,
            reason,
            reply,
        })
        .await
    }
}

async fn run_actor(
    mut commands: mpsc::Receiver<Command>,
    mut messages: jetstream::consumer::pull::Stream,
) {
    let mut pending = BTreeMap::<String, jetstream::Message>::new();
    while let Some(command) = commands.recv().await {
        match command {
            Command::Receive(reply) => {
                let result = next_delivery(&mut messages, &mut pending).await;
                let _ = reply.send(result);
            }
            Command::Acknowledge { token, reply } => {
                let result = match take_pending(&mut pending, &token) {
                    Ok(message) => message
                        .ack()
                        .await
                        .map_err(|error| anyhow::anyhow!(error.to_string())),
                    Err(error) => Err(error),
                };
                let _ = reply.send(result);
            }
            Command::Fail {
                token,
                disposition,
                reason,
                reply,
            } => {
                eprintln!("extract delivery {token} failed: {reason}");
                let kind = match disposition {
                    FailureDisposition::Retry => AckKind::Nak(None),
                    FailureDisposition::DeadLetter => AckKind::Term,
                };
                let result = match take_pending(&mut pending, &token) {
                    Ok(message) => message
                        .ack_with(kind)
                        .await
                        .map_err(|error| anyhow::anyhow!(error.to_string())),
                    Err(error) => Err(error),
                };
                let _ = reply.send(result);
            }
        }
    }
}

async fn next_delivery(
    messages: &mut jetstream::consumer::pull::Stream,
    pending: &mut BTreeMap<String, jetstream::Message>,
) -> anyhow::Result<Option<Delivery>> {
    loop {
        let Some(message) = messages.next().await else {
            return Ok(None);
        };
        let message = message?;
        match serde_json::from_slice::<WorkEnvelope>(&message.payload) {
            Ok(envelope) => {
                let sequence = DELIVERY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let token = format!("delivery-{sequence}");
                pending.insert(token.clone(), message);
                return Ok(Some(Delivery { token, envelope }));
            }
            Err(error) => {
                eprintln!("terminating malformed extraction envelope: {error}");
                message
                    .ack_with(AckKind::Term)
                    .await
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            }
        }
    }
}

fn take_pending(
    pending: &mut BTreeMap<String, jetstream::Message>,
    token: &str,
) -> anyhow::Result<jetstream::Message> {
    pending
        .remove(token)
        .ok_or_else(|| anyhow::anyhow!("unknown or already completed delivery token: {token}"))
}
