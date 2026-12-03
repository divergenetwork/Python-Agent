//! pip, into the agent's own directory.

use std::process::Stdio;

use tokio::process::Command;

use super::{BASE, Error};
use crate::agent::Agent;

/// pip, told where the agent's packages are.
///
/// `PYTHONUSERBASE` is [`BASE`], and every install is `--user`: so
/// everything pip writes for the agent — packages, their scripts,
/// their headers and data — is beneath that one directory, which is
/// what the cache keeps. pip also reads it as what is installed
/// already, which is what lets an update download only what changed.
fn pip() -> Command {
    let mut command = Command::new("python3");
    command
        .args(["-m", "pip"])
        .env("PYTHONUSERBASE", BASE)
        .stdin(Stdio::null());
    command
}

/// Install the agent's requirements, or bring them up to date.
///
/// `--break-system-packages` because the interpreter is the system's,
/// and the container is the disposable environment Debian's PEP 668
/// guard exists to protect elsewhere. Waited for as long as it takes.
///
/// With `update`, pip is asked for the newest versions the
/// requirements allow, of the packages named and of everything they
/// depend on, which is what an install from nothing would choose
/// today. What is installed already and is still the newest is left
/// alone, and not downloaded.
pub async fn install(agent: &Agent, update: bool) -> Result<(), Error> {
    let mut command = pip();
    command.args([
        "install",
        "--user",
        "--no-cache-dir",
        "--break-system-packages",
        "--no-warn-script-location",
    ]);
    if update {
        command.args(["--upgrade", "--upgrade-strategy", "eager"]);
    }
    let output = command
        .args(agent.pip_arguments())
        .output()
        .await
        .map_err(Error::Pip)?;
    if output.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Err(Error::Requirements {
        status: output.status.code(),
        output: text,
    })
}

/// What is installed for the agent: every package and its version,
/// as `pip freeze` lists them. Two listings that are equal are the
/// same packages at the same versions.
pub async fn installed() -> Result<String, Error> {
    let output = pip()
        .args(["freeze", "--user", "--all"])
        .output()
        .await
        .map_err(Error::Pip)?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(Error::Requirements {
        status: output.status.code(),
        output: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}
