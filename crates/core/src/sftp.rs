//! 通过系统 `sftp` 客户端实现远程文件浏览、上传与下载。
//!
//! 与终端一致，直接调用系统自带的 `sftp`（复用同一套主机 / 用户名校验与
//! `SSH_ASKPASS` 密码注入），不引入额外的 SSH 依赖。每条操作都把命令写进批处理脚本、
//! 经 stdin 交给 `sftp -b -`，不经过 shell；路径参数统一加双引号转义，并拒绝换行等
//! 控制字符，避免批处理脚本注入。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::terminal::validate_ssh_target;
use crate::{Error, Result};

const CONNECT_TIMEOUT_SECS: u32 = 10;

/// SFTP 连接目标。
#[derive(Debug, Clone)]
pub struct SftpTarget {
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub identity: Option<String>,
}

/// 已保存密码的连接通过 `SSH_ASKPASS` 自动提供密码（与终端登录共用同一机制）。
#[derive(Debug, Clone)]
pub struct SftpAuth {
    pub askpass_program: PathBuf,
    pub conn_id: String,
    pub secrets_file: PathBuf,
}

/// 远程目录条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// `ls -l` 的时间列原文（如 `Dec 17 12:02`），仅用于展示。
    pub modified: String,
}

/// 远程目录列表结果：`path` 是服务端确认后的绝对路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpListing {
    pub path: String,
    pub entries: Vec<SftpEntry>,
}

/// 一次 sftp 调用的启动参数：程序、命令行参数与环境变量。
type CommandSpec = (String, Vec<String>, Vec<(String, String)>);

/// 一次 sftp 调用所需的上下文。`local_server` 仅供测试：传入本地 `sftp-server`
/// 可执行文件时以 `sftp -D` 直连本地文件系统，跳过 ssh。
struct Runner<'a> {
    target: &'a SftpTarget,
    auth: Option<&'a SftpAuth>,
    local_server: Option<&'a Path>,
}

impl Runner<'_> {
    fn command(&self) -> Result<CommandSpec> {
        let target = self.target;
        let (host, user, identity) = validate_ssh_target(
            &target.host,
            target.user.as_deref(),
            target.identity.as_deref(),
        )?;

        let mut args: Vec<String> = Vec::new();
        // `sftp -b` 会向底层 ssh 追加 `-obatchmode yes`（即 BatchMode=yes），而
        // BatchMode=yes 会禁用 password / keyboard-interactive 认证——即使设置了
        // SSH_ASKPASS 也不会用密码，导致已保存密码的连接报 Permission denied。
        // ssh 的 -o 选项是“先出现的生效”，所以必须在 -b 之前传入 BatchMode=no 才能覆盖。
        if self.local_server.is_none() && self.auth.is_some() {
            args.extend(["-o".into(), "BatchMode=no".into()]);
        }
        args.extend(["-b".into(), "-".into()]);
        if let Some(server) = self.local_server {
            args.push("-D".into());
            args.push(server.to_string_lossy().into_owned());
        } else {
            if target.port != 0 && target.port != 22 {
                args.push("-P".into());
                args.push(target.port.to_string());
            }
            if let Some(id) = identity {
                args.push("-i".into());
                args.push(id);
            }
            args.extend([
                "-o".into(),
                "StrictHostKeyChecking=accept-new".into(),
                "-o".into(),
                "NumberOfPasswordPrompts=1".into(),
                "-o".into(),
                format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"),
            ]);
            // 没有已保存密码时无人应答交互提示：禁止 ssh 等待输入（密钥需由 ssh-agent 提供），
            // 否则失败会立即返回而不是挂起
            if self.auth.is_none() {
                args.extend(["-o".into(), "BatchMode=yes".into()]);
            }
        }
        args.push(match user {
            Some(user) => format!("{user}@{host}"),
            None => host,
        });

        let mut env: Vec<(String, String)> = Vec::new();
        if let Some(auth) = self.auth {
            env.push((
                "SSH_ASKPASS".into(),
                auth.askpass_program.to_string_lossy().into_owned(),
            ));
            env.push(("SSH_ASKPASS_REQUIRE".into(), "force".into()));
            env.push(("DEVPAD_ASKPASS_CONN".into(), auth.conn_id.clone()));
            env.push((
                "DEVPAD_ASKPASS_SECRETS".into(),
                auth.secrets_file.to_string_lossy().into_owned(),
            ));
        }
        Ok(("sftp".into(), args, env))
    }

    /// 执行批处理脚本，返回 stdout 的各行。失败时把 stderr（去掉主机指纹警告）作为错误信息。
    fn run(&self, batch: &str) -> Result<Vec<String>> {
        let (program, args, env) = self.command()?;
        run_process(&program, &args, &env, batch)
    }
}

