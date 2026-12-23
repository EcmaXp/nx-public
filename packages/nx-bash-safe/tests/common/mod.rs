use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_nx-bash-safe");
const COMMAND_OVERRIDE: &str = "NX_BASH_SAFE_CMD";

pub fn command() -> Command {
    let line = std::env::var(COMMAND_OVERRIDE).unwrap_or_default();
    let mut words = line.split_whitespace();
    let mut command = Command::new(words.next().unwrap_or(BIN));
    command.args(words);
    command
}
