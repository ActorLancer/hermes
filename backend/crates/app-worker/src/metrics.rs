use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct WorkerMetrics {
    pub outbox_pending_total: AtomicU64,
    pub outbox_publish_success_total: AtomicU64,
    pub outbox_publish_failed_total: AtomicU64,
    pub outbox_publish_duration_ms: AtomicU64,
    pub worker_message_received_total: AtomicU64,
    pub worker_message_succeeded_total: AtomicU64,
    pub worker_message_failed_total: AtomicU64,
    pub worker_message_dead_lettered_total: AtomicU64,
    pub worker_handler_duration_ms: AtomicU64,
    pub dlq_open_total: AtomicU64,
    pub dlq_replay_total: AtomicU64,
    pub nats_consumer_lag: AtomicU64,
}

impl WorkerMetrics {
    pub fn inc(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add(counter: &AtomicU64, v: u64) {
        counter.fetch_add(v, Ordering::Relaxed);
    }

    pub fn set(counter: &AtomicU64, v: u64) {
        counter.store(v, Ordering::Relaxed);
    }

    pub fn render_prometheus(&self) -> String {
        macro_rules! line {
            ($name:literal, $val:expr) => {
                format!("{} {}\n", $name, $val.load(Ordering::Relaxed))
            };
        }

        let mut out = String::new();
        out.push_str(&line!("outbox_pending_total", self.outbox_pending_total));
        out.push_str(&line!(
            "outbox_publish_success_total",
            self.outbox_publish_success_total
        ));
        out.push_str(&line!(
            "outbox_publish_failed_total",
            self.outbox_publish_failed_total
        ));
        out.push_str(&line!(
            "outbox_publish_duration_ms",
            self.outbox_publish_duration_ms
        ));
        out.push_str(&line!(
            "worker_message_received_total",
            self.worker_message_received_total
        ));
        out.push_str(&line!(
            "worker_message_succeeded_total",
            self.worker_message_succeeded_total
        ));
        out.push_str(&line!(
            "worker_message_failed_total",
            self.worker_message_failed_total
        ));
        out.push_str(&line!(
            "worker_message_dead_lettered_total",
            self.worker_message_dead_lettered_total
        ));
        out.push_str(&line!(
            "worker_handler_duration_ms",
            self.worker_handler_duration_ms
        ));
        out.push_str(&line!("dlq_open_total", self.dlq_open_total));
        out.push_str(&line!("dlq_replay_total", self.dlq_replay_total));
        out.push_str(&line!("nats_consumer_lag", self.nats_consumer_lag));
        out
    }
}
