use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::{Error, Result};

/// 终端会话的输出事件。`Data` 为原始字节块（可能是被截断的 UTF-8 序列），`Closed` 表示会话已结束。
#[derive(Debug, Clone)]
pub enum TerminalEvent {
    Data(Vec<u8>),
    Closed,
}

/// 启动一个终端进程所需的规格。所有参数都以数组形式传入，不经过 shell 字符串拼接。
#[derive(Debug, Clone)]
pub struct TerminalSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// 额外注入子进程的环境变量（例如 SSH_ASKPASS 相关变量）。
    pub env: Vec<(String, String)>,
}

impl TerminalSpec {
    /// 本地登录 shell（`$SHELL -l`），加载用户的 profile。
    pub fn local(cwd: Option<PathBuf>) -> Self {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        Self {
            program: shell,
            args: vec!["-l".into()],
            cwd,
            env: Vec::new(),
        }
    }

    /// 通过系统 `ssh` 客户端建立远程终端（支持 ~/.ssh/config、密钥与 ssh-agent）。
    ///
    /// host / user / identity 都做了字符白名单校验，且拒绝以 `-` 开头的值，防止被解释成 ssh 选项。
    pub fn ssh(
        host: &str,
        user: Option<&str>,
        port: u16,
        identity: Option<&str>,
        cwd: Option<PathBuf>,
    ) -> Result<Self> {
        Self::ssh_inner(host, user, port, identity, cwd, &[])
    }

    /// 使用 `SSH_ASKPASS` 提供密码的 SSH 规格。
    ///
    /// 设置 `SSH_ASKPASS_REQUIRE=force` 让 ssh 强制通过 `askpass_program` 读取密码（而不是在终端里提示），
    /// 并通过 `DEVPAD_ASKPASS_CONN` 告知 askpass 程序去取哪条连接的密码，
    /// `DEVPAD_ASKPASS_SECRETS` 告知密码文件的位置。
    /// 同时加上 `StrictHostKeyChecking=accept-new`（避免首次连接的主机确认弹窗走 askpass）
    /// 和 `NumberOfPasswordPrompts=1`（密码错误时不反复重试）。
    #[allow(clippy::too_many_arguments)]
    pub fn ssh_with_askpass(
        host: &str,
        user: Option<&str>,
        port: u16,
        identity: Option<&str>,
        cwd: Option<PathBuf>,
        askpass_program: &Path,
        conn_id: &str,
        secrets_file: &Path,
    ) -> Result<Self> {
        let mut spec = Self::ssh_inner(
            host,
            user,
            port,
            identity,
            cwd,
            &[
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "NumberOfPasswordPrompts=1",
            ],
        )?;
        spec.env.push((
            "SSH_ASKPASS".into(),
            askpass_program.to_string_lossy().into_owned(),
        ));
        spec.env
            .push(("SSH_ASKPASS_REQUIRE".into(), "force".into()));
        spec.env
            .push(("DEVPAD_ASKPASS_CONN".into(), conn_id.to_string()));
        spec.env.push((
            "DEVPAD_ASKPASS_SECRETS".into(),
            secrets_file.to_string_lossy().into_owned(),
        ));
        Ok(spec)
    }

    fn ssh_inner(
        host: &str,
        user: Option<&str>,
        port: u16,
        identity: Option<&str>,
        cwd: Option<PathBuf>,
        extra_opts: &[&str],
    ) -> Result<Self> {
        let (host, user, identity) = validate_ssh_target(host, user, identity)?;

        let mut args = vec!["-t".to_string()];
        if port != 0 && port != 22 {
            args.push("-p".into());
            args.push(port.to_string());
        }
        if let Some(id) = identity {
            args.push("-i".into());
            args.push(id);
        }
        for opt in extra_opts {
            args.push((*opt).to_string());
        }
        let target = match user {
            Some(user) => format!("{user}@{host}"),
            None => host,
        };
        args.push(target);

        Ok(Self {
            program: "ssh".into(),
            args,
            cwd,
            env: Vec::new(),
        })
    }
}

