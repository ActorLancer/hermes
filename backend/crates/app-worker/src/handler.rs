use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use domain_events::EventEnvelope;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct HandlerContext {
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum HandlerResult {
    Succeeded(Value),
    Skipped(String),
}

#[derive(Debug, Clone)]
pub enum HandlerError {
    Transient(String),
    Permanent(String),
    InvalidPayload(String),
}

#[async_trait]
pub trait EventHandler: Send + Sync {
    fn name(&self) -> &'static str;
    fn interested_subjects(&self) -> &'static [&'static str];

    async fn handle(
        &self,
        ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError>;
}

#[derive(Default, Clone)]
pub struct HandlerRegistry {
    by_name: HashMap<&'static str, Arc<dyn EventHandler>>,
}

impl HandlerRegistry {
    pub fn register(&mut self, handler: Arc<dyn EventHandler>) -> Result<(), &'static str> {
        if self.by_name.contains_key(handler.name()) {
            return Err("duplicate handler name");
        }
        self.by_name.insert(handler.name(), handler);
        Ok(())
    }

    pub fn find_by_subject<'a>(&'a self, subject: &str) -> Vec<&'a Arc<dyn EventHandler>> {
        let mut out = Vec::new();
        for handler in self.by_name.values() {
            if handler
                .interested_subjects()
                .iter()
                .any(|pattern| subject_matches_pattern(pattern, subject))
            {
                out.push(handler);
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}

fn subject_matches_pattern(pattern: &str, subject: &str) -> bool {
    let p = pattern.split('.');
    let mut s = subject.split('.');

    for token in p {
        match token {
            ">" => return true,
            "*" => {
                if s.next().is_none() {
                    return false;
                }
            }
            literal => match s.next() {
                Some(v) if v == literal => {}
                _ => return false,
            },
        }
    }
    s.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::subject_matches_pattern;

    #[test]
    fn matches_nats_style_wildcards() {
        assert!(subject_matches_pattern(
            "hermes.*.email.send.v1",
            "hermes.dev.email.send.v1"
        ));
        assert!(subject_matches_pattern(
            "hermes.*.audit.>",
            "hermes.local.audit.log.created.v1"
        ));
        assert!(!subject_matches_pattern(
            "hermes.*.email.send.v1",
            "hermes.dev.email.verify.v1"
        ));
        assert!(!subject_matches_pattern(
            "hermes.*.email.send.v1",
            "hermes.dev.email.send.v1.extra"
        ));
    }
}
