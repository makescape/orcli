//! `termorcharnessd --stdio` started by termorcli: one daemon per command for now, on termorcli's
//! own data folder, ended when termorcli closes its stdin.
use crate::client::{Client, CALL_LIMIT};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the daemon gets to exit by itself once its stdin is closed.
const EXIT_WAIT: Duration = Duration::from_secs(10);

/// What the daemon pushes between answers, then the end of its output.
pub enum Incoming {
    Event(Value),
    /// The daemon closed its stdout: it exited, or was killed.
    Closed,
}

pub struct Daemon {
    child: Child,
    client: Arc<Client>,
    log: PathBuf,
}

impl Daemon {
    /// Starts `program` on `data`; its log (stderr) goes to `termorcharnessd.log` there.
    pub fn start(
        program: &Path,
        data: &Path,
        mut on_incoming: impl FnMut(Incoming) + Send + 'static,
    ) -> Result<Self, String> {
        let failed = |path: &Path, e: std::io::Error| {
            let path = path.display();
            trf!("{path}: {e}", "{path} : {e}")
        };
        std::fs::create_dir_all(data).map_err(|e| failed(data, e))?;
        let log = data.join("termorcharnessd.log");
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| failed(&log, e))?;
        let mut child = Command::new(program)
            .arg("--stdio")
            .arg("--data")
            .arg(data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .map_err(|e| failed(program, e))?;
        let input = child.stdin.take().expect("stdin is piped");
        let output = child.stdout.take().expect("stdout is piped");
        let client = Arc::new(Client::traced(input, crate::trace::active()));
        let reader = Arc::clone(&client);
        std::thread::spawn(move || {
            reader.read(output, |event| on_incoming(Incoming::Event(event)));
            on_incoming(Incoming::Closed);
        });
        let daemon = Self { child, client, log };
        // A daemon of another protocol is refused before any other call. One that does not
        // answer is left to the caller: the doctor explains a daemon that stopped at start.
        if let Ok(status) = daemon.call("harness_status", Value::Null) {
            if let Some(refused) = refused(&status, program) {
                return Err(refused);
            }
        }
        Ok(daemon)
    }

    /// One call; a lost connection names the log, where the daemon says why it stopped
    /// (data already open by another harness, for one).
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.client
            .call(method, params, CALL_LIMIT)
            .map_err(|error| match crate::client::is_lost(&error) {
                true => {
                    let log = self.log.display();
                    trf!("{error} (log: {log})", "{error} (journal : {log})")
                }
                false => error,
            })
    }
}

/// Why the daemon at `program` is refused, when its `harness_status` announces another
/// RPC protocol than termorcli's.
fn refused(status: &Value, program: &Path) -> Option<String> {
    let theirs = status["rpcProtocol"].as_u64()?;
    if theirs == u64::from(termorcharness_rpc::PROTOCOL_VERSION) {
        return None;
    }
    let program = program.display();
    let harness = trf!("the harness {program}", "le harness {program}");
    Some(crate::install::protocol_refused(&harness, theirs))
}

/// The last lines of the daemon's log in `data`: where it says why it stopped.
pub fn log_tail(data: &Path, lines: usize) -> Vec<String> {
    let text = std::fs::read(data.join("termorcharnessd.log")).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    kept[kept.len().saturating_sub(lines)..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.client.close();
        let deadline = Instant::now() + EXIT_WAIT;
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with, Lang};
    use serde_json::json;

    #[test]
    fn a_daemon_of_another_protocol_is_refused_with_both_versions() {
        let program = Path::new("termorcharnessd");
        let cli = env!("CARGO_PKG_VERSION");
        assert_eq!(refused(&json!({ "rpcProtocol": 2 }), program), None);
        assert_eq!(refused(&json!({ "sandbox": "landlock" }), program), None);
        assert_eq!(
            refused(&json!({ "rpcProtocol": 1 }), program),
            Some(format!(
                "le harness termorcharnessd parle le protocole RPC 1, ce termorcli ({cli}) le 2 : \
                 installe un paquet harness du protocole 2"
            ))
        );
        assert_eq!(
            with(Lang::En, || refused(&json!({ "rpcProtocol": 3 }), program)),
            Some(format!(
                "the harness termorcharnessd speaks RPC protocol 3, this termorcli ({cli}) speaks \
                 2: update termorcli to a version of protocol 3"
            ))
        );
    }
}
