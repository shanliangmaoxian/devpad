//! 全局数据导入导出：把待办、SSH 连接配置与界面偏好打包成一个 JSON 备份文件。
//!
//! 备份文件**不包含** SSH 密码（`secrets.json` / `secrets.key` 仅存本机）以及工作区里的
//! 笔记文件（笔记本身就是用户目录下的普通文件，直接备份文件夹即可）。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ssh_store::SshStore;
use crate::todo::{TodoStore, now_ms};
use crate::{Error, Result};

/// 备份文件标识，用于拒绝无关的 JSON 文件。
pub const FORMAT: &str = "devpad-export";
/// 当前备份格式版本；后续格式变化时递增并兼容旧版本。
pub const FORMAT_VERSION: u32 = 1;

/// 单个界面偏好键 / 值的长度上限，避免导入异常数据。
const MAX_PREF_KEY_LEN: usize = 80;
const MAX_PREF_VALUE_LEN: usize = 4096;

fn invalid(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

/// 一份完整的 DevPad 备份。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportBundle {
    pub format: String,
    pub format_version: u32,
    pub app_version: String,
    /// 导出时间（Unix 毫秒）
    pub exported_at: i64,
    pub todos: TodoStore,
    pub ssh: SshStore,
    /// 界面偏好（localStorage 中以 `devpad.` 开头的键值）
    #[serde(default)]
    pub preferences: BTreeMap<String, String>,
}

/// 导入方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportMode {
    /// 保留现有数据，只追加备份中不存在的新条目（按 ID 去重，重复导入同一文件不会产生重复数据）
    Merge,
    /// 用备份完全替换现有待办与 SSH 配置
    Replace,
}

/// 一次导入的结果统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub mode: ImportMode,
    pub groups_added: usize,
    pub groups_skipped: usize,
    pub todos_added: usize,
    pub todos_skipped: usize,
    pub ssh_groups_added: usize,
    pub ssh_groups_skipped: usize,
    pub connections_added: usize,
    pub connections_skipped: usize,
}

impl ExportBundle {
    pub fn new(
        app_version: impl Into<String>,
        exported_at: i64,
        todos: TodoStore,
        ssh: SshStore,
        preferences: BTreeMap<String, String>,
    ) -> Self {
        Self {
            format: FORMAT.to_string(),
            format_version: FORMAT_VERSION,
            app_version: app_version.into(),
            exported_at,
            todos,
            ssh,
            preferences,
        }
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(|e| invalid(format!("备份文件序列化失败: {e}")))
    }

    /// 解析并校验备份文件。
    pub fn parse(json: &str) -> Result<Self> {
        let bundle: Self =
            serde_json::from_str(json).map_err(|e| invalid(format!("备份文件解析失败: {e}")))?;
        bundle.validate()?;
        Ok(bundle)
    }

    /// 校验格式标识、格式版本、待办与 SSH 数据的完整性以及偏好键。
    pub fn validate(&self) -> Result<()> {
        if self.format != FORMAT {
            return Err(invalid("不是 DevPad 导出的备份文件"));
        }
        if self.format_version == 0 {
            return Err(invalid("备份文件格式版本无效"));
        }
        if self.format_version > FORMAT_VERSION {
            return Err(invalid(format!(
                "备份文件版本较新（v{}），当前仅支持到 v{}，请先升级 DevPad",
                self.format_version, FORMAT_VERSION
            )));
        }
        self.todos.validate()?;
        self.ssh.validate()?;
        for (key, value) in &self.preferences {
            if !key.starts_with("devpad.")
                || key.len() > MAX_PREF_KEY_LEN
                || value.len() > MAX_PREF_VALUE_LEN
            {
                return Err(invalid(format!("备份文件包含不受支持的偏好项：{key}")));
            }
        }
        Ok(())
    }

