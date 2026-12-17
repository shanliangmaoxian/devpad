//! SSH 连接分组与连接的本地存储模型。
//!
//! 数据保存在应用配置目录的 `ssh.json` 中，只存连接参数（主机、端口、用户、私钥路径），
//! 不保存密码或私钥内容——服务器密码单独保存在同目录的 `secrets.json`（见 `ssh_secrets`），
//! 认证交给系统 `ssh` 客户端与 ssh-agent。

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::terminal::TerminalSpec;
use crate::{Error, Result};

fn default_port() -> u16 {
    22
}

/// 连接分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshGroup {
    pub id: String,
    pub name: String,
}

/// 一条 SSH 连接。`name` 为可选的展示名称，留空时由前端用 `user@host` 兜底。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnection {
    pub id: String,
    pub group_id: String,
    #[serde(default)]
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub identity: Option<String>,
}

impl SshConnection {
    /// 用于界面与终端标签页的展示名。
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        let host = self.host.trim();
        match self
            .user
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(user) => format!("{user}@{host}"),
            None => host.to_string(),
        }
    }
}

/// 全部 SSH 分组与连接。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshStore {
    #[serde(default)]
    pub groups: Vec<SshGroup>,
    #[serde(default)]
    pub connections: Vec<SshConnection>,
}

impl SshStore {
    /// 从磁盘加载；文件不存在时返回空配置。
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str(&text).map_err(|e| Error::Other(format!("SSH 配置解析失败: {e}")))
    }

    /// 校验后原子写入：先写同目录临时文件再 rename，避免崩溃留下半截配置。
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| Error::Other(format!("SSH 配置序列化失败: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &json)?;
        if fs::rename(&tmp, path).is_err() {
            // 某些平台不允许 rename 覆盖已存在文件，退回直接写入
            let _ = fs::remove_file(&tmp);
            fs::write(path, &json)?;
        }
        Ok(())
    }

    /// 校验分组与连接的完整性，并复用 `TerminalSpec::ssh` 的字符白名单防止参数注入。
    pub fn validate(&self) -> Result<()> {
        let mut group_ids: HashSet<&str> = HashSet::new();
        for group in &self.groups {
            let id = group.id.trim();
            if id.is_empty() {
                return Err(Error::InvalidName("分组 ID 不能为空".into()));
            }
            if !group_ids.insert(id) {
                return Err(Error::InvalidName(format!("分组 ID 重复: {id}")));
            }
            if group.name.trim().is_empty() {
                return Err(Error::InvalidName("分组名称不能为空".into()));
            }
        }

        let mut conn_ids: HashSet<&str> = HashSet::new();
        for conn in &self.connections {
            let id = conn.id.trim();
            if id.is_empty() {
                return Err(Error::InvalidName("连接 ID 不能为空".into()));
            }
            if !conn_ids.insert(id) {
                return Err(Error::InvalidName(format!("连接 ID 重复: {id}")));
            }
            if !group_ids.contains(conn.group_id.trim()) {
                return Err(Error::InvalidName(format!(
                    "连接“{}”所属的分组不存在",
                    conn.display_name()
                )));
            }
            // 主机、用户名、私钥路径、端口都按启动 ssh 时的规则校验
            TerminalSpec::ssh(
                &conn.host,
                conn.user.as_deref(),
                conn.port,
                conn.identity.as_deref(),
                None,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devpad-ssh-test-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("ssh.json")
    }

    fn sample() -> SshStore {
        SshStore {
            groups: vec![
                SshGroup {
                    id: "g1".into(),
                    name: "生产环境".into(),
                },
                SshGroup {
                    id: "g2".into(),
                    name: "测试环境".into(),
                },
            ],
            connections: vec![
                SshConnection {
                    id: "c1".into(),
                    group_id: "g1".into(),
                    name: "Web 服务器".into(),
                    host: "10.0.0.1".into(),
                    user: Some("deploy".into()),
                    port: 22,
                    identity: Some("~/.ssh/id_ed25519".into()),
                },
                SshConnection {
                    id: "c2".into(),
                    group_id: "g2".into(),
                    name: String::new(),
                    host: "staging.example.com".into(),
                    user: None,
                    port: 2222,
                    identity: None,
                },
            ],
        }
    }

    #[test]
    fn load_missing_file_returns_empty() {
        let path = temp_file("missing");
        let store = SshStore::load(&path).unwrap();
        assert!(store.groups.is_empty());
        assert!(store.connections.is_empty());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_file("roundtrip");
        let store = sample();
        store.save(&path).unwrap();
        let loaded = SshStore::load(&path).unwrap();
        assert_eq!(loaded.groups, store.groups);
        assert_eq!(loaded.connections, store.connections);
        assert_eq!(loaded.connections[0].display_name(), "Web 服务器");
        assert_eq!(loaded.connections[1].display_name(), "staging.example.com");
    }

    #[test]
    fn validate_rejects_bad_data() {
        let mut store = sample();
        store.groups[1].name = "   ".into();
        assert!(store.validate().is_err());

        let mut store = sample();
        store.connections[0].group_id = "missing".into();
        assert!(store.validate().is_err());

        let mut store = sample();
        store.connections[0].host = "-oProxyCommand=evil".into();
        assert!(store.validate().is_err());

        let mut store = sample();
        store.connections[1].id = "c1".into();
        assert!(store.validate().is_err());

        assert!(sample().validate().is_ok());
    }

    #[test]
    fn save_refuses_invalid_store() {
        let path = temp_file("invalid");
        let mut store = sample();
        store.groups.clear();
        assert!(store.save(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn load_corrupt_file_reports_error() {
        let path = temp_file("corrupt");
        fs::write(&path, "{ not json").unwrap();
        assert!(SshStore::load(&path).is_err());
    }
}
