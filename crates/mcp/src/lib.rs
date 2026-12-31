//! Optional stdio frontend. Device tools are registered explicitly here, never
//! inferred from the CLI command tree or exposed through a generic CLI runner.

mod backend;
pub mod config;
mod snapshot;
#[cfg(all(test, feature = "strichliste"))]
#[path = "../../../tests/common/strichliste.rs"]
// Shared with the integration tests; not every helper is used everywhere.
#[allow(dead_code)]
mod strichliste_fixture;
mod tools;

// The parts this package builds on, under the short names used throughout.
use subraumctl_cli as cli;
use subraumctl_climate as climate;
use subraumctl_edi as edi;
use subraumctl_heizung as heizung;
use subraumctl_history as history;
use subraumctl_influx as influx;
use subraumctl_mqtt::{self as mqtt, action, decode, white_light};
use subraumctl_music as music;
use subraumctl_pizzamat as pizzamat;
use subraumctl_power as power;
#[cfg(feature = "user")]
use subraumctl_presence as presence;
use subraumctl_smoothiesaur as smoothiesaur;
#[cfg(feature = "strichliste")]
use subraumctl_strichliste as strichliste;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use eyre::{Result, WrapErr, ensure};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ErrorCode, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use tokio::sync::{OwnedRwLockWriteGuard, RwLock};

use crate::cli::{GlobalArgs, McpArgs};
use config::{Access, Config, Group};

type ToolFuture = Pin<Box<dyn Future<Output = Result<CallToolResponse, ErrorData>> + Send>>;
type Handler =
    Box<dyn Fn(CallToolRequestParams, RequestContext<RoleServer>) -> ToolFuture + Send + Sync>;

struct RegisteredTool {
    definition: Tool,
    group: Group,
    access: Access,
    handler: Handler,
}

/// Listing and invocation share the same permission-filtered registry.
/// Each operation has its own access level, even when config groups are merged.
pub struct McpServer {
    config: Config,
    tools: BTreeMap<String, RegisteredTool>,
    writes: WriteGate,
    /// Set from the backend when its tools are registered.
    dry_run: bool,
}

const INSTRUCTIONS: &str = "\
subraumctl reads and controls devices of the subraum hackerspace, a room shared by people.

Tool groups, by name prefix: dmx (coloured light animations), white_light_* (ceiling light \
cells), alert_* (alert state, beacon, sounds), system_telinit (room systems on/off), heizung_* \
(heating targets), climate_* (measured temperature and humidity), power_* (electricity meter), \
music_* (MPD playback), pizzamat_* (shared food orders), strichliste_* (the operator's own \
drinks account), presence_list (who is logged in at the space), smoothiesaur_* (laser cutter), outlet (mains outlets), status (connectivity), \
publish (raw MQTT).

Permissions: the operator sets each group to read-only (the default), read-write or disabled. \
Tools you may not use are not listed, and calling them fails with 'unknown or disabled tool'; \
you cannot change this. Tools with readOnlyHint=true only read. All others change physical \
state for the people in the room: call them only when asked to.

Results: every result is a JSON object with dry_run (boolean). Write tools add submitted \
(boolean). Failures have isError=true and an error text instead of data; argument errors name \
the argument and the valid values. When dry_run is true the server runs with --dry-run: nothing \
is sent, writes report submitted=false and live reads return a preview instead of data. \
submitted=true means the command was sent, not that the device confirmed it.

Units: temperatures in degrees Celsius, humidity in percent, power in watts, money in euros, \
durations in minutes unless the field name says _seconds or _ms, timestamps in Unix \
milliseconds (_ms).";

/// Every running write tool holds a read guard. Shutdown takes the write side:
/// it waits for running writes and keeps queued ones from starting.
type WriteGate = Arc<RwLock<()>>;

/// Write tools bound themselves with their transport timeouts; this cap only
/// keeps a stuck backend from blocking the exit forever.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(60);

async fn finish_writes(writes: WriteGate, grace: Duration) -> Option<OwnedRwLockWriteGuard<()>> {
    let closed = tokio::time::timeout(grace, writes.write_owned()).await.ok();
    if closed.is_none() {
        tracing::warn!("MCP shutdown: a write tool did not finish in time");
    }
    closed
}

impl McpServer {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            tools: BTreeMap::new(),
            writes: WriteGate::default(),
            dry_run: false,
        }
    }

    /// Register one reviewed operation. Handlers must return structured results
    /// and must never write to stdout. Configuration cannot add registrations.
    pub fn register<F, Fut>(
        &mut self,
        definition: Tool,
        group: Group,
        access: Access,
        handler: F,
    ) -> Result<()>
    where
        F: Fn(CallToolRequestParams, RequestContext<RoleServer>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<CallToolResponse, ErrorData>> + Send + 'static,
    {
        let name = definition.name.to_string();
        ensure!(
            !self.tools.contains_key(&name),
            "duplicate MCP tool '{name}'"
        );
        self.tools.insert(
            name,
            RegisteredTool {
                definition,
                group,
                access,
                handler: Box::new(move |request, context| Box::pin(handler(request, context))),
            },
        );
        Ok(())
    }

    fn allowed_tool(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools
            .get(name)
            .filter(|tool| self.config.allows(tool.group, tool.access))
    }
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                subraumctl_core::APP_NAME,
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            self.tools
                .keys()
                .filter_map(|name| self.get_tool(name))
                .collect(),
        ))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.allowed_tool(name).map(|tool| tool.definition.clone())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = self.allowed_tool(&request.name).ok_or_else(|| {
            ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "unknown or disabled tool",
                None,
            )
        })?;
        let _running = match tool.access {
            Access::Write => Some(self.writes.clone().read_owned().await),
            Access::Read => None,
        };
        (tool.handler)(request, context).await
    }
}

