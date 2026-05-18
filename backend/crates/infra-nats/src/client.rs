use crate::InfraNatsError;

#[derive(Clone)]
pub struct NatsRuntime {
    pub client: async_nats::Client,
    pub jetstream: async_nats::jetstream::Context,
}

impl NatsRuntime {
    pub async fn connect(url: &str) -> Result<Self, InfraNatsError> {
        let client = async_nats::connect(url)
            .await
            .map_err(|e| InfraNatsError::Connect(e.to_string()))?;
        let jetstream = async_nats::jetstream::new(client.clone());
        Ok(Self { client, jetstream })
    }

    pub async fn drain(&self) -> Result<(), InfraNatsError> {
        self.client
            .drain()
            .await
            .map_err(|e| InfraNatsError::Drain(e.to_string()))
    }
}
