//! Network tools that go past passive capture: request interception (`route`) and, next, the tab's own
//! cookies and storage (`state`) and requests made with them (`request`). Everything runs over raw CDP through
//! `ToolContext::browser`, so it works with any browser the relay is paired with.

use std::sync::Arc;

use tabloom_core::{Tool, ToolOutput};
use serde::Serialize;
use serde_json::Value;

mod request;
mod route;
mod state;

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(route::RouteTool), Arc::new(state::StateTool), Arc::new(request::RequestTool)]
}

/// A tool's failure the agent can act on, returned as an error result instead of a transport error.
#[derive(Debug)]
pub(crate) struct UserError(pub String);

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UserError {}

macro_rules! bail_user {
    ($($arg:tt)*) => { return Err(anyhow::Error::new($crate::UserError(format!($($arg)*)))) };
}
pub(crate) use bail_user;

/// Runs a tool body, turning `UserError`s and CDP errors into error results the agent sees.
pub(crate) async fn respond(result: anyhow::Result<ToolOutput>) -> anyhow::Result<ToolOutput> {
    match result {
        Ok(output) => Ok(output),
        Err(error) => Ok(ToolOutput::error(format!("{error:#}"))),
    }
}

pub(crate) fn json_output(value: &impl Serialize) -> anyhow::Result<ToolOutput> {
    Ok(ToolOutput::text(serde_json::to_string(value)?))
}

pub(crate) fn arg_bool(args: &Value, name: &str) -> anyhow::Result<Option<bool>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => bail_user!("{name} must be a boolean"),
    }
}

/// The tab a call targets (`tab` is required).
pub(crate) fn target_tab(args: &Value) -> anyhow::Result<tabloom_core::TabId> {
    tabloom_core::require_tab(args).map_err(|error| anyhow::Error::new(UserError(error.to_string())))
}

pub(crate) fn tab_schema() -> Value {
    tabloom_core::tab_schema()
}

/// `Fetch.requestPaused`'s `resourceType` values, as `Fetch.enable` wants them.
pub(crate) const RESOURCE_TYPES: &[&str] = &[
    "Document",
    "Stylesheet",
    "Image",
    "Media",
    "Font",
    "Script",
    "XHR",
    "Fetch",
    "Preflight",
    "Ping",
    "WebSocket",
    "Other",
];
