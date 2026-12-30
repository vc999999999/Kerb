//! Bottom-Up Evolving Harness DNA subsystem:
//! - `policy`: pure domain primitives (safety floor, command fingerprinting, scope classifier, text bounds)
//! - `store`: SQLite persistence & `.kerb/harness.json` export
//! - `dna`: zero-token friction telemetry, distillation, routing, and anti-bloat pitfall injection
//! - `verify_gate`: unified shell probe runner, pre-acceptance verification, and turn finalization
//! - `lead_bridge`: local Unix-domain-socket control server (`~/.kerb/control.sock`) for `kerb-ctl`

pub mod dna;
pub mod lead_bridge;
pub mod policy;
pub mod store;
pub mod verify_gate;