fn run_process(
    program: &str,
    args: &[String],
    env: &[(String, String)],
    batch: &str,
) -> Result<Vec<String>> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Other(format!("启动 {program} 失败: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(batch.as_bytes())
            .map_err(|e| Error::Other(format!("写入 sftp 批处理失败: {e}")))?;
        // stdin 在此处关闭，sftp 读到 EOF 后依次执行命令并退出
    }
    let output = child
        .wait_with_output()
        .map_err(|e| Error::Other(format!("等待 {program} 失败: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(Error::Other(format_sftp_error(
            &stdout,
            &stderr,
            output.status.code(),
        )));
    }
    Ok(stdout.lines().map(str::to_string).collect())
}

fn format_sftp_error(stdout: &str, stderr: &str, code: Option<i32>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for line in stderr.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // 首次连接时 accept-new 会打印指纹警告，不是错误
        if line.starts_with("Warning: Permanently added") {
            continue;
        }
        parts.push(line.to_string());
    }
    if parts.is_empty() {
        for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if line.starts_with("sftp>") {
                continue;
            }
            parts.push(line.to_string());
        }
    }
    if parts.is_empty() {
        parts.push(match code {
            Some(c) => format!("sftp 执行失败（退出码 {c}）"),
            None => "sftp 执行失败".into(),
        });
    }
    format!("远程操作失败: {}", parts.join("；"))
}

