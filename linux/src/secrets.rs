//! Keys and sign-ins, in the desktop's keyring through `secret-tool`. All of it blocks.

use std::io::Write;
use std::process::{Command, Stdio};

const TOOL: &str = "secret-tool";

fn lookup(attributes: &[&str]) -> Option<String> {
    let output = Command::new(TOOL).arg("lookup").args(attributes).stderr(Stdio::null()).output().ok()?;
    String::from_utf8(output.stdout).ok().filter(|secret| output.status.success() && !secret.is_empty())
}

/// `None` may also be a keyring that is locked or can't be asked, so it never means that a secret is gone.
pub fn get(account: &str) -> Option<String> {
    lookup(&["app", "kandong", "account", account])
}

/// `label` is what the keyring's own app shows. The secret goes in by stdin, so other programs
/// can't see it among the arguments.
pub fn set(account: &str, label: &str, secret: &str) -> Result<(), String> {
    let missing = |_| "Keys are kept in the keyring, which needs: sudo apt install libsecret-tools".to_owned();
    let mut tool = Command::new(TOOL)
        .args(["store", "--label", label, "app", "kandong", "account", account])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(missing)?;
    let written = tool.stdin.take().map(|mut stdin| stdin.write_all(secret.as_bytes()));
    let output = tool.wait_with_output().map_err(|e| e.to_string())?;
    if output.status.success() && matches!(written, Some(Ok(()))) {
        Ok(())
    } else {
        Err(format!("The keyring didn't keep the key: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }
}

pub fn delete(account: &str) {
    _ = Command::new(TOOL).args(["clear", "app", "kandong", "account", account]).stderr(Stdio::null()).status();
}

/// The one key the first version kept. Ours have an account as well, which `lookup` doesn't rule out,
/// so this is asked only before there are any.
pub fn first_version_key() -> Option<String> {
    lookup(&["app", "kandong"]).map(|key| key.trim().to_owned())
}