/// 校验并规范化 SSH 连接参数（主机、用户名、身份文件），供 `ssh` 终端与 `sftp` 文件传输共用。
///
/// 拒绝空主机、以 `-` 开头的值（防止被解释成命令行选项）以及包含空白 / 控制字符的值。
/// 返回 `(host, user, identity)`，空字符串的 user / identity 归一化为 `None`。
pub fn validate_ssh_target(
    host: &str,
    user: Option<&str>,
    identity: Option<&str>,
) -> Result<(String, Option<String>, Option<String>)> {
    let host = host.trim();
    let host_ok = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%')
        });
    if !host_ok {
        return Err(Error::Terminal(format!("非法主机名: {host}")));
    }

    let user = match user.map(str::trim).filter(|s| !s.is_empty()) {
        Some(user) => {
            let user_ok = !user.starts_with('-')
                && user
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
            if !user_ok {
                return Err(Error::Terminal(format!("非法用户名: {user}")));
            }
            Some(user.to_string())
        }
        None => None,
    };

    let identity = match identity.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            if id.starts_with('-') || id.chars().any(char::is_control) {
                return Err(Error::Terminal(format!("非法身份文件路径: {id}")));
            }
            Some(id.to_string())
        }
        None => None,
    };

    Ok((host.to_string(), user, identity))
}

/// 判断 ssh 传给 askpass 程序的提示是否在索要密码。
///
/// `prompt_hint` 是 OpenSSH 通过 `SSH_ASKPASS_PROMPT` 传入的提示：
/// 值为 `confirm` 表示权限确认（例如主机指纹确认），此时绝不能自动应答。
/// 只有密码 / 口令提示才返回已保存的密码；键盘交互的一次性验证码等提示会返回 false，
/// 避免把密码当成验证码提交。
pub fn askpass_wants_password(prompt: &str, prompt_hint: Option<&str>) -> bool {
    if prompt_hint == Some("confirm") {
        return false;
    }
    let lower = prompt.to_lowercase();
    if lower.contains("verification code")
        || lower.contains("one-time")
        || lower.contains("otp")
        || lower.contains("token")
    {
        return false;
    }
    lower.contains("password") || lower.contains("passphrase") || prompt.contains("密码")
}

/// 一个运行中的终端会话：PTY 主端 + 子进程句柄。
pub struct Terminal {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    closed: AtomicBool,
}

