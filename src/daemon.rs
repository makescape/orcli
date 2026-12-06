//! `termorcharnessd --stdio` started by termorcli: one daemon per command for now, on termorcli's
//! own data folder, ended when termorcli closes its stdin.
use crate::client::{Client, CALL_LIMIT};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the daemon gets to exit by itself once its stdin is closed.
const EXIT_WAIT: Duration = Duration::from_secs(10);

/// How long a new daemon gets to say which RPC protocol it speaks; past it, it is refused.
pub const PROTOCOL_WAIT: Duration = Duration::from_secs(5);

/// How long the protocol check runs before the waiting is said (`on_wait`).
const WAIT_NOTICE: Duration = Duration::from_millis(300);

/// What the daemon pushes between answers, then the end of its output.
pub enum Incoming {
    Event(Value),
    /// The daemon closed its stdout: it exited, or was killed.
    Closed,
}

pub struct Daemon {
    /// Behind a lock so that `shutdown` ends it while calls in flight still hold the daemon.
    child: Mutex<Child>,
    client: Arc<Client>,
    log: PathBuf,
    data: PathBuf,
}

/// The lock a `termorcharnessd` holds on its data folder for its whole life
/// (`termorcharness-host`, `daemon/local.rs`, `LOCK`). A second daemon on the same folder
/// waits up to 15 s for it, longer than [`PROTOCOL_WAIT`], before it gives up.
const DATA_LOCK: &str = "termorcharnessd.lock";

/// Whether another process holds `data`'s daemon lock: another termorcli session, or a
/// harness, is running on that folder. Asked only once a start failed, so a lock held a
/// moment by a daemon that is exiting does not refuse a start that would have worked.
fn data_in_use(data: &Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .write(true)
        .open(data.join(DATA_LOCK))
    else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

impl Daemon {
    /// Starts `program` on `data` and checks its RPC protocol (`check`).
    pub fn start(
        program: &Path,
        data: &Path,
        on_incoming: impl FnMut(Incoming) + Send + 'static,
    ) -> Result<Self, String> {
        Self::start_waiting(program, data, on_incoming, PROTOCOL_WAIT, || {})
    }

    /// `start`, with `on_wait` called when the daemon is slow to say its protocol.
    pub fn start_waiting(
        program: &Path,
        data: &Path,
        on_incoming: impl FnMut(Incoming) + Send + 'static,
        limit: Duration,
        on_wait: impl FnOnce(),
    ) -> Result<Self, String> {
        let mut daemon = Self::spawn(program, data, on_incoming)?;
        daemon.check(program, limit, on_wait)?;
        Ok(daemon)
    }

    /// Starts `program` on `data`, unchecked; its log (stderr) goes to `termorcharnessd.log`
    /// there. Only the doctor calls it directly: it explains a daemon that stops at start
    /// before it checks the protocol.
    pub fn spawn(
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
        Ok(Self {
            child: Mutex::new(child),
            client,
            log,
            data: data.to_owned(),
        })
    }

    /// Refuses the daemon unless its `harness_status` announces termorcli's RPC protocol
    /// within `limit`: another protocol, none, or no answer stops termorcli before any
    /// other call. `on_wait` is called once the answer is late.
    pub fn check(
        &mut self,
        program: &Path,
        limit: Duration,
        on_wait: impl FnOnce(),
    ) -> Result<(), String> {
        let client = Arc::clone(&self.client);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(client.call("harness_status", Value::Null, limit));
        });
        let answer = rx.recv_timeout(WAIT_NOTICE).or_else(|_| {
            on_wait();
            rx.recv()
        });
        let answer = answer
            .unwrap_or_else(|_| Err(tr!("connection lost", "connexion perdue").to_owned()))
            .map_err(|error| self.with_log(error));
        match refused(answer, program) {
            Some(refusal) => {
                // Refused, or silent: killed now, never waited for as a daemon that may
                // still answer (`Drop` gives that one ten seconds).
                self.client.close();
                let child = self.child.get_mut().unwrap_or_else(|p| p.into_inner());
                let _ = child.kill();
                let _ = child.wait();
                if data_in_use(&self.data) {
                    let data = self.data.display();
                    return Err(trf!(
                        "the data folder {data} is already used by another termorcli session or \
                         harness: close it, or start this one with --data <another folder>",
                        "le dossier de données {data} est déjà utilisé par une autre session \
                         termorcli ou un autre harness : ferme-la, ou lance celle-ci avec \
                         --data <autre dossier>"
                    ));
                }
                Err(refusal)
            }
            None => Ok(()),
        }
    }

    /// The call `doctor` makes, answered within `limit` or given up.
    pub fn call_within(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        self.client
            .call(method, params, limit)
            .map_err(|error| self.with_log(error))
    }

    /// One call; a lost connection names the log, where the daemon says why it stopped
    /// (data already open by another harness, for one).
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.client
            .call(method, params, CALL_LIMIT)
            .map_err(|error| self.with_log(error))
    }

    /// One call on a thread of its own, answered on the receiver within `limit`: the caller
    /// never waits on the write either, which a daemon that stopped reading can hold. The
    /// thread keeps the connection, not the daemon, whose drop still ends it.
    pub fn call_detached(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> mpsc::Receiver<Result<Value, String>> {
        let (sender, answer) = mpsc::channel();
        let (client, method) = (self.client.clone(), method.to_owned());
        std::thread::spawn(move || {
            let _ = sender.send(client.call(&method, params, limit));
        });
        answer
    }

    /// A lost connection names the log.
    fn with_log(&self, error: String) -> String {
        match crate::client::is_lost(&error) {
            true => {
                let log = self.log.display();
                trf!("{error} (log: {log})", "{error} (journal : {log})")
            }
            false => error,
        }
    }
}

