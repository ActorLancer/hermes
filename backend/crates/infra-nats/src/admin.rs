use std::time::Duration;

use async_nats::jetstream::{
    consumer,
    stream::{self, Config as StreamConfig},
};

use crate::{InfraNatsError, NatsRuntime};

#[derive(Debug, Clone)]
pub struct StreamSpec {
    pub name: String,
    pub subjects: Vec<String>,
    pub max_age: Duration,
    pub duplicate_window: Duration,
}

#[derive(Debug, Clone)]
pub struct ConsumerSpec {
    pub stream: String,
    pub durable_name: String,
    pub filter_subject: String,
    pub max_deliver: i64,
    pub ack_wait: Duration,
}

#[derive(Clone)]
pub struct JetStreamAdmin {
    nats: NatsRuntime,
}

impl JetStreamAdmin {
    pub fn new(nats: NatsRuntime) -> Self {
        Self { nats }
    }

    pub async fn init(
        &self,
        events: StreamSpec,
        dlq: StreamSpec,
        consumers: &[ConsumerSpec],
    ) -> Result<(), InfraNatsError> {
        self.ensure_stream(events).await?;
        self.ensure_stream(dlq).await?;
        for c in consumers {
            self.ensure_consumer(c).await?;
        }
        Ok(())
    }

    pub async fn ensure_stream(&self, spec: StreamSpec) -> Result<(), InfraNatsError> {
        self.nats
            .jetstream
            .create_or_update_stream(StreamConfig {
                name: spec.name,
                subjects: spec.subjects,
                storage: stream::StorageType::File,
                retention: stream::RetentionPolicy::Limits,
                max_age: spec.max_age,
                duplicate_window: spec.duplicate_window,
                num_replicas: 1,
                ..Default::default()
            })
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    pub async fn ensure_consumer(&self, spec: &ConsumerSpec) -> Result<(), InfraNatsError> {
        let stream = self
            .nats
            .jetstream
            .get_stream(&spec.stream)
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;

        stream
            .get_or_create_consumer(
                &spec.durable_name,
                consumer::pull::Config {
                    durable_name: Some(spec.durable_name.clone()),
                    filter_subject: spec.filter_subject.clone(),
                    ack_policy: consumer::AckPolicy::Explicit,
                    max_deliver: spec.max_deliver,
                    ack_wait: spec.ack_wait,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    pub async fn stream_exists(&self, name: &str) -> bool {
        self.nats.jetstream.get_stream(name).await.is_ok()
    }

    pub async fn consumer_exists(&self, stream: &str, durable: &str) -> bool {
        match self.nats.jetstream.get_stream(stream).await {
            Ok(s) => s
                .get_consumer::<consumer::pull::Config>(durable)
                .await
                .is_ok(),
            Err(_) => false,
        }
    }

    pub async fn consumer_pending(
        &self,
        stream: &str,
        durable: &str,
    ) -> Result<u64, InfraNatsError> {
        let s = self
            .nats
            .jetstream
            .get_stream(stream)
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;
        let mut c = s
            .get_consumer::<consumer::pull::Config>(durable)
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;
        let info = c
            .info()
            .await
            .map_err(|e| InfraNatsError::JetStream(e.to_string()))?;
        Ok(info.num_pending)
    }
}
