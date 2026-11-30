//! `codeharnessd --stdio` started by codecli: one daemon per command for now, on codecli's
//! own data folder, ended when codecli closes its stdin.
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
    /// Starts `program` on `data`; its log (stderr) goes to `codeharnessd.log` there.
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
        let log = data.join("codeharnessd.log");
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
        let client = Arc::new(Client::new(input));
        let reader = Arc::clone(&client);
        std::thread::spawn(move || {
            reader.read(output, |event| on_incoming(Incoming::Event(event)));
            on_incoming(Incoming::Closed);
        });
        Ok(Self { child, client, log })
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
