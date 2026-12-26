//! Runs a harness program: feeds its JSON lines to the adapter, stops it on request together with
//! everything it started, and says why it failed when it did not say so itself.

use super::{Adapter, AgentEvent, RunInput, provider};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{ChildStderr, Command};
use tokio::sync::watch;

/// Why somebody stopped the run; None while it may go on.
pub type AbortReason = Option<&'static str>;

/// How long a program may take to end by itself once it is asked to.
const POLITE: Duration = Duration::from_secs(5);

/// A program and all its children, which share one process group.
#[derive(Clone, Copy)]
struct Group(u32);

impl Group {
    fn signal(self, name: &str) {
        let target = format!("-{}", self.0);
        let _ = std::process::Command::new("kill").args(["-s", name, "--", &target]).stderr(Stdio::null()).status();
    }

    fn end(self) {
        self.signal("TERM");
        tokio::spawn(async move {
            tokio::time::sleep(POLITE).await;
            self.signal("KILL");
        });
    }
}

fn command(adapter: &dyn Adapter, args: Vec<String>, run: &RunInput) -> Command {
    let mut command = Command::new(adapter.program());
    command.args(args).current_dir(&run.cwd);
    // The owner's API key is only for Pi with the owner's own provider set up.
    let own_provider = adapter.program() == "pi" && run.env.contains_key("PI_CODING_AGENT_DIR");
    if !own_provider {
        command.env_remove(provider::KEY_ENV);
    }
    command.envs(&run.env);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.process_group(0).kill_on_drop(true);
    command
}

/// The last lines of what the program complained about.
async fn complaint(stderr: Option<ChildStderr>) -> String {
    let mut bytes = Vec::new();
    if let Some(mut stderr) = stderr {
        let _ = stderr.read_to_end(&mut bytes).await;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.trim().lines().collect();
    lines[lines.len().saturating_sub(3)..].join("\n")
}

/// Runs the harness to its end, or until `abort` holds a reason.
pub async fn run(mut adapter: Box<dyn Adapter>, input: RunInput, mut abort: watch::Receiver<AbortReason>, mut emit: impl FnMut(AgentEvent)) {
    let program = adapter.program();
    let launch = adapter.launch(&input);
    if let Some(session) = launch.session {
        emit(AgentEvent::Session(session));
    }
    let mut child = match command(adapter.as_ref(), launch.args, &input).spawn() {
        Ok(child) => child,
        Err(problem) => return emit(AgentEvent::Error(format!("{program} did not start: {problem}"))),
    };
    let group = child.id().map(Group);
    let complaint = tokio::spawn(complaint(child.stderr.take()));

    // Cut at newlines only: other line separators can stand inside a JSON text.
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).split(b'\n');
    let mut stopped = false;
    let mut explained = false;
    loop {
        let line = tokio::select! {
            line = lines.next_segment() => line,
            _ = abort.wait_for(Option::is_some), if !stopped => {
                stopped = true;
                if let Some(group) = group {
                    group.end();
                }
                continue;
            }
        };
        let Ok(Some(line)) = line else { break };
        if let Ok(line) = serde_json::from_slice::<Value>(&line) {
            adapter.read(&line, &mut |event| {
                explained |= matches!(event, AgentEvent::Error(_));
                emit(event);
            });
        }
    }

    let ending = child.wait().await;
    let complaint = complaint.await.unwrap_or_default();
    let fine = matches!(&ending, Ok(status) if status.success());
    if fine || stopped || explained {
        return;
    }
    emit(AgentEvent::Error(if complaint.is_empty() {
        let how = ending.map_or_else(|problem| problem.to_string(), |status| status.to_string());
        format!("{program} exited with {how}")
    } else {
        complaint
    }));
}
