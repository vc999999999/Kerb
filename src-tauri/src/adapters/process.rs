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
    sync::oneshot,
    task::JoinHandle,
};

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
        let waiter = tokio::spawn(async move {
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
                    child.start_kill()?;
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
