use std::collections::HashSet;
use std::process::Command;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::Failure;

pub fn rex(args: &[&str]) -> Result<String, Failure> {
    let output = Command::new("rex")
        .args(args)
        .output()
        .map_err(|e| Failure::Rex(format!("{}: {e}", args[0])))?;
    if !output.status.success() {
        let shown = if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        };
        let text = String::from_utf8_lossy(shown);
        let last = text.lines().last().map_or_else(
            || format!("exit {:?}", output.status.code()),
            str::to_string,
        );
        return Err(Failure::Rex(format!("{}: {last}", args[0])));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn rex_json<T: DeserializeOwned>(args: &[&str]) -> Result<T, Failure> {
    serde_json::from_str(&rex(args)?).map_err(|e| Failure::Rex(format!("{}: {e}", args[0])))
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    blocks: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    block_id: String,
}

pub fn live_blocks() -> Result<HashSet<String>, Failure> {
    let listing: Listing = rex_json(&["block", "ls", "--json"])?;
    Ok(listing.blocks.into_iter().map(|b| b.block_id).collect())
}

#[derive(Deserialize)]
pub struct Split {
    pub window_id: Option<String>,
    pub block_ids: Vec<String>,
}

pub fn close_quietly(block: &str) -> bool {
    rex(&["block", "close", block]).is_ok()
}