    /// 把备份应用到当前数据，返回本次导入的统计。
    pub fn apply(
        &self,
        todos: &mut TodoStore,
        ssh: &mut SshStore,
        mode: ImportMode,
    ) -> Result<ImportSummary> {
        match mode {
            ImportMode::Replace => {
                let mut next_todos = self.todos.clone();
                if next_todos.groups.is_empty() {
                    next_todos = TodoStore::with_inbox(now_ms());
                }
                *todos = next_todos;
                *ssh = self.ssh.clone();
                Ok(ImportSummary {
                    mode,
                    groups_added: self.todos.groups.len(),
                    groups_skipped: 0,
                    todos_added: self.todos.todos.len(),
                    todos_skipped: 0,
                    ssh_groups_added: self.ssh.groups.len(),
                    ssh_groups_skipped: 0,
                    connections_added: self.ssh.connections.len(),
                    connections_skipped: 0,
                })
            }
            ImportMode::Merge => self.merge_into(todos, ssh),
        }
    }

    fn merge_into(&self, todos: &mut TodoStore, ssh: &mut SshStore) -> Result<ImportSummary> {
        // SSH：按 ID 去重，已有的保留不变，新条目追加
        let mut ssh_group_ids: HashSet<String> = ssh.groups.iter().map(|g| g.id.clone()).collect();
        let mut ssh_groups_added = 0;
        let mut ssh_groups_skipped = 0;
        for group in &self.ssh.groups {
            if ssh_group_ids.insert(group.id.clone()) {
                ssh.groups.push(group.clone());
                ssh_groups_added += 1;
            } else {
                ssh_groups_skipped += 1;
            }
        }
        let mut conn_ids: HashSet<String> = ssh.connections.iter().map(|c| c.id.clone()).collect();
        let mut connections_added = 0;
        let mut connections_skipped = 0;
        for conn in &self.ssh.connections {
            if conn_ids.insert(conn.id.clone()) {
                ssh.connections.push(conn.clone());
                connections_added += 1;
            } else {
                connections_skipped += 1;
            }
        }
        ssh.validate()?;

        // 待办分组
        let mut group_ids: HashSet<String> = todos.groups.iter().map(|g| g.id.clone()).collect();
        let mut groups_added = 0;
        let mut groups_skipped = 0;
        for group in &self.todos.groups {
            if group_ids.insert(group.id.clone()) {
                todos.groups.push(group.clone());
                groups_added += 1;
            } else {
                groups_skipped += 1;
            }
        }
        // 待办：先全部按 ID 追加，再统一校验，避免父子顺序影响结果。
        // 同 ID 的待办被跳过后，其子任务引用的父 ID 仍然存在（要么是现有数据，要么是本次追加的）。
        let mut todo_ids: HashSet<String> = todos.todos.iter().map(|t| t.id.clone()).collect();
        let mut todos_added = 0;
        let mut todos_skipped = 0;
        for todo in &self.todos.todos {
            if todo_ids.insert(todo.id.clone()) {
                todos.todos.push(todo.clone());
                todos_added += 1;
            } else {
                todos_skipped += 1;
            }
        }
        todos.validate()?;

        Ok(ImportSummary {
            mode: ImportMode::Merge,
            groups_added,
            groups_skipped,
            todos_added,
            todos_skipped,
            ssh_groups_added,
            ssh_groups_skipped,
            connections_added,
            connections_skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh_store::{SshConnection, SshGroup};
    use crate::todo::{Todo, TodoEvent, TodoEventKind, TodoGroup};

    fn sample_todos() -> TodoStore {
        TodoStore {
            groups: vec![TodoGroup {
                id: "g1".into(),
                name: "工作".into(),
                created_at: 1_000,
            }],
            todos: vec![
                Todo {
                    id: "t1".into(),
                    group_id: "g1".into(),
                    parent_id: None,
                    title: "发布 v0.1".into(),
                    notes: "先写说明".into(),
                    due_at: Some(2_000),
                    events: vec![
                        TodoEvent {
                            kind: TodoEventKind::Created,
                            at: 1_000,
                        },
                        TodoEvent {
                            kind: TodoEventKind::Completed,
                            at: 1_500,
                        },
                        TodoEvent {
                            kind: TodoEventKind::Activated,
                            at: 1_600,
                        },
                    ],
                },
                Todo {
                    id: "t2".into(),
                    group_id: "g1".into(),
                    parent_id: Some("t1".into()),
                    title: "写发布说明".into(),
                    notes: String::new(),
                    due_at: None,
                    events: vec![TodoEvent {
                        kind: TodoEventKind::Created,
                        at: 1_100,
                    }],
                },
            ],
        }
    }

    fn sample_ssh() -> SshStore {
        SshStore {
            groups: vec![SshGroup {
                id: "sg1".into(),
                name: "生产".into(),
            }],
            connections: vec![SshConnection {
                id: "c1".into(),
                group_id: "sg1".into(),
                name: "web".into(),
                host: "example.com".into(),
                user: Some("root".into()),
                port: 22,
                identity: None,
            }],
        }
    }

    fn sample_bundle() -> ExportBundle {
        let mut preferences = BTreeMap::new();
        preferences.insert("devpad.feature".into(), "todos".into());
        preferences.insert("devpad.todo.mode.v2".into(), "stats".into());
        ExportBundle::new("0.1.0", 5_000, sample_todos(), sample_ssh(), preferences)
    }

    #[test]
    fn roundtrip_preserves_all_data() {
        let bundle = sample_bundle();
        let json = bundle.to_json().unwrap();
        let parsed = ExportBundle::parse(&json).unwrap();
        assert_eq!(parsed.format, FORMAT);
        assert_eq!(parsed.format_version, FORMAT_VERSION);
        assert_eq!(parsed.app_version, "0.1.0");
        assert_eq!(parsed.exported_at, 5_000);
        assert_eq!(parsed.todos.todos, sample_todos().todos);
        assert_eq!(parsed.todos.groups, sample_todos().groups);
        assert_eq!(parsed.ssh.connections, sample_ssh().connections);
        assert_eq!(parsed.preferences.get("devpad.feature").unwrap(), "todos");
    }

    #[test]
    fn rejects_foreign_or_newer_files() {
        let mut bundle = sample_bundle();
        bundle.format = "other".into();
        assert!(bundle.validate().is_err());

        let mut bundle = sample_bundle();
        bundle.format_version = FORMAT_VERSION + 1;
        let err = bundle.validate().unwrap_err().to_string();
        assert!(err.contains("版本较新"), "{err}");

        let mut bundle = sample_bundle();
        bundle.preferences.insert("evil.key".into(), "x".into());
        assert!(bundle.validate().is_err());

        let mut bundle = sample_bundle();
        bundle
            .preferences
            .insert("devpad.x".into(), "a".repeat(5000));
        assert!(bundle.validate().is_err());

        assert!(ExportBundle::parse("not json").is_err());
    }

    #[test]
    fn rejects_invalid_todo_or_ssh_data() {
        let mut bundle = sample_bundle();
        bundle.todos.todos[0].group_id = "missing".into();
        assert!(bundle.validate().is_err());

        let mut bundle = sample_bundle();
        bundle.ssh.connections[0].host = "-oProxyCommand=evil".into();
        assert!(bundle.validate().is_err());
    }

    #[test]
    fn merge_appends_only_new_entries_and_is_idempotent() {
        let mut todos = TodoStore {
            groups: vec![TodoGroup {
                id: "g1".into(),
                name: "已有分组".into(),
                created_at: 500,
            }],
            todos: vec![Todo {
                id: "t1".into(),
                group_id: "g1".into(),
                parent_id: None,
                title: "已存在的待办".into(),
                notes: String::new(),
                due_at: None,
                events: vec![TodoEvent {
                    kind: TodoEventKind::Created,
                    at: 500,
                }],
            }],
        };
        let mut ssh = SshStore {
            groups: vec![SshGroup {
                id: "sg1".into(),
                name: "已有 SSH 分组".into(),
            }],
            connections: vec![],
        };
        let bundle = sample_bundle();

        let summary = bundle
            .apply(&mut todos, &mut ssh, ImportMode::Merge)
            .unwrap();
        assert_eq!(summary.mode, ImportMode::Merge);
        // g1 / t1 已存在被跳过；t2 依赖的 t1 仍然存在，可以正常追加
        assert_eq!((summary.groups_added, summary.groups_skipped), (0, 1));
        assert_eq!((summary.todos_added, summary.todos_skipped), (1, 1));
        assert_eq!(
            (summary.ssh_groups_added, summary.ssh_groups_skipped),
            (0, 1)
        );
        assert_eq!(
            (summary.connections_added, summary.connections_skipped),
            (1, 0)
        );
        assert_eq!(todos.todos.len(), 2);
        assert_eq!(todos.todos[1].id, "t2");
        assert_eq!(todos.todos[1].parent_id.as_deref(), Some("t1"));
        // 已有分组与待办内容保持不变
        assert_eq!(todos.groups[0].name, "已有分组");
        assert_eq!(todos.todos[0].title, "已存在的待办");
        assert_eq!(ssh.connections[0].id, "c1");
        todos.validate().unwrap();
        ssh.validate().unwrap();

        // 再导入同一份备份不会产生任何重复数据
        let again = bundle
            .apply(&mut todos, &mut ssh, ImportMode::Merge)
            .unwrap();
        assert_eq!(again.groups_added, 0);
        assert_eq!(again.todos_added, 0);
        assert_eq!(again.todos_skipped, 2);
        assert_eq!(again.connections_added, 0);
        assert_eq!(again.connections_skipped, 1);
        assert_eq!(todos.todos.len(), 2);
        assert_eq!(ssh.connections.len(), 1);
    }

    #[test]
    fn replace_overwrites_existing_data() {
        let mut todos = TodoStore::with_inbox(1);
        let mut ssh = SshStore {
            groups: vec![SshGroup {
                id: "old".into(),
                name: "旧分组".into(),
            }],
            connections: vec![],
        };
        let bundle = sample_bundle();
        let summary = bundle
            .apply(&mut todos, &mut ssh, ImportMode::Replace)
            .unwrap();
        assert_eq!(summary.mode, ImportMode::Replace);
        assert_eq!(summary.groups_added, 1);
        assert_eq!(summary.todos_added, 2);
        assert_eq!(summary.connections_added, 1);
        assert_eq!(todos.groups, sample_todos().groups);
        assert_eq!(todos.todos, sample_todos().todos);
        assert_eq!(ssh.groups, sample_ssh().groups);
        assert_eq!(ssh.connections, sample_ssh().connections);
        todos.validate().unwrap();
        ssh.validate().unwrap();
    }

    #[test]
    fn replace_with_empty_todos_keeps_inbox_group() {
        let mut bundle = sample_bundle();
        bundle.todos = TodoStore::default();
        bundle.ssh = SshStore::default();
        let mut todos = sample_todos();
        let mut ssh = sample_ssh();
        let summary = bundle
            .apply(&mut todos, &mut ssh, ImportMode::Replace)
            .unwrap();
        assert_eq!(summary.todos_added, 0);
        assert_eq!(todos.todos.len(), 0);
        assert_eq!(todos.groups.len(), 1);
        assert_eq!(todos.groups[0].id, "inbox");
        assert!(ssh.groups.is_empty());
        assert!(ssh.connections.is_empty());
        todos.validate().unwrap();
    }

    #[test]
    fn merge_adds_missing_groups_and_nested_subtasks() {
        let mut todos = TodoStore::with_inbox(1);
        let mut ssh = SshStore::default();
        let bundle = sample_bundle();
        let summary = bundle
            .apply(&mut todos, &mut ssh, ImportMode::Merge)
            .unwrap();
        assert_eq!(summary.groups_added, 1);
        assert_eq!(summary.todos_added, 2);
        assert_eq!(todos.todos.len(), 2);
        assert_eq!(todos.todos[0].id, "t1");
        assert_eq!(todos.todos[1].parent_id.as_deref(), Some("t1"));
        todos.validate().unwrap();
    }
}
