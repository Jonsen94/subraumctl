//! Reviewed tool registrations. Each tool declares its own permission boundary.

mod choice;
mod climate;
mod controls;
mod heizung;
mod history;
mod lighting;
mod music;
mod opt_in;
mod pizzamat;
mod power;
#[cfg(feature = "user")]
mod presence;
mod reads;
#[cfg(feature = "strichliste")]
mod strichliste;

use std::future::Future;
use std::sync::Arc;

use crate::white_light;
use eyre::Result;
use rmcp::RoleServer;
use rmcp::model::{CallToolResult, Tool, ToolAnnotations};
use rmcp::schemars::{self, JsonSchema};
use rmcp::service::RequestContext;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{
    McpServer,
    config::{Access, Group},
};

fn add_write<A, B, F>(
    server: &mut McpServer,
    name: &'static str,
    description: &'static str,
    group: Group,
    backend: Arc<B>,
    command: F,
) -> Result<()>
where
    A: DeserializeOwned + JsonSchema + Send + 'static,
    B: super::backend::Backend,
    F: Fn(A) -> Result<crate::action::ControlCommand> + Send + Sync + 'static,
{
    add(
        server,
        name,
        description,
        group,
        Access::Write,
        move |args: A, context| {
            let command = command(args);
            let backend = backend.clone();
            async move { backend.send(command?, context).await }
        },
    )
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

/// serde does not say which argument it rejected. Name the one whose removal
/// changes the outcome, so the caller knows what to correct.
fn invalid_arguments<A: DeserializeOwned>(
    arguments: &serde_json::Map<String, Value>,
    error: &serde_json::Error,
) -> eyre::Report {
    let message = error.to_string();
    let culprit = arguments.keys().find(|key| {
        let mut rest = arguments.clone();
        rest.remove(*key);
        serde_json::from_value::<A>(Value::Object(rest))
            .map_or_else(|other| other.to_string() != message, |_| true)
    });
    match culprit {
        Some(name) if !message.contains(&format!("`{name}`")) => {
            eyre::eyre!("invalid argument `{name}`: {message}")
        }
        _ => eyre::eyre!("invalid arguments: {message}"),
    }
}

/// One shape for every tool result: a JSON object that always has `dry_run`;
/// write tools always have `submitted`; failures have `error` instead of data.
fn envelope(result: Result<Value>, access: Access, dry_run: bool) -> CallToolResult {
    match result {
        Ok(value) => {
            let mut fields = match value {
                Value::Object(fields) => fields,
                other => serde_json::Map::from_iter([("result".to_string(), other)]),
            };
            fields.insert("dry_run".into(), dry_run.into());
            if access == Access::Write {
                fields.entry("submitted").or_insert((!dry_run).into());
            }
            CallToolResult::structured(Value::Object(fields))
        }
        Err(error) => CallToolResult::structured_error(
            json!({"dry_run": dry_run, "error": error.to_string()}),
        ),
    }
}

/// The schema and argument validation come from the same Rust type.
fn add<A, F, Fut>(
    server: &mut McpServer,
    name: &'static str,
    description: &'static str,
    group: Group,
    access: Access,
    handler: F,
) -> Result<()>
where
    A: DeserializeOwned + JsonSchema + Send + 'static,
    F: Fn(A, RequestContext<RoleServer>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value>> + Send + 'static,
{
    let tool = Tool::new(name, description, serde_json::Map::new())
        .with_input_schema::<A>()
        .with_annotations(ToolAnnotations::new().read_only(access == Access::Read));
    let handler = Arc::new(handler);
    let dry_run = server.dry_run;
    server.register(tool, group, access, move |request, context| {
        let handler = handler.clone();
        async move {
            let arguments = request.arguments.unwrap_or_default();
            let result = match serde_json::from_value::<A>(Value::Object(arguments.clone())) {
                Ok(arguments) => handler(arguments, context).await,
                Err(error) => Err(invalid_arguments::<A>(&arguments, &error)),
            };
            Ok(envelope(result, access, dry_run).into())
        }
    })
}

pub(super) fn register<B: super::backend::Backend>(
    server: &mut McpServer,
    backend: Arc<B>,
) -> Result<()> {
    // Must precede the registrations: each tool captures it for its results.
    server.dry_run = backend.dry_run();
    lighting::register(server, backend.clone())?;
    controls::register(server, backend.clone())?;
    opt_in::register(server, backend.clone())?;
    heizung::register(server, backend.clone())?;
    climate::register(server, backend.clone())?;
    power::register(server, backend.clone())?;
    history::register(server, backend.clone())?;
    music::register(server, backend.clone())?;
    #[cfg(feature = "strichliste")]
    strichliste::register(server, backend.clone())?;
    pizzamat::register(server, backend.clone())?;
    #[cfg(feature = "user")]
    presence::register(server, backend.clone())?;
    reads::register(server, backend)?;
    add(
        server,
        "white_light_cells",
        "List known white-light cells and groups.",
        Group::WhiteLight,
        Access::Read,
        |_: Empty, _| async {
            Ok(json!({"cells": white_light::CELLS.iter().map(|cell|
                json!({"id": cell.id, "group": cell.group.label()})
            ).collect::<Vec<_>>()}))
        },
    )
}