/// Why the daemon at `program` is refused, from its answer to `harness_status`: it
/// announces another RPC protocol than termorcli's, none, or did not answer.
fn refused(status: Result<Value, String>, program: &Path) -> Option<String> {
    let theirs = status
        .and_then(|status| crate::install::announced(&status["rpcProtocol"], "harness_status"));
    if theirs == Ok(u64::from(termorcharness_rpc::PROTOCOL_VERSION)) {
        return None;
    }
    let program = program.display();
    let harness = trf!("the harness {program}", "le harness {program}");
    Some(crate::install::protocol_refused(&harness, theirs))
}

/// The flag that makes `termorcharnessd` print its RPC protocol and exit, touching nothing.
const RPC_PROTOCOL_ARG: &str = "--rpc-protocol";

/// The data folder given to a candidate daemon: a path no folder can be created at (under
/// a device, not a folder). A daemon that knows `--rpc-protocol` never looks at it; one
/// older than the flag, which would start instead, fails to create it and exits, instead
/// of opening the user's real data.
///
/// On Windows, `\\.\NUL\termorcli-check`: absolute, in the Win32 device namespace (`\\.\`),
/// under the NUL device, which is no folder (Microsoft, "Naming Files, Paths, and
/// Namespaces": `\\.\` reaches devices directly, and NUL is a reserved device name).
/// Untested on Windows.
#[cfg(windows)]
const NO_DATA: &str = r"\\.\NUL\termorcli-check";
#[cfg(not(windows))]
const NO_DATA: &str = "/dev/null/termorcli-check";

