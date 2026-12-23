//! `od design-system`: a design system's tokens in the formats other tools
//! read (#528), from `GET /api/design-systems/{id}/tokens`.

use crate::client::Client;
use anyhow::Context;
use clap::{Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum DesignSystemCommand {
    /// Print (or save) a design system's tokens: W3C Design Tokens (DTCG)
    /// `tokens.json`, a Tailwind v4 `@theme` file, a Tailwind v3 preset or
    /// Figma variables JSON.
    Tokens {
        /// The design system's id (`airbnb`, `user:tea-house`).
        id: String,
        #[arg(long, value_enum, default_value_t = TokenFormat::Dtcg)]
        format: TokenFormat,
        /// Write to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TokenFormat {
    Dtcg,
    #[value(name = "tailwind-v4")]
    TailwindV4,
    #[value(name = "tailwind-v3")]
    TailwindV3,
    #[value(name = "figma-variables")]
    FigmaVariables,
}

impl TokenFormat {
    /// The daemon's `?format=` key.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Dtcg => "dtcg",
            Self::TailwindV4 => "tailwind-v4",
            Self::TailwindV3 => "tailwind-v3",
            Self::FigmaVariables => "figma-variables",
        }
    }
}

pub fn run(client: &Client, cmd: DesignSystemCommand, json_out: bool) -> anyhow::Result<()> {
    match cmd {
        DesignSystemCommand::Tokens { id, format, out } => {
            let mut file = client.get_download(
                &["api", "design-systems", &id, "tokens"],
                &[("format", format.key())],
            )?;
            match out {
                Some(path) => {
                    let bytes = crate::export_cmd::save(&mut file, &path)
                        .with_context(|| format!("cannot write {}", path.display()))?;
                    if json_out {
                        let v =
                            serde_json::json!({ "path": path.to_string_lossy(), "bytes": bytes });
                        println!("{}", serde_json::to_string_pretty(&v)?);
                    } else {
                        println!("wrote {}", path.display());
                    }
                }
                None => {
                    file.copy_to(&mut std::io::stdout())?;
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each format the command offers is one the daemon takes, by the same
    /// key.
    #[test]
    fn every_format_is_a_daemon_key() {
        for f in TokenFormat::value_variants() {
            let name = f.to_possible_value().unwrap();
            assert_eq!(name.get_name(), f.key());
        }
    }
}