/// 把路径包成 sftp 批处理可识别的双引号参数。
///
/// sftp 的批处理按行解析，因此拒绝换行 / 回车 / 制表符等控制字符，防止脚本注入；
/// 反斜杠与双引号按 sftp 的参数解析规则转义。
fn quote_arg(value: &str) -> Result<String> {
    if value.is_empty() {
        return Err(Error::Other("路径不能为空".into()));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::Other("路径包含换行或控制字符，暂不支持".into()));
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

fn validate_remote_path(path: &str) -> Result<&str> {
    if path.is_empty() {
        return Err(Error::Other("远程路径不能为空".into()));
    }
    if path.chars().any(char::is_control) {
        return Err(Error::Other("远程路径包含换行或控制字符".into()));
    }
    Ok(path)
}

fn join_remote(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir == "/" {
        format!("/{name}")
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// 解析一行 `ls -l` 输出。
///
/// OpenSSH sftp 的格式为：权限 链接数 属主 属组 大小 月 日 时间/年份 名称，
/// 名称里可能含空格，因此按前 8 个字段切分，剩余整段作为名称。
fn parse_ls_line(line: &str) -> Option<SftpEntry> {
    let bytes = line.as_bytes();
    let mut tokens: Vec<&str> = Vec::new();
    let mut name_start: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if tokens.len() < 8 {
            tokens.push(&line[start..i]);
        } else {
            name_start = Some(start);
            break;
        }
    }
    let name_start = name_start?;
    if tokens.len() < 8 {
        return None;
    }
    let perms = tokens[0];
    let first = perms.as_bytes().first().copied()? as char;
    if !matches!(first, '-' | 'd' | 'l' | 's' | 'p' | 'b' | 'c') || perms.len() < 10 {
        return None;
    }
    let size: u64 = tokens[4].parse().ok()?;
    let name = line[name_start..].trim_end().to_string();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(SftpEntry {
        is_dir: first == 'd',
        is_symlink: first == 'l',
        name,
        size,
        modified: format!("{} {} {}", tokens[5], tokens[6], tokens[7]),
    })
}

fn parse_listing(lines: &[String]) -> Result<SftpListing> {
    let mut path: Option<String> = None;
    let mut entries: Vec<SftpEntry> = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("sftp>") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("Remote working directory: ") {
            path = Some(rest.trim().to_string());
            continue;
        }
        if let Some(entry) = parse_ls_line(line) {
            entries.push(entry);
        }
    }
    let path = path.ok_or_else(|| Error::Other("无法获取远程当前目录".into()))?;
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(SftpListing { path, entries })
}

/// 列出远程目录。`remote_path` 为空时列出登录后的主目录；返回服务端确认后的绝对路径。
pub fn list_dir(
    target: &SftpTarget,
    remote_path: Option<&str>,
    auth: Option<&SftpAuth>,
) -> Result<SftpListing> {
    list_dir_with(
        &Runner {
            target,
            auth,
            local_server: None,
        },
        remote_path,
    )
}

fn list_dir_with(runner: &Runner<'_>, remote_path: Option<&str>) -> Result<SftpListing> {
    let mut batch = String::new();
    if let Some(path) = remote_path.map(str::trim).filter(|p| !p.is_empty()) {
        validate_remote_path(path)?;
        batch.push_str(&format!("cd {}\n", quote_arg(path)?));
    }
    batch.push_str("pwd\nls -l\n");
    let lines = runner.run(&batch)?;
    parse_listing(&lines)
}

/// 上传本地文件到远程目录（保持原文件名）。返回远程完整路径。
pub fn upload(
    target: &SftpTarget,
    local_file: &Path,
    remote_dir: &str,
    auth: Option<&SftpAuth>,
) -> Result<String> {
    upload_with(
        &Runner {
            target,
            auth,
            local_server: None,
        },
        local_file,
        remote_dir,
    )
}

fn upload_with(runner: &Runner<'_>, local_file: &Path, remote_dir: &str) -> Result<String> {
    let meta = fs::metadata(local_file)
        .map_err(|e| Error::Other(format!("无法读取本地文件 {}: {e}", local_file.display())))?;
    if !meta.is_file() {
        return Err(Error::Other("只能上传文件，不支持直接上传文件夹".into()));
    }
    let remote_dir = validate_remote_path(remote_dir)?;
    let name = local_file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Other("本地文件名无法转换为 UTF-8，暂不支持上传".into()))?;
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(Error::Other("本地文件名包含不支持的字符".into()));
    }
    let local_display = local_file
        .to_str()
        .ok_or_else(|| Error::Other("本地路径无法转换为 UTF-8，暂不支持上传".into()))?;
    let remote_path = join_remote(remote_dir, name);
    let batch = format!(
        "put {} {}\n",
        quote_arg(local_display)?,
        quote_arg(&remote_path)?
    );
    runner.run(&batch)?;
    Ok(remote_path)
}

/// 下载远程文件到本地目录，保持原文件名。返回保存后的本地路径。
///
/// 先下载到同目录的隐藏临时文件再重命名，避免中途失败留下半截文件；
/// 目标已存在且 `overwrite` 为 false 时返回“本地已存在同名文件”错误。
pub fn download(
    target: &SftpTarget,
    remote_path: &str,
    local_dir: &Path,
    overwrite: bool,
    auth: Option<&SftpAuth>,
) -> Result<PathBuf> {
    download_with(
        &Runner {
            target,
            auth,
            local_server: None,
        },
        remote_path,
        local_dir,
        overwrite,
    )
}