/// Refuses `program` unless `program --rpc-protocol` prints termorcli's RPC protocol and
/// exits 0 within `limit`: another number, a failure (a daemon older than the flag), an
/// output that is no number, or no end in time (killed then) are refused alike.
pub fn check_program(program: &Path, limit: Duration) -> Result<(), String> {
    let shown = program.display();
    let mut command = Command::new(program);
    command
        .arg(RPC_PROTOCOL_ARG)
        .arg("--data")
        .arg(NO_DATA)
        .env("TERMORCHARNESS_DATA", NO_DATA)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // A group of its own on Unix: what it started (a helper still holding its output) is
    // killed with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .spawn()
        .map_err(|e| trf!("{shown}: {e}", "{shown} : {e}"))?;
    // Its output read apart, at most PROTOCOL_OUTPUT bytes, to its end.
    let (sender, read) = mpsc::channel();
    let stdout = child.stdout.take().expect("stdout is piped");
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let ended = std::io::Read::read_to_end(
            &mut std::io::Read::take(stdout, PROTOCOL_OUTPUT as u64 + 1),
            &mut out,
        )
        .is_ok();
        // When its output ended (or was cut), to compare with the deadline.
        let _ = sender.send((
            (ended && out.len() <= PROTOCOL_OUTPUT).then_some(out),
            Instant::now(),
        ));
    });
    let deadline = Instant::now() + limit;
    // Its end, seen before the deadline: the deadline is looked at first, never overshot.
    let status = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => std::thread::sleep(left.min(Duration::from_millis(20))),
            Err(_) => break None,
        }
    };
    // And the end of its output, which came before the deadline too.
    let out = status
        .and_then(|_| {
            read.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .ok()
        })
        .filter(|(_, at)| *at <= deadline)
        .map(|(out, _)| out);
    let theirs = match (status, out) {
        (Some(status), Some(out)) => {
            let out = String::from_utf8_lossy(out.as_deref().unwrap_or_default()).into_owned();
            match (status.success(), out.trim().parse::<u64>()) {
                (true, Ok(theirs)) => Ok(theirs),
                _ => Err(trf!(
                    "it does not answer {RPC_PROTOCOL_ARG}: update the harness package to a \
                     build that supports it",
                    "il ne répond pas à {RPC_PROTOCOL_ARG} : mets le paquet harness à jour \
                     vers une version qui le prend en charge"
                )),
            }
        }
        _ => {
            let seconds = limit.as_secs_f32();
            Err(trf!(
                "it did not answer {RPC_PROTOCOL_ARG} within {seconds} s",
                "il n’a pas répondu à {RPC_PROTOCOL_ARG} en {seconds} s"
            ))
        }
    };
    if theirs == Ok(u64::from(termorcharness_rpc::PROTOCOL_VERSION)) {
        return Ok(());
    }
    // Any refusal (another number, an output cut or wrong, no answer in time): nothing it
    // started is left running.
    kill_group(&mut child);
    let harness = trf!("the harness {shown}", "le harness {shown}");
    Err(crate::install::protocol_refused(&harness, theirs))
}

/// The most a candidate may print for `--rpc-protocol`: a number and its line end.
const PROTOCOL_OUTPUT: usize = 64;