impl Terminal {
    /// 启动终端。`on_event` 在独立读取线程中被调用，闭包内不要做耗时操作。
    pub fn spawn(
        spec: &TerminalSpec,
        cols: u16,
        rows: u16,
        mut on_event: impl FnMut(TerminalEvent) + Send + 'static,
    ) -> Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| Error::Terminal(format!("创建 PTY 失败: {e}")))?;

        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        if let Some(cwd) = &spec.cwd {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| Error::Terminal(format!("启动 {} 失败: {e}", spec.program)))?;
        // 关闭 slave 端：否则子进程退出后 master 读不到 EOF。
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| Error::Terminal(format!("获取 PTY 读端失败: {e}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| Error::Terminal(format!("获取 PTY 写端失败: {e}")))?;

        std::thread::Builder::new()
            .name("devpad-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => on_event(TerminalEvent::Data(buf[..n].to_vec())),
                    }
                }
                on_event(TerminalEvent::Closed);
            })
            .map_err(|e| Error::Terminal(format!("启动读取线程失败: {e}")))?;

        Ok(Self {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            closed: AtomicBool::new(false),
        })
    }

    pub fn write(&self, data: &[u8]) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| Error::Terminal("写端锁已中毒".into()))?;
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let master = self
            .master
            .lock()
            .map_err(|_| Error::Terminal("主端锁已中毒".into()))?;
        master
            .resize(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| Error::Terminal(format!("调整终端大小失败: {e}")))
    }

    /// 终止子进程。可重复调用。
    pub fn kill(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let mut child = self
            .child
            .lock()
            .map_err(|_| Error::Terminal("子进程锁已中毒".into()))?;
        child
            .kill()
            .map_err(|e| Error::Terminal(format!("结束终端进程失败: {e}")))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.kill();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    fn collect_until(rx: &mpsc::Receiver<Vec<u8>>, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        let mut acc = Vec::new();
        while Instant::now() < deadline {
            if String::from_utf8_lossy(&acc).contains(needle) {
                break;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(chunk) => acc.extend(chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        String::from_utf8_lossy(&acc).into_owned()
    }

    #[test]
    fn spawns_command_and_streams_output() {
        let (tx, rx) = mpsc::channel();
        let spec = TerminalSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "printf 'hello-pty'".into()],
            cwd: None,
            env: Vec::new(),
        };
        let term = Terminal::spawn(&spec, 80, 24, move |ev| {
            if let TerminalEvent::Data(bytes) = ev {
                let _ = tx.send(bytes);
            }
        })
        .unwrap();
        let out = collect_until(&rx, "hello-pty", Duration::from_secs(5));
        assert!(out.contains("hello-pty"), "未读到预期输出: {out:?}");
        drop(term);
    }

    #[test]
    fn interactive_shell_accepts_input_and_resize() {
        let (tx, rx) = mpsc::channel();
        let spec = TerminalSpec {
            program: "/bin/sh".into(),
            args: vec![],
            cwd: None,
            env: Vec::new(),
        };
        let term = Terminal::spawn(&spec, 80, 24, move |ev| {
            if let TerminalEvent::Data(bytes) = ev {
                let _ = tx.send(bytes);
            }
        })
        .unwrap();
        term.write(b"printf 'WRITTEN_%s\\n' OK\n").unwrap();
        let out = collect_until(&rx, "WRITTEN_OK", Duration::from_secs(5));
        assert!(out.contains("WRITTEN_OK"), "未读到预期输出: {out:?}");
        term.resize(100, 30).unwrap();
        term.kill().unwrap();
    }

    #[test]
    fn ssh_spec_builds_safe_args() {
        let spec = TerminalSpec::ssh(
            "example.com",
            Some("alice"),
            2222,
            Some("/home/alice/.ssh/id_ed25519"),
            None,
        )
        .unwrap();
        assert_eq!(spec.program, "ssh");
        assert_eq!(
            spec.args,
            vec![
                "-t",
                "-p",
                "2222",
                "-i",
                "/home/alice/.ssh/id_ed25519",
                "alice@example.com"
            ]
        );

        let spec = TerminalSpec::ssh("example.com", None, 22, None, None).unwrap();
        assert_eq!(spec.args, vec!["-t", "example.com"]);
    }

    #[test]
    fn ssh_with_askpass_injects_env_and_safe_options() {
        let spec = TerminalSpec::ssh_with_askpass(
            "example.com",
            Some("alice"),
            2222,
            None,
            None,
            Path::new("/opt/devpad/devpad-app"),
            "conn-1",
            Path::new("/tmp/devpad/secrets.json"),
        )
        .unwrap();
        assert_eq!(spec.program, "ssh");
        assert_eq!(
            spec.args,
            vec![
                "-t",
                "-p",
                "2222",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "NumberOfPasswordPrompts=1",
                "alice@example.com"
            ]
        );
        let env = |name: &str| {
            spec.env
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(env("SSH_ASKPASS"), Some("/opt/devpad/devpad-app"));
        assert_eq!(env("SSH_ASKPASS_REQUIRE"), Some("force"));
        assert_eq!(env("DEVPAD_ASKPASS_CONN"), Some("conn-1"));
        assert_eq!(
            env("DEVPAD_ASKPASS_SECRETS"),
            Some("/tmp/devpad/secrets.json")
        );

        // 选项注入校验同样生效
        assert!(
            TerminalSpec::ssh_with_askpass(
                "-oProxyCommand=evil",
                None,
                22,
                None,
                None,
                Path::new("/bin/true"),
                "c",
                Path::new("/tmp/devpad/secrets.json"),
            )
            .is_err()
        );
    }

    #[test]
    fn askpass_prompt_filter_only_accepts_password_prompts() {
        assert!(askpass_wants_password(
            "alice@example.com's password: ",
            None
        ));
        assert!(askpass_wants_password("Password:", None));
        assert!(askpass_wants_password(
            "Enter passphrase for key '/x':",
            None
        ));
        assert!(askpass_wants_password("请输入密码：", None));
        // 主机确认提示不能自动应答
        assert!(!askpass_wants_password(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
            Some("confirm")
        ));
        // 一次性验证码 / token 提示不提交密码
        assert!(!askpass_wants_password("Verification code: ", None));
        assert!(!askpass_wants_password("One-time password: ", None));
        assert!(!askpass_wants_password("Enter OTP token: ", None));
    }

    #[test]
    fn ssh_spec_rejects_option_injection() {
        assert!(TerminalSpec::ssh("-oProxyCommand=evil", None, 22, None, None).is_err());
        assert!(TerminalSpec::ssh("host", Some("-oProxyCommand=evil"), 22, None, None).is_err());
        assert!(TerminalSpec::ssh("host", None, 22, Some("-oProxyCommand=evil"), None).is_err());
        assert!(TerminalSpec::ssh("host name", None, 22, None, None).is_err());
        assert!(TerminalSpec::ssh("", None, 22, None, None).is_err());
    }
}
