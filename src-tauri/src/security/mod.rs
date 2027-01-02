//! Security depth for Kerb M6:
//! - `vault_guard`: high-risk command, secret file, and worktree-escape interception
//! - `sandbox`: shared package cache env injection + optional macOS `sandbox-exec` wrapper

pub mod sandbox;
pub(crate) mod squad;
pub mod vault_guard;
