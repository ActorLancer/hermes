# Go Worker Compatibility Contract (Reserved)

This directory is reserved for future Go worker implementations.

## Required protocol compatibility

Future Go workers MUST:

1. Use the same `EventEnvelope` JSON schema as Rust (`backend/crates/domain-events`).
2. Subscribe/publish using the same NATS subjects (`hermes.{env}.<domain>.<action>.v1`).
3. Apply idempotency using `event_handler_runs` with the same `(event_id, handler_name)` uniqueness semantics.
4. `ACK` on success.
5. `NACK` (or no ack) for transient failures.
6. Write to `dead_letter_events` for permanent/invalid payload failures, then `ACK`/`TERM` to avoid infinite redelivery.

Go worker implementation is intentionally out of scope for this phase.
