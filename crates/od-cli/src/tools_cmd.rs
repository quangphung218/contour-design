//! `od tools`: the agent tool group the bundled skills call (spec 2.6).
//!
//! - `tools connectors {list,execute}`: Contour has no connectors yet.
//!   `list` prints an empty list; `execute` fails with what to do instead,
//!   so the agent stops after one call.
//!
//! Output is one JSON line on stdout, `{"ok":true,…}`. (`tools
//! live-artifacts` was removed with live artifacts, decision #15.)

use anyhow::bail;
use clap::{Subcommand, ValueEnum};
use serde_json::json;
use std::path::PathBuf;

/// What `connectors execute` says: there is nothing to execute.
pub const NO_CONNECTORS: &str =
    "Contour has no connectors yet; use project files or ask the user for the data.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// The fields an agent needs.
    #[default]
    Compact,
    /// The daemon's whole response.
    Json,
}

#[derive(Debug, Subcommand)]
pub enum ToolsCommand {
    /// Connectors: Contour has none yet (`list` is empty).
    #[command(subcommand)]
    Connectors(ConnectorCommand),
}

#[derive(Debug, Subcommand)]
pub enum ConnectorCommand {
    /// Lists connectors: always empty in Contour.
    List {
        /// Accepted for the original command line; ignored.
        #[arg(long)]
        use_case: Option<String>,
        #[arg(long, value_enum, default_value_t)]
        format: Format,
    },
    /// Fails: Contour has no connectors yet.
    Execute {
        #[arg(long)]
        connector: Option<String>,
        #[arg(long)]
        tool: Option<String>,
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t)]
        format: Format,
    },
}

/// Runs `od tools …`.
///
/// # Errors
/// `connectors execute`.
pub fn run(cmd: ToolsCommand) -> anyhow::Result<()> {
    match cmd {
        ToolsCommand::Connectors(ConnectorCommand::List { .. }) => {
            println!("{}", json!({ "ok": true, "connectors": [] }));
            Ok(())
        }
        ToolsCommand::Connectors(ConnectorCommand::Execute { .. }) => bail!(NO_CONNECTORS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connectors_are_empty_and_execute_says_what_to_do() {
        run(ToolsCommand::Connectors(ConnectorCommand::List {
            use_case: None,
            format: Format::Compact,
        }))
        .unwrap();
        let err = run(ToolsCommand::Connectors(ConnectorCommand::Execute {
            connector: Some("gmail".into()),
            tool: None,
            input: None,
            format: Format::Compact,
        }))
        .unwrap_err();
        assert_eq!(err.to_string(), NO_CONNECTORS);
    }

    /// Live artifacts were removed (decision #15): neither `od tools
    /// live-artifacts` nor `od mcp live-artifacts` is a command any more.
    #[test]
    fn the_live_artifact_commands_are_gone() {
        let od = crate::command();
        for group in ["tools", "mcp"] {
            let sub = od.find_subcommand(group).unwrap();
            assert!(
                sub.find_subcommand("live-artifacts").is_none(),
                "od {group}"
            );
        }
        assert!(
            crate::command()
                .try_get_matches_from(["od", "tools", "live-artifacts", "list"])
                .is_err()
        );
    }
}