fn download_with(
    runner: &Runner<'_>,
    remote_path: &str,
    local_dir: &Path,
    overwrite: bool,
) -> Result<PathBuf> {
    let remote_path = validate_remote_path(remote_path)?;
    let name = remote_path.rsplit('/').next().unwrap_or("");
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.chars().any(|c| c.is_control() || c == '\\')
    {
        return Err(Error::Other("远程文件名无效".into()));
    }
    let dir_meta = fs::metadata(local_dir)
        .map_err(|e| Error::Other(format!("无法访问本地目录 {}: {e}", local_dir.display())))?;
    if !dir_meta.is_dir() {
        return Err(Error::Other("下载目标不是文件夹".into()));
    }
    let final_path = local_dir.join(name);
    if final_path.exists() && !overwrite {
        return Err(Error::Other(format!(
            "本地已存在同名文件: {}",
            final_path.display()
        )));
    }
    let tmp_path = local_dir.join(format!(".{name}.devpad-part-{}", std::process::id()));
    let tmp_str = tmp_path
        .to_str()
        .ok_or_else(|| Error::Other("本地路径无法转换为 UTF-8，暂不支持下载".into()))?;
    let batch = format!("get {} {}\n", quote_arg(remote_path)?, quote_arg(tmp_str)?);
    if let Err(err) = runner.run(&batch) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        Error::Other(format!("保存下载文件失败: {e}"))
    })?;
    Ok(final_path)
}

/// 在远程新建文件夹。
pub fn mkdir(target: &SftpTarget, remote_path: &str, auth: Option<&SftpAuth>) -> Result<()> {
    mkdir_with(
        &Runner {
            target,
            auth,
            local_server: None,
        },
        remote_path,
    )
}

fn mkdir_with(runner: &Runner<'_>, remote_path: &str) -> Result<()> {
    let remote_path = validate_remote_path(remote_path)?;
    if remote_path == "/" {
        return Err(Error::Other("不能创建根目录".into()));
    }
    runner.run(&format!("mkdir {}\n", quote_arg(remote_path)?))?;
    Ok(())
}

/// 删除远程文件（`is_dir` 为 true 时删除空文件夹）。
pub fn remove(
    target: &SftpTarget,
    remote_path: &str,
    is_dir: bool,
    auth: Option<&SftpAuth>,
) -> Result<()> {
    remove_with(
        &Runner {
            target,
            auth,
            local_server: None,
        },
        remote_path,
        is_dir,
    )
}