/// paho's C library honours these variables and would then write its trace,
/// including payloads, to stdout, which carries the MCP protocol.
fn disable_paho_trace() {
    for name in ["MQTT_C_CLIENT_TRACE", "MQTT_C_CLIENT_TRACE_LEVEL"] {
        std::env::remove_var(name);
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut interrupt), Ok(mut terminate)) = (
            signal(SignalKind::interrupt()),
            signal(SignalKind::terminate()),
        ) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

pub async fn run(args: McpArgs, global: &GlobalArgs) -> Result<()> {
    // First, before any paho client exists and before this command starts
    // threads of its own: the environment is not safe to change concurrently.
    disable_paho_trace();
    let config = Config::load(args.config.as_deref())?;
    for warning in config.warnings() {
        // These startup warnings are required even with --quiet or RUST_LOG=off.
        eprintln!("warning: {warning}");
    }

    let mut server = McpServer::new(config);
    tools::register(
        &mut server,
        std::sync::Arc::new(backend::DeviceBackend::new(global)?),
    )?;
    let writes = server.writes.clone();
    let service = server
        .serve(rmcp::transport::stdio_pipes())
        .await
        .wrap_err("failed to initialize MCP stdio server")?;
    let stop = service.cancellation_token();
    let mut waiting = std::pin::pin!(service.waiting());
    let signalled = tokio::select! {
        result = &mut waiting => {
            result.wrap_err("MCP server task failed")?;
            false
        }
        _ = shutdown_signal() => true,
    };
    // On stdin EOF rmcp has already waited a few seconds for running handlers.
    // Either way, do not exit (and drop the runtime) under a running write:
    // cancelling the service first would stop a multi-step write half way.
    let _closed = finish_writes(writes, SHUTDOWN_GRACE).await;
    if signalled {
        stop.cancel();
        // rmcp flushes pending responses for up to two seconds.
        let _ = tokio::time::timeout(Duration::from_secs(3), waiting).await;
        // When stdio is not a pair of pipes, rmcp reads stdin on a blocking
        // thread that would keep the runtime alive until the next input line.
        std::process::exit(0);
    }
    Ok(())
}

#[cfg(test)]
mod pizzamat_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod music_tests;
#[cfg(all(test, feature = "user"))]
mod presence_tests;
#[cfg(all(test, feature = "strichliste"))]
mod strichliste_tests;
