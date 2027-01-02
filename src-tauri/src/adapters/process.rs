//! Reap the leader independently of its pipes. An inherited stdout in a grandchild
//! must never keep an adapter alive after the CLI exits.
use super::opencode_acp::AcpSpawnConfig;
use std::{
    collections::VecDeque,
    process::Stdio,
    sync::{Arc, Mutex},
};
use std::{io, process::ExitStatus, time::Duration};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::{
    process::{ChildStderr, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

tokio::task_local! {
    static TURN_LIFETIME: mpsc::Sender<()>;
}

/// Retain the runtime's active slot through process reaping even on early
/// protocol errors or unwinding, where dropping ManagedChild only requests kill.
pub(super) async fn run_reaped<T: Send + 'static>(
    turn: impl std::future::Future<Output = T> + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let (lifetime, mut reaped) = mpsc::channel(1);
    let result = tokio::spawn(TURN_LIFETIME.scope(lifetime, turn)).await;
    // The channel carries no messages. It closes with the last child waiter.
    reaped.recv().await;
    result
}

pub(super) fn adapter_command(spawn: &AcpSpawnConfig, stdin: Stdio) -> Command {
    let mut cmd = Command::new(&spawn.program);
    cmd.args(&spawn.args)
        .current_dir(&spawn.cwd)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .envs(spawn.env.iter().map(|(name, value)| (name, value)));
    cmd
}

pub(super) type StderrTail = Arc<Mutex<VecDeque<String>>>;

pub(super) fn capture_stderr(stderr: ChildStderr) -> StderrTail {
    const MAX_LINES: usize = 20;
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let writer = Arc::clone(&tail);
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut buffer) = writer.lock() {
                if buffer.len() >= MAX_LINES {
                    buffer.pop_front();
                }
                buffer.push_back(line);
            }
        }
    });
    tail
}

pub(super) fn read_stderr(buf: &Mutex<VecDeque<String>>) -> String {
    buf.lock()
        .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

#[cfg(unix)]
struct ProcessGroup(i32);

#[cfg(unix)]
impl ProcessGroup {
    fn signal(&self, sig: i32) {
        // The child was spawned as leader of a new group. Never signal our group.
        if self.0 > 1 {
            unsafe {
                libc::kill(-self.0, sig);
            }
        }
    }
}
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
    }
}

pub(super) struct ManagedChild {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    stop: Option<oneshot::Sender<i32>>,
    waiter: JoinHandle<io::Result<ExitStatus>>,
}

impl ManagedChild {
    pub fn spawn(cmd: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.kill_on_drop(true).spawn()?;
        #[cfg(unix)]
        let group = ProcessGroup(
            child
                .id()
                .ok_or_else(|| io::Error::other("missing child pid"))? as i32,
        );
        let (stop, request) = oneshot::channel::<i32>();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let lifetime = TURN_LIFETIME.try_with(Clone::clone).ok();
        let waiter = tokio::spawn(async move {
            let _lifetime = lifetime;
            #[cfg(unix)]
            let group = group;
            tokio::select! {
                res = child.wait() => res,
                signal = request => {
                    #[cfg(unix)]
                    if let Ok(sig) = signal {
                        group.signal(sig);
                        if let Ok(status) = tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                            return status;
                        }
                    }
                    #[cfg(not(unix))]
                    let _ = signal;
                    #[cfg(unix)]
                    group.signal(libc::SIGKILL);
                    let _ = child.start_kill();
                    child.wait().await
                }
            }
        });
        Ok(Self {
            stdin,
            stdout,
            stderr,
            stop: Some(stop),
            waiter,
        })
    }
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        (&mut self.waiter).await.map_err(io::Error::other)?
    }
    pub async fn finish_after_eof(
        &mut self,
        cancel: &mut tokio::sync::mpsc::Receiver<()>,
    ) -> Result<Option<ExitStatus>, String> {
        tokio::select! {
            status = self.wait() => status.map(Some).map_err(|e| format!("等待 CLI 退出失败: {e}")),
            _ = cancel.recv() => {
                let _ = self.kill().await;
                Ok(None)
            }
            _ = tokio::time::sleep(Duration::from_secs(3)) => {
                let _ = self.kill().await;
                Err("CLI 关闭输出后未退出".into())
            }
        }
    }

    pub async fn kill(&mut self) -> io::Result<ExitStatus> {
        self.stop.take();
        self.wait().await
    }
    #[cfg(unix)]
    pub async fn terminate(&mut self, sig: i32) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(sig);
        }
        let _ = self.wait().await;
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn dropped_child_is_reaped_before_turn_returns() {
    let pid = run_reaped(async {
        let mut child = ManagedChild::spawn(
            Command::new("/bin/sh")
                .args(["-c", "echo $$; exec sleep 30"])
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let pid = lines.next_line().await.unwrap().unwrap();
        // Simulate an early return without an explicit kill or wait.
        pid.parse::<i32>().unwrap()
    })
    .await
    .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}