fn remove_with(runner: &Runner<'_>, remote_path: &str, is_dir: bool) -> Result<()> {
    let remote_path = validate_remote_path(remote_path)?;
    if remote_path == "/" {
        return Err(Error::Other("不能删除根目录".into()));
    }
    let cmd = if is_dir { "rmdir" } else { "rm" };
    runner.run(&format!("{cmd} {}\n", quote_arg(remote_path)?))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn target() -> SftpTarget {
        SftpTarget {
            host: "example.com".into(),
            user: Some("alice".into()),
            port: 2222,
            identity: Some("/home/alice/.ssh/id_ed25519".into()),
        }
    }

    fn temp_base(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devpad-sftp-test-{}-{}-{tag}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn local_sftp_server() -> Option<PathBuf> {
        [
            "/usr/libexec/sftp-server",
            "/usr/lib/openssh/sftp-server",
            "/usr/lib/ssh/sftp-server",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
    }

    #[test]
    fn parses_ls_lines() {
        let file =
            parse_ls_line("-rw-r--r--    ? maoxian  staff      115024 Dec 17 11:01 Cargo.lock")
                .unwrap();
        assert_eq!(file.name, "Cargo.lock");
        assert!(!file.is_dir);
        assert!(!file.is_symlink);
        assert_eq!(file.size, 115024);
        assert_eq!(file.modified, "Dec 17 11:01");

        let dir =
            parse_ls_line("drwxr-xr-x    ? root     wheel          96 Dec 17 09:36 my project")
                .unwrap();
        assert!(dir.is_dir);
        assert_eq!(dir.name, "my project");
        assert_eq!(dir.size, 96);

        let link =
            parse_ls_line("lrwxr-xr-x    ? maoxian  wheel          20 Dec 17 12:02 link-to-local")
                .unwrap();
        assert!(link.is_symlink);
        assert!(!link.is_dir);
        assert_eq!(link.name, "link-to-local");

        // 命令回显、非列表行、目录项都不算条目
        assert!(parse_ls_line("sftp> ls -l").is_none());
        assert!(parse_ls_line("Remote working directory: /root").is_none());
        assert!(parse_ls_line("total 12").is_none());
        assert!(parse_ls_line("-rw-r--r--    ? root root 1 Dec 17 11:01 .").is_none());
        assert!(parse_ls_line("-rw-r--r--    ? root root 1 Dec 17 11:01 ..").is_none());
    }

    #[test]
    fn parses_listing_and_sorts_dirs_first() {
        let lines: Vec<String> = [
            "sftp> cd \"/srv/app\"",
            "sftp> pwd",
            "Remote working directory: /srv/app",
            "sftp> ls -l",
            "-rw-r--r--    ? root     root           6 Dec 17 12:02 z.txt",
            "drwxr-xr-x    ? root     wheel         64 Dec 17 12:02 logs",
            "-rw-r--r--    ? root     root           6 Dec 17 12:02 a b.md",
            "",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let listing = parse_listing(&lines).unwrap();
        assert_eq!(listing.path, "/srv/app");
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["logs", "a b.md", "z.txt"]);

        // 缺少 pwd 输出时视为失败
        assert!(parse_listing(&["sftp> ls -l".to_string()]).is_err());
    }

    #[test]
    fn quotes_args_and_rejects_control_chars() {
        assert_eq!(quote_arg("/tmp/a b.txt").unwrap(), "\"/tmp/a b.txt\"");
        assert_eq!(quote_arg("/tmp/a\"b.txt").unwrap(), "\"/tmp/a\\\"b.txt\"");
        assert_eq!(quote_arg("/tmp/a\\b.txt").unwrap(), "\"/tmp/a\\\\b.txt\"");
        assert!(quote_arg("").is_err());
        assert!(quote_arg("/tmp/a\nrm -rf /").is_err());
        assert!(quote_arg("/tmp/a\rb").is_err());
        assert!(quote_arg("/tmp/a\tb").is_err());

        // 远程路径校验同样拒绝控制字符
        assert!(validate_remote_path("").is_err());
        assert!(validate_remote_path("/srv/a\nb").is_err());
        assert!(validate_remote_path("/srv/a b").is_ok());

        assert_eq!(join_remote("/", "x"), "/x");
        assert_eq!(join_remote("/srv", "x"), "/srv/x");
        assert_eq!(join_remote("/srv/", "x"), "/srv/x");
    }

    #[test]
    fn builds_sftp_args_and_askpass_env() {
        let t = target();
        let auth = SftpAuth {
            askpass_program: PathBuf::from("/opt/devpad/devpad-app"),
            conn_id: "conn-1".into(),
            secrets_file: PathBuf::from("/tmp/devpad/secrets.json"),
        };
        let runner = Runner {
            target: &t,
            auth: Some(&auth),
            local_server: None,
        };
        let (program, args, env) = runner.command().unwrap();
        assert_eq!(program, "sftp");
        assert_eq!(
            args,
            vec![
                "-o",
                "BatchMode=no",
                "-b",
                "-",
                "-P",
                "2222",
                "-i",
                "/home/alice/.ssh/id_ed25519",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "NumberOfPasswordPrompts=1",
                "-o",
                "ConnectTimeout=10",
                "alice@example.com",
            ]
        );
        // 有已保存密码时必须让 BatchMode=no 排在 -b 之前，才能覆盖 sftp 追加的
        // -obatchmode yes（ssh 的 -o 先出现的生效），否则 password 认证会被禁用
        let no_pos = args.iter().position(|a| a == "BatchMode=no").unwrap();
        let b_pos = args.iter().position(|a| a == "-b").unwrap();
        assert!(no_pos < b_pos);
        let env = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(env("SSH_ASKPASS"), Some("/opt/devpad/devpad-app"));
        assert_eq!(env("SSH_ASKPASS_REQUIRE"), Some("force"));
        assert_eq!(env("DEVPAD_ASKPASS_CONN"), Some("conn-1"));
        assert_eq!(
            env("DEVPAD_ASKPASS_SECRETS"),
            Some("/tmp/devpad/secrets.json")
        );

        // 默认端口不传 -P；无认证时不注入 askpass 环境变量
        let plain = SftpTarget {
            host: "example.com".into(),
            user: None,
            port: 22,
            identity: None,
        };
        let runner = Runner {
            target: &plain,
            auth: None,
            local_server: None,
        };
        let (_, args, env) = runner.command().unwrap();
        assert_eq!(args.last().map(String::as_str), Some("example.com"));
        assert!(!args.iter().any(|a| a == "-P" || a == "-i"));
        // 无已保存密码时禁止 ssh 交互提示，避免挂起；也不应放开 BatchMode
        assert!(args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert!(!args.iter().any(|a| a == "BatchMode=no"));
        assert!(env.is_empty());

        // 选项注入同样被拒绝
        let evil = SftpTarget {
            host: "-oProxyCommand=evil".into(),
            user: None,
            port: 22,
            identity: None,
        };
        let runner = Runner {
            target: &evil,
            auth: None,
            local_server: None,
        };
        assert!(runner.command().is_err());
    }

    #[test]
    fn local_sftp_roundtrip() {
        let Some(server) = local_sftp_server() else {
            return;
        };
        let base = temp_base("roundtrip");
        let remote_dir = base.join("remote dir");
        let local_dir = base.join("local dir");
        fs::create_dir_all(&remote_dir).unwrap();
        fs::create_dir_all(&local_dir).unwrap();
        fs::create_dir_all(remote_dir.join("子目录")).unwrap();
        fs::write(remote_dir.join("hello world.txt"), "remote-content").unwrap();

        let t = SftpTarget {
            host: "dummy".into(),
            user: None,
            port: 22,
            identity: None,
        };
        let runner = Runner {
            target: &t,
            auth: None,
            local_server: Some(&server),
        };

        // 列目录：路径经服务端确认，目录排在前
        let listing = list_dir_with(&runner, Some(remote_dir.to_str().unwrap())).unwrap();
        assert!(listing.path.ends_with("remote dir"));
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["子目录", "hello world.txt"]);

        // 上传（含空格与中文的文件名）
        let local_file = local_dir.join("上传 文件.txt");
        fs::write(&local_file, "upload-content").unwrap();
        let uploaded = upload_with(&runner, &local_file, &listing.path).unwrap();
        assert_eq!(uploaded, format!("{}/上传 文件.txt", listing.path));
        assert_eq!(
            fs::read_to_string(remote_dir.join("上传 文件.txt")).unwrap(),
            "upload-content"
        );

        // 下载：成功、同名拒绝、覆盖
        let remote_file = format!("{}/hello world.txt", listing.path);
        let saved = download_with(&runner, &remote_file, &local_dir, false).unwrap();
        assert_eq!(saved, local_dir.join("hello world.txt"));
        assert_eq!(fs::read_to_string(&saved).unwrap(), "remote-content");
        let again = download_with(&runner, &remote_file, &local_dir, false).unwrap_err();
        assert!(again.to_string().contains("已存在同名文件"));
        download_with(&runner, &remote_file, &local_dir, true).unwrap();
        // 临时文件已清理
        assert!(fs::read_dir(&local_dir).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("devpad-part")
        }));

        // 新建与删除文件夹、删除文件
        let new_dir = format!("{}/新建 目录", listing.path);
        mkdir_with(&runner, &new_dir).unwrap();
        assert!(remote_dir.join("新建 目录").is_dir());
        remove_with(&runner, &new_dir, true).unwrap();
        assert!(!remote_dir.join("新建 目录").exists());
        remove_with(&runner, &uploaded, false).unwrap();
        assert!(!remote_dir.join("上传 文件.txt").exists());

        // 不存在目录 / 文件时返回错误信息
        let missing =
            list_dir_with(&runner, Some(&format!("{}/missing", listing.path))).unwrap_err();
        assert!(missing.to_string().contains("远程操作失败"));
        assert!(
            download_with(
                &runner,
                &format!("{}/nope.txt", listing.path),
                &local_dir,
                true
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&base);
    }
}
