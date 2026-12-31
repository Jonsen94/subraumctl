use std::sync::Arc;

use eyre::Result;

use super::super::backend::Backend;
use super::{Access, Empty, Group, McpServer, add};

/// The list only. Login, logout and ETAs act as a person and are announced
/// in the room, so they are not tools.
pub(super) fn register<B: Backend>(server: &mut McpServer, backend: Arc<B>) -> Result<()> {
    add(
        server,
        "presence_list",
        "List who is logged in at the subraum (logged_in_since) and who announced an arrival time (eta); times are RFC 3339 in UTC. users is null when the service only sent text: read message then.",
        Group::Presence,
        Access::Read,
        move |_: Empty, context| {
            let backend = backend.clone();
            async move { backend.presence_list(context).await }
        },
    )
}