/// Kills `child` and, on Unix, the group it leads: a helper it left holding its output
/// goes too. On Windows only the process itself (no job object here).
fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    {
        // `kill(2)` with a negative pid signals the whole group, from the C library std
        // already links (no crate, no `kill` command whose syntax differs between systems).
        extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        const SIGKILL: i32 = 9;
        if let Ok(group) = i32::try_from(child.id()) {
            // SAFETY: a plain system call on a group this process created; its result
            // (ESRCH once the group is gone) needs no handling.
            unsafe {
                kill(-group, SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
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

impl Daemon {
    /// Ends the daemon: its stdin closed, it gets `EXIT_WAIT` to exit, then it is killed.
    /// A write in progress holds the input: closing is tried again within that time, so a
    /// healthy write finishes and the daemon still exits by itself; one stuck on a daemon
    /// that no longer reads ends when the daemon is killed. Runs whoever still holds the
    /// daemon (a call in flight keeps it alive past termorcli's exit otherwise); again on
    /// drop, where it finds the process already gone.
    pub fn shutdown(&self) {
        let mut child = self.child.lock().unwrap_or_else(|p| p.into_inner());
        let deadline = Instant::now() + EXIT_WAIT;
        let mut closed = false;
        while Instant::now() < deadline {
            closed = closed || self.client.close();
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    /// How the process ended, once `shutdown` reaped it.
    #[cfg(test)]
    pub fn status(&self) -> Option<std::process::ExitStatus> {
        let mut child = self.child.lock().unwrap_or_else(|p| p.into_inner());
        child.try_wait().ok().flatten()
    }

    #[cfg(test)]
    pub fn id(&self) -> u32 {
        self.child.lock().unwrap_or_else(|p| p.into_inner()).id()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::i18n::{with, Lang};
    use serde_json::json;

    #[test]
    fn a_daemon_of_another_protocol_or_none_is_refused_with_both_versions() {
        let program = Path::new("termorcharnessd");
        let cli = env!("CARGO_PKG_VERSION");
        assert_eq!(refused(Ok(json!({ "rpcProtocol": 2 })), program), None);
        assert_eq!(
            refused(Ok(json!({ "rpcProtocol": 1 })), program),
            Some(format!(
                "le harness termorcharnessd parle le protocole RPC 1, ce termorcli ({cli}) le 2 : \
                 installe un paquet harness du protocole 2"
            ))
        );
        assert_eq!(
            with(Lang::En, || refused(
                Ok(json!({ "rpcProtocol": 3 })),
                program
            )),
            Some(format!(
                "the harness termorcharnessd speaks RPC protocol 3, this termorcli ({cli}) speaks \
                 2: update termorcli to a version of protocol 3"
            ))
        );
        assert_eq!(
            refused(Ok(json!({ "sandbox": "landlock" })), program),
            Some(format!(
                "le harness termorcharnessd n’a pas dit quel protocole RPC il parle \
                 (harness_status n’a pas de rpcProtocol), ce termorcli ({cli}) parle le 2 : \
                 installe un paquet harness du protocole 2"
            ))
        );
        assert_eq!(
            with(Lang::En, || refused(
                Ok(json!({ "rpcProtocol": "2" })),
                program
            )),
            Some(format!(
                "the harness termorcharnessd did not say which RPC protocol it speaks (its \
                 rpcProtocol is not a number), this termorcli ({cli}) speaks 2: install a harness \
                 package of protocol 2"
            ))
        );
        let error = refused(Err("méthode inconnue".into()), program).unwrap();
        assert!(
            error.contains("n’a pas dit quel protocole RPC il parle (méthode inconnue)"),
            "{error}"
        );
    }

    /// A fake `termorcharnessd`: a shell script that answers the first call with `answer`
    /// after `delay` seconds (`None`: never), then waits for its stdin to close. Unix only:
    /// the check itself is the same on Windows.
    #[cfg(unix)]
    fn fake_daemon(dir: &Path, delay: &str, answer: Option<&str>) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("termorcharnessd");
        let reply = match answer {
            Some(answer) => format!("read line\nsleep {delay}\nprintf '%s\\n' '{answer}'\n"),
            None => String::new(),
        };
        std::fs::write(&program, format!("#!/bin/sh\n{reply}cat >/dev/null\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_waits_for_a_write_in_progress_and_lets_the_daemon_exit_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (daemon, writing) = shell_daemon(
            dir.path(),
            "while [ ! -f \"$1/drain\" ]; do sleep 0.02; done\nexec cat >/dev/null\n",
        );
        let _writing = daemon.call_detached(
            "harness_status",
            json!({ "pad": "x".repeat(1 << 20) }),
            Duration::from_secs(30),
        );
        writing
            .recv_timeout(Duration::from_secs(5))
            .expect("the write reached the pipe");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // The rest of the write can drain once shutdown has locked the child.
                let deadline = Instant::now() + Duration::from_secs(5);
                while daemon.child.try_lock().is_ok() {
                    assert!(Instant::now() < deadline, "shutdown did not start");
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::fs::write(dir.path().join("drain"), b"").unwrap();
            });
            let started = Instant::now();
            daemon.shutdown();
            let waited = started.elapsed();
            assert!(waited < EXIT_WAIT, "{waited:?}");
        });
        let status = daemon.status().expect("the daemon ended");
        assert!(status.success(), "killed instead of exiting: {status:?}");
    }

    /// Reads one byte to signal that the caller has started writing, then runs `body`.
    #[cfg(unix)]
    pub(crate) fn shell_daemon(data: &Path, body: &str) -> (Daemon, mpsc::Receiver<()>) {
        let log = data.join("termorcharnessd.log");
        // Execute the installed shell so a concurrent fork cannot hold its program open
        // for writing and cause ETXTBSY.
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "dd bs=1 count=1 of=/dev/null 2>/dev/null || exit 1\n\
                 printf '%s\\n' '{{\"event\":true}}'\n{body}"
            ))
            .arg("fake-daemon")
            .arg(data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let client = Arc::new(Client::new(child.stdin.take().unwrap()));
        let output = child.stdout.take().unwrap();
        let (started, writing) = mpsc::channel();
        let reader = Arc::clone(&client);
        std::thread::spawn(move || {
            reader.read(output, |_| {
                let _ = started.send(());
            });
        });
        let daemon = Daemon {
            child: Mutex::new(child),
            client,
            log,
            data: data.to_owned(),
        };
        (daemon, writing)
    }

    /// A fake `termorcharnessd` of `script` (a shell script body), in `dir`.
    #[cfg(unix)]
    pub(crate) fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("termorcharnessd");
        std::fs::write(&program, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// `check_program` again while another test's fork may still hold the script open
    /// for writing (`Text file busy`).
    #[cfg(unix)]
    fn check_fake(program: &Path, limit: Duration) -> Result<(), String> {
        for _ in 0..50 {
            match check_program(program, limit) {
                Err(error) if error.contains("Text file busy") => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                other => return other,
            }
        }
        panic!("{} stays busy", program.display())
    }

    #[cfg(unix)]
    #[test]
    fn a_candidate_daemon_is_asked_its_protocol_by_flag() {
        let cli = env!("CARGO_PKG_VERSION");
        // Protocol 2: accepted.
        let dir = tempfile::tempdir().unwrap();
        let v2 = script(
            dir.path(),
            "[ \"$1\" = --rpc-protocol ] && { echo 2; exit 0; }\nexit 3\n",
        );
        assert_eq!(check_fake(&v2, PROTOCOL_WAIT), Ok(()));
        // A daemon of protocol 1 does not know the flag: refused.
        let dir = tempfile::tempdir().unwrap();
        let v1 = script(
            dir.path(),
            "echo \"termorcharnessd : option inconnue : $1\" >&2\nexit 1\n",
        );
        assert_eq!(
            check_fake(&v1, PROTOCOL_WAIT),
            Err(format!(
                "le harness {} n’a pas dit quel protocole RPC il parle (il ne répond pas à \
                 --rpc-protocol : mets le paquet harness à jour vers une version qui le prend \
                 en charge), ce termorcli ({cli}) parle le 2 : installe un paquet harness du \
                 protocole 2",
                v1.display()
            ))
        );
        // One older than the flag that ignores it and starts as a daemon would, on its
        // default data (`real-data` beside it) unless told otherwise: it is given a data
        // folder that cannot be made, fails on it, and writes nothing anywhere.
        let dir = tempfile::tempdir().unwrap();
        let starts = script(
            dir.path(),
            "data=\"$TERMORCHARNESS_DATA\"\n\
             while [ $# -gt 0 ]; do [ \"$1\" = --data ] && data=\"$2\"; shift; done\n\
             [ -n \"$data\" ] || data=\"$(dirname \"$0\")/real-data\"\n\
             mkdir -p \"$data\" && echo marker > \"$data/marker\" && sleep 60\n\
             exit 1\n",
        );
        let error = check_fake(&starts, PROTOCOL_WAIT).unwrap_err();
        assert!(
            error.contains("il ne répond pas à --rpc-protocol"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "only the script itself"
        );
        assert!(!Path::new(NO_DATA).exists());
        // Another number, and an output that is no number.
        let dir = tempfile::tempdir().unwrap();
        let v3 = script(dir.path(), "echo 3\n");
        let error = check_fake(&v3, PROTOCOL_WAIT).unwrap_err();
        assert!(error.contains("parle le protocole RPC 3"), "{error}");
        let dir = tempfile::tempdir().unwrap();
        let noise = script(dir.path(), "echo protocole\n");
        let error = check_fake(&noise, PROTOCOL_WAIT).unwrap_err();
        assert!(
            error.contains("il ne répond pas à --rpc-protocol"),
            "{error}"
        );
    }

    /// Whether `pid` is gone, or a zombie (state `Z` in `/proc/<pid>/stat`; `ps` where
    /// there is no `/proc`, as on macOS).
    #[cfg(unix)]
    fn dead_or_zombie(pid: &str) -> bool {
        if Path::new("/proc/self/stat").exists() {
            return match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                // The state follows the command name, which ends at the last `)`.
                Ok(stat) => stat
                    .rsplit_once(')')
                    .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
                Err(_) => true,
            };
        }
        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        state.trim().is_empty() || state.trim_start().starts_with('Z')
    }

    #[cfg(unix)]
    #[test]
    fn a_candidate_must_end_its_output_in_time_and_keep_it_short() {
        // It prints 2 and exits 0, but a helper it started keeps its output open: refused
        // within the limit, and the helper killed with its group.
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("helper.pid");
        let wrapper = script(
            dir.path(),
            &format!(
                "echo 2\nsleep 60 &\necho $! > '{}'\nexit 0\n",
                helper.display()
            ),
        );
        let started = Instant::now();
        let error = check_fake(&wrapper, Duration::from_millis(500)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(
            error.contains("il n’a pas répondu à --rpc-protocol"),
            "{error}"
        );
        let pid = std::fs::read_to_string(&helper).unwrap();
        // Killed, it may stay a moment as a zombie its new parent has not reaped yet: dead
        // or a zombie, within a bounded wait.
        let waited = Instant::now();
        while !dead_or_zombie(pid.trim()) && waited.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            dead_or_zombie(pid.trim()),
            "the helper {} still runs",
            pid.trim()
        );
        // An output longer than a number, then an exit, while a helper still holds the
        // output: refused on the cap, and the helper killed with its group too.
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("helper.pid");
        let long = script(
            dir.path(),
            &format!(
                "sleep 60 &\necho $! > '{}'\necho 2\nhead -c 1000 /dev/zero\nexit 0\n",
                helper.display()
            ),
        );
        let error = check_fake(&long, PROTOCOL_WAIT).unwrap_err();
        assert!(
            error.contains("il ne répond pas à --rpc-protocol"),
            "{error}"
        );
        let pid = std::fs::read_to_string(&helper).unwrap();
        let waited = Instant::now();
        while !dead_or_zombie(pid.trim()) && waited.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            dead_or_zombie(pid.trim()),
            "the helper {} still runs",
            pid.trim()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_mute_candidate_is_killed_and_refused_in_time() {
        let dir = tempfile::tempdir().unwrap();
        let mute = script(dir.path(), "exec sleep 60\n");
        let started = Instant::now();
        let error = check_fake(&mute, Duration::from_millis(500)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(
            error.contains("il n’a pas répondu à --rpc-protocol en 0.5 s"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_daemon_that_ignores_the_end_of_its_input_is_killed_at_once_on_refusal() {
        let dir = tempfile::tempdir().unwrap();
        // Never reads its input, so its end does not stop it: only a kill does.
        let program = script(dir.path(), "exec sleep 60\n");
        let started = Instant::now();
        let error = start_fake(
            &program,
            &dir.path().join("data"),
            Duration::from_millis(500),
            || {},
        )
        .err()
        .unwrap();
        assert!(error.contains("n’a pas répondu"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    /// `start_waiting` on a fake daemon, again while another test's fork may still hold the
    /// script open for writing (`Text file busy`).
    #[cfg(unix)]
    pub(crate) fn start_fake(
        program: &Path,
        data: &Path,
        limit: Duration,
        on_wait: impl FnOnce() + Clone,
    ) -> Result<Daemon, String> {
        for _ in 0..50 {
            match Daemon::start_waiting(program, data, |_| {}, limit, on_wait.clone()) {
                Err(error) if error.contains("Text file busy") => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                other => return other,
            }
        }
        panic!("{} stays busy", program.display())
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_daemon_is_waited_for_and_said_then_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_daemon(
            dir.path(),
            "1",
            Some(r#"{"id":1,"result":{"rpcProtocol":2}}"#),
        );
        let waited = std::sync::atomic::AtomicBool::new(false);
        let daemon = start_fake(&program, &dir.path().join("data"), PROTOCOL_WAIT, || {
            waited.store(true, std::sync::atomic::Ordering::SeqCst)
        });
        assert!(daemon.is_ok());
        assert!(waited.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[cfg(unix)]
    #[test]
    fn a_mute_daemon_is_refused_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_daemon(dir.path(), "0", None);
        let started = Instant::now();
        let error = start_fake(
            &program,
            &dir.path().join("data"),
            Duration::from_millis(500),
            || {},
        )
        .err()
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            error.contains("n’a pas dit quel protocole RPC il parle (le daemon termorcharnessd n’a pas répondu)"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_mute_daemon_on_a_data_folder_in_use_is_refused_saying_so() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_daemon(dir.path(), "0", None);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let held = std::fs::File::create(data.join(DATA_LOCK)).unwrap();
        held.lock().unwrap();
        let error = start_fake(&program, &data, Duration::from_millis(500), || {})
            .err()
            .unwrap();
        assert!(
            error.contains("est déjà utilisé par une autre session termorcli"),
            "{error}"
        );
        drop(held);
        let error = start_fake(&program, &data, Duration::from_millis(500), || {})
            .err()
            .unwrap();
        assert!(error.contains("n’a pas dit quel protocole RPC"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_daemon_of_protocol_1_is_refused_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_daemon(
            dir.path(),
            "0",
            Some(r#"{"id":1,"result":{"rpcProtocol":1}}"#),
        );
        let error = start_fake(&program, &dir.path().join("data"), PROTOCOL_WAIT, || {})
            .err()
            .unwrap();
        assert!(error.contains("parle le protocole RPC 1"), "{error}");
    }
}
