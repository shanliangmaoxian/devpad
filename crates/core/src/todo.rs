//! 待办分组、待办与完整时间流的本地存储模型。
//!
//! 数据保存在应用配置目录的 `todos.json` 中。每条待办的时间流是唯一事实来源：
//! - `events[0]` 必为「创建」（记录创建时间）；
//! - 之后「完成」与「重新激活」严格交替，允许反复完成 / 重新激活；
//! - 当前状态由最后一个事件推导：最后是「完成」即已完成，否则为进行中；
//! - 时间戳必须单调不减（系统时钟回拨时由 `toggle_todo` 钳制）。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 当前 Unix 时间戳（毫秒）。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 待办分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoGroup {
    pub id: String,
    pub name: String,
    pub created_at: i64,
}

/// 时间流事件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TodoEventKind {
    /// 创建待办
    Created,
    /// 标记完成
    Completed,
    /// 已完成的待办重新激活（重新开启）
    Activated,
}

/// 时间流中的一个节点。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoEvent {
    pub kind: TodoEventKind,
    pub at: i64,
}

/// 一条待办。时间字段全部由 `events` 推导，避免状态与时间不一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Todo {
    pub id: String,
    pub group_id: String,
    /// 上级任务 ID（子任务使用）；顶层待办为 None。支持多层拆解。
    #[serde(default)]
    pub parent_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    /// 截止时间（Unix 毫秒，可选）。仅作为计划信息保存，不参与状态推导。
    #[serde(default)]
    pub due_at: Option<i64>,
    pub events: Vec<TodoEvent>,
}

impl Todo {
    /// 当前是否已完成。
    pub fn is_completed(&self) -> bool {
        matches!(
            self.events.last().map(|e| e.kind),
            Some(TodoEventKind::Completed)
        )
    }

    /// 创建时间。
    pub fn created_at(&self) -> i64 {
        self.events.first().map(|e| e.at).unwrap_or(0)
    }

    /// 最近一次进入「进行中」的时间：创建或最近一次重新激活。
    pub fn activated_at(&self) -> i64 {
        self.events
            .iter()
            .rev()
            .find(|e| e.kind != TodoEventKind::Completed)
            .map(|e| e.at)
            .unwrap_or(0)
    }

    /// 最近一次完成时间；当前未完成时返回 `None`。
    pub fn completed_at(&self) -> Option<i64> {
        if self.is_completed() {
            self.events.last().map(|e| e.at)
        } else {
            None
        }
    }

    fn validate(&self, group_ids: &HashSet<&str>) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(invalid("待办 ID 不能为空"));
        }
        if !group_ids.contains(self.group_id.trim()) {
            return Err(invalid(format!("待办“{}”所属的分组不存在", self.title)));
        }
        if self.title.trim().is_empty() {
            return Err(invalid("待办内容不能为空"));
        }
        validate_due_at(self.due_at)?;
        validate_events(&self.events)
    }
}

fn validate_due_at(due_at: Option<i64>) -> Result<()> {
    if due_at.is_some_and(|due| due < 0) {
        return Err(invalid("截止时间不能为负数"));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidName(message.into())
}

fn validate_events(events: &[TodoEvent]) -> Result<()> {
    let Some(first) = events.first() else {
        return Err(invalid("待办缺少时间流记录"));
    };
    if first.kind != TodoEventKind::Created {
        return Err(invalid("时间流的第一条记录必须是创建"));
    }
    if first.at < 0 {
        return Err(invalid("时间流时间戳不能为负数"));
    }
    let mut completed = false;
    let mut prev_at = first.at;
    for (index, event) in events.iter().enumerate().skip(1) {
        if event.at < prev_at {
            return Err(invalid("时间流时间戳不能倒退"));
        }
        match (completed, event.kind) {
            (false, TodoEventKind::Completed) => completed = true,
            (true, TodoEventKind::Activated) => completed = false,
            _ => {
                return Err(invalid(format!(
                    "时间流第 {} 条记录状态不合法：完成与重新激活必须交替出现",
                    index + 1
                )));
            }
        }
        prev_at = event.at;
    }
    Ok(())
}

/// 全部待办分组与待办。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoStore {
    #[serde(default)]
    pub groups: Vec<TodoGroup>,
    #[serde(default)]
    pub todos: Vec<Todo>,
}

fn unique_id<'a>(prefix: &str, existing: impl Iterator<Item = &'a str>, now: i64) -> String {
    let taken: HashSet<&str> = existing.collect();
    let mut n = 0u64;
    loop {
        let id = format!("{prefix}-{now:x}-{n:x}");
        if !taken.contains(id.as_str()) {
            return id;
        }
        n += 1;
    }
}

impl TodoStore {
    /// 首次使用时的默认配置：一个「收集箱」分组。
    pub fn with_inbox(now: i64) -> Self {
        Self {
            groups: vec![TodoGroup {
                id: "inbox".into(),
                name: "收集箱".into(),
                created_at: now,
            }],
            todos: Vec::new(),
        }
    }

    /// 从磁盘加载并校验；文件不存在或为空时返回空配置。
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let store: Self = serde_json::from_str(&text)
            .map_err(|e| Error::Other(format!("待办数据解析失败: {e}")))?;
        store.validate()?;
        Ok(store)
    }

    /// 从磁盘加载；首次使用（没有分组）时补一个默认「收集箱」分组。
    pub fn load_or_init(path: &Path) -> Result<Self> {
        let store = Self::load(path)?;
        if store.groups.is_empty() {
            return Ok(Self::with_inbox(now_ms()));
        }
        Ok(store)
    }

    /// 校验后原子写入：先写同目录临时文件再 rename，避免崩溃留下半截数据。
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| Error::Other(format!("待办数据序列化失败: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &json)?;
        if fs::rename(&tmp, path).is_err() {
            // 某些平台不允许 rename 覆盖已存在文件，退回直接写入
            let _ = fs::remove_file(&tmp);
            fs::write(path, &json)?;
        }
        Ok(())
    }

    /// 校验分组与待办的完整性、时间流的合法性。
    pub fn validate(&self) -> Result<()> {
        let mut group_ids: HashSet<&str> = HashSet::new();
        for group in &self.groups {
            let id = group.id.trim();
            if id.is_empty() {
                return Err(invalid("分组 ID 不能为空"));
            }
            if !group_ids.insert(id) {
                return Err(invalid(format!("分组 ID 重复: {id}")));
            }
            if group.name.trim().is_empty() {
                return Err(invalid("分组名称不能为空"));
            }
        }

        if self.groups.is_empty() && !self.todos.is_empty() {
            return Err(invalid("待办缺少所属分组"));
        }

        let mut todo_ids: HashSet<&str> = HashSet::new();
        for todo in &self.todos {
            let id = todo.id.trim();
            if id.is_empty() {
                return Err(invalid("待办 ID 不能为空"));
            }
            if !todo_ids.insert(id) {
                return Err(invalid(format!("待办 ID 重复: {id}")));
            }
            todo.validate(&group_ids)?;
        }

        // 校验父子关系：上级必须存在、同分组、不能指向自己、不能形成环
        let by_id: HashMap<&str, &Todo> = self
            .todos
            .iter()
            .map(|todo| (todo.id.trim(), todo))
            .collect();
        for todo in &self.todos {
            let Some(raw_parent) = todo.parent_id.as_deref() else {
                continue;
            };
            let parent_id = raw_parent.trim();
            if parent_id.is_empty() {
                return Err(invalid("上级任务 ID 不能为空"));
            }
            let Some(parent) = by_id.get(parent_id) else {
                return Err(invalid(format!("待办“{}”的上级任务不存在", todo.title)));
            };
            if parent_id == todo.id.trim() {
                return Err(invalid("待办不能把自己作为上级任务"));
            }
            if parent.group_id != todo.group_id {
                return Err(invalid(format!(
                    "子任务“{}”必须与上级任务属于同一分组",
                    todo.title
                )));
            }
            let mut seen: HashSet<&str> = HashSet::new();
            seen.insert(todo.id.trim());
            let mut cursor = Some(*parent);
            while let Some(node) = cursor {
                let node_id = node.id.trim();
                if !seen.insert(node_id) {
                    return Err(invalid("待办层级存在循环引用"));
                }
                cursor = node
                    .parent_id
                    .as_deref()
                    .map(str::trim)
                    .and_then(|pid| by_id.get(pid).copied());
            }
        }
        Ok(())
    }

    /// 新建分组，返回新分组。名称不能为空，且不能与已有分组重名。
    pub fn add_group(&mut self, name: &str, now: i64) -> Result<TodoGroup> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid("分组名称不能为空"));
        }
        if self
            .groups
            .iter()
            .any(|g| g.name.trim().eq_ignore_ascii_case(name))
        {
            return Err(invalid(format!("分组“{name}”已存在")));
        }
        let id = unique_id("g", self.groups.iter().map(|g| g.id.as_str()), now);
        let group = TodoGroup {
            id,
            name: name.to_string(),
            created_at: now,
        };
        self.groups.push(group.clone());
        Ok(group)
    }

    /// 重命名分组。
    pub fn rename_group(&mut self, group_id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid("分组名称不能为空"));
        }
        if !self.groups.iter().any(|g| g.id == group_id) {
            return Err(invalid("分组不存在"));
        }
        if self
            .groups
            .iter()
            .any(|g| g.id != group_id && g.name.trim().eq_ignore_ascii_case(name))
        {
            return Err(invalid(format!("分组“{name}”已存在")));
        }
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) {
            group.name = name.to_string();
        }
        Ok(())
    }

    /// 删除分组，同时删除该分组下的全部待办。至少保留一个分组。
    pub fn delete_group(&mut self, group_id: &str) -> Result<()> {
        if !self.groups.iter().any(|g| g.id == group_id) {
            return Err(invalid("分组不存在"));
        }
        if self.groups.len() <= 1 {
            return Err(invalid("至少保留一个分组"));
        }
        self.groups.retain(|g| g.id != group_id);
        self.todos.retain(|t| t.group_id != group_id);
        Ok(())
    }

    /// 在指定分组下新建待办，写入「创建」事件（不设截止时间）。
    pub fn add_todo(&mut self, group_id: &str, title: &str, notes: &str, now: i64) -> Result<Todo> {
        self.add_todo_with_due(group_id, title, notes, None, now)
    }

    /// 在指定分组下新建待办，可同时设置截止时间。
    pub fn add_todo_with_due(
        &mut self,
        group_id: &str,
        title: &str,
        notes: &str,
        due_at: Option<i64>,
        now: i64,
    ) -> Result<Todo> {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("待办内容不能为空"));
        }
        if !self.groups.iter().any(|g| g.id == group_id) {
            return Err(invalid("分组不存在"));
        }
        validate_due_at(due_at)?;
        let id = unique_id("t", self.todos.iter().map(|t| t.id.as_str()), now);
        let todo = Todo {
            id,
            group_id: group_id.to_string(),
            parent_id: None,
            title: title.to_string(),
            notes: notes.trim().to_string(),
            due_at,
            events: vec![TodoEvent {
                kind: TodoEventKind::Created,
                at: now,
            }],
        };
        self.todos.push(todo.clone());
        Ok(todo)
    }

    /// 在指定上级任务下新建子任务（支持多层拆解），写入「创建」事件。
    ///
    /// 子任务始终与上级任务同分组。若上级任务当前已完成，会自动重新激活它及其
    /// 所有已完成的上级（记录激活时间），避免出现“已完成的任务下挂着未完成子任务”。
    pub fn add_subtask(
        &mut self,
        parent_id: &str,
        title: &str,
        notes: &str,
        now: i64,
    ) -> Result<Todo> {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("子任务内容不能为空"));
        }
        let parent_id = parent_id.trim();
        let parent = self
            .todos
            .iter()
            .find(|t| t.id == parent_id)
            .ok_or_else(|| invalid("上级任务不存在"))?;
        let group_id = parent.group_id.clone();
        let parent_completed = parent.is_completed();
        let id = unique_id("t", self.todos.iter().map(|t| t.id.as_str()), now);
        let todo = Todo {
            id,
            group_id,
            parent_id: Some(parent_id.to_string()),
            title: title.to_string(),
            notes: notes.trim().to_string(),
            due_at: None,
            events: vec![TodoEvent {
                kind: TodoEventKind::Created,
                at: now,
            }],
        };
        self.todos.push(todo.clone());
        if parent_completed {
            let mut chain = vec![parent_id.to_string()];
            chain.extend(self.ancestor_ids(parent_id));
            for aid in chain {
                if let Some(idx) = self.todo_index(&aid) {
                    if self.todos[idx].is_completed() {
                        push_event(&mut self.todos[idx], TodoEventKind::Activated, now);
                    }
                }
            }
        }
        Ok(todo)
    }

    /// 修改待办的标题、备注与所属分组（不改动时间流，已完成的任务同样可以修改）。
    ///
    /// 子任务的分组始终跟随上级任务；顶层待办更换分组时，所有子孙任务一并迁移。
    /// 不传截止时间时保留原有截止时间。
    pub fn update_todo(
        &mut self,
        todo_id: &str,
        group_id: &str,
        title: &str,
        notes: &str,
    ) -> Result<()> {
        self.update_todo_inner(todo_id, group_id, title, notes, None)
    }

    /// 同 [`update_todo`](Self::update_todo)，同时更新截止时间（`None` 表示清除截止时间）。
    pub fn update_todo_with_due(
        &mut self,
        todo_id: &str,
        group_id: &str,
        title: &str,
        notes: &str,
        due_at: Option<i64>,
    ) -> Result<()> {
        self.update_todo_inner(todo_id, group_id, title, notes, Some(due_at))
    }

    fn update_todo_inner(
        &mut self,
        todo_id: &str,
        group_id: &str,
        title: &str,
        notes: &str,
        due_at: Option<Option<i64>>,
    ) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("待办内容不能为空"));
        }
        if let Some(due) = due_at {
            validate_due_at(due)?;
        }
        let index = self
            .todo_index(todo_id)
            .ok_or_else(|| invalid("待办不存在"))?;
        let parent_id = self.todos[index].parent_id.clone();
        let final_group = match parent_id.as_deref() {
            // 子任务：分组强制跟随上级任务，忽略传入的分组
            Some(pid) => self
                .todos
                .iter()
                .find(|t| t.id == pid)
                .map(|p| p.group_id.clone())
                .ok_or_else(|| invalid("上级任务不存在"))?,
            None => {
                if !self.groups.iter().any(|g| g.id == group_id) {
                    return Err(invalid("分组不存在"));
                }
                group_id.to_string()
            }
        };
        let old_group = self.todos[index].group_id.clone();
        self.todos[index].title = title.to_string();
        self.todos[index].notes = notes.trim().to_string();
        if let Some(due) = due_at {
            self.todos[index].due_at = due;
        }
        self.todos[index].group_id = final_group.clone();
        if parent_id.is_none() && old_group != final_group {
            for id in self.subtree_ids(todo_id).into_iter().skip(1) {
                if let Some(idx) = self.todo_index(&id) {
                    self.todos[idx].group_id = final_group.clone();
                }
            }
        }
        Ok(())
    }

    /// 切换完成状态：进行中 → 完成（记录完成时间）；已完成 → 重新激活（记录激活时间）。
    ///
    /// 级联规则：
    /// - 完成某个待办时，所有未完成的子孙任务一并完成；随后若某个上级的全部子任务都已完成，
    ///   则自动完成该上级，并逐级向上检查；
    /// - 重新激活某个待办时，所有已完成的子孙任务一并重新激活，同时已完成的上级也自动重新激活；
    ///   若只是重新激活某个子任务，则只重新激活它及其上级，其他兄弟任务保持原状态。
    ///
    /// 返回切换后该待办是否已完成。`now` 早于上一个事件时间（时钟回拨）时取上一个时间，保证时间流单调。
    pub fn toggle_todo(&mut self, todo_id: &str, now: i64) -> Result<bool> {
        let target_completed = self
            .todos
            .iter()
            .find(|t| t.id == todo_id)
            .ok_or_else(|| invalid("待办不存在"))?
            .is_completed();

        if !target_completed {
            // 1. 自身与所有未完成的子孙任务一起完成
            for id in self.subtree_ids(todo_id) {
                if let Some(idx) = self.todo_index(&id) {
                    if !self.todos[idx].is_completed() {
                        push_event(&mut self.todos[idx], TodoEventKind::Completed, now);
                    }
                }
            }
            // 2. 自下而上：上级的全部子任务都完成时自动完成该上级
            let mut current = self
                .todos
                .iter()
                .find(|t| t.id == todo_id)
                .and_then(|t| t.parent_id.clone());
            while let Some(pid) = current {
                let children = self.children_ids(&pid);
                if children.is_empty() || !children.iter().all(|cid| self.is_completed_id(cid)) {
                    break;
                }
                current = self
                    .todos
                    .iter()
                    .find(|t| t.id == pid)
                    .and_then(|t| t.parent_id.clone());
                if let Some(idx) = self.todo_index(&pid) {
                    if !self.todos[idx].is_completed() {
                        push_event(&mut self.todos[idx], TodoEventKind::Completed, now);
                    }
                }
            }
            Ok(true)
        } else {
            // 1. 自身与所有已完成的子孙任务一起重新激活
            for id in self.subtree_ids(todo_id) {
                if let Some(idx) = self.todo_index(&id) {
                    if self.todos[idx].is_completed() {
                        push_event(&mut self.todos[idx], TodoEventKind::Activated, now);
                    }
                }
            }
            // 2. 已完成的上级一并重新激活
            for aid in self.ancestor_ids(todo_id) {
                if let Some(idx) = self.todo_index(&aid) {
                    if self.todos[idx].is_completed() {
                        push_event(&mut self.todos[idx], TodoEventKind::Activated, now);
                    }
                }
            }
            Ok(false)
        }
    }

    /// 删除待办，同时级联删除它的全部子孙任务。
    pub fn delete_todo(&mut self, todo_id: &str) -> Result<()> {
        if self.todo_index(todo_id).is_none() {
            return Err(invalid("待办不存在"));
        }
        let ids: HashSet<String> = self.subtree_ids(todo_id).into_iter().collect();
        self.todos.retain(|t| !ids.contains(&t.id));
        Ok(())
    }

    /// 撤销删除待办：把之前删除的待办（含子孙）原样放回，保留原 ID 与完整时间流。
    ///
    /// 整个恢复过程是原子的：任何一条校验失败（ID 冲突、上级缺失、分组不存在等）都不会改动当前数据。
    pub fn restore_todos(&mut self, todos: Vec<Todo>) -> Result<()> {
        let mut next = self.clone();
        for todo in todos {
            if next.todos.iter().any(|t| t.id == todo.id) {
                return Err(invalid(format!("待办“{}”已存在，无法恢复", todo.title)));
            }
            next.todos.push(todo);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// 撤销删除分组：把分组及其中的待办一起放回。
    ///
    /// 同样先校验再整体替换，失败时不影响当前数据。
    pub fn restore_group(&mut self, group: TodoGroup, todos: Vec<Todo>) -> Result<()> {
        let mut next = self.clone();
        if next.groups.iter().any(|g| g.id == group.id) {
            return Err(invalid(format!("分组“{}”已存在，无法恢复", group.name)));
        }
        if group.id.trim().is_empty() || group.name.trim().is_empty() {
            return Err(invalid("分组名称不能为空"));
        }
        next.groups.push(group);
        for todo in todos {
            if next.todos.iter().any(|t| t.id == todo.id) {
                return Err(invalid(format!("待办“{}”已存在，无法恢复", todo.title)));
            }
            next.todos.push(todo);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    // ---------- 层级辅助 ----------

    fn todo_index(&self, id: &str) -> Option<usize> {
        self.todos.iter().position(|t| t.id == id)
    }

    fn is_completed_id(&self, id: &str) -> bool {
        self.todos
            .iter()
            .find(|t| t.id == id)
            .is_some_and(Todo::is_completed)
    }

    /// 直接子任务的 ID 列表（按当前存储顺序）。
    fn children_ids(&self, parent_id: &str) -> Vec<String> {
        self.todos
            .iter()
            .filter(|t| t.parent_id.as_deref().map(str::trim) == Some(parent_id))
            .map(|t| t.id.clone())
            .collect()
    }

    /// 所有上级的 ID（从直接上级开始向上）。
    fn ancestor_ids(&self, id: &str) -> Vec<String> {
        let mut result = Vec::new();
        let mut current = self
            .todos
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.parent_id.clone());
        while let Some(pid) = current {
            let Some(parent) = self.todos.iter().find(|t| t.id == pid) else {
                break;
            };
            result.push(parent.id.clone());
            current = parent.parent_id.clone();
        }
        result
    }

    /// 自身与全部子孙的 ID（先序，支持多层）。
    fn subtree_ids(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![id.to_string()];
        while let Some(cur) = stack.pop() {
            out.push(cur.clone());
            let children = self.children_ids(&cur);
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        out
    }
}

/// 追加一个时间流事件；时间早于上一条记录时钳制为上一条的时间，保证单调不减。
fn push_event(todo: &mut Todo, kind: TodoEventKind, now: i64) {
    let last_at = todo.events.last().map(|e| e.at).unwrap_or(now);
    todo.events.push(TodoEvent {
        kind,
        at: now.max(last_at),
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devpad-todo-test-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("todos.json")
    }

    fn sample() -> TodoStore {
        let mut store = TodoStore::with_inbox(1_000);
        let group = store.add_group("工作", 1_100).unwrap();
        store
            .add_todo(&group.id, "写周报", "包含本周进展", 1_200)
            .unwrap();
        store.add_todo("inbox", "买牛奶", "", 1_300).unwrap();
        store
    }

    #[test]
    fn load_missing_file_returns_default_then_inbox() {
        let path = temp_file("missing");
        let empty = TodoStore::load(&path).unwrap();
        assert!(empty.groups.is_empty());
        let store = TodoStore::load_or_init(&path).unwrap();
        assert_eq!(store.groups.len(), 1);
        assert_eq!(store.groups[0].id, "inbox");
        assert_eq!(store.groups[0].name, "收集箱");
        assert!(store.todos.is_empty());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_file("roundtrip");
        let store = sample();
        store.save(&path).unwrap();
        let loaded = TodoStore::load(&path).unwrap();
        assert_eq!(loaded.groups, store.groups);
        assert_eq!(loaded.todos, store.todos);
        assert_eq!(loaded.todos[0].created_at(), 1_200);
        assert!(!loaded.todos[0].is_completed());
    }

    #[test]
    fn add_group_validates_name() {
        let mut store = TodoStore::with_inbox(0);
        assert!(store.add_group("   ", 1).is_err());
        assert!(store.add_group("收集箱", 1).is_err());
        let g = store.add_group("  工作  ", 1).unwrap();
        assert_eq!(g.name, "工作");
        assert_eq!(g.created_at, 1);
        assert!(store.add_group("工作", 2).is_err());
        // 同毫秒内连续创建也不冲突
        let g1 = store.add_group("生活", 2).unwrap();
        let g2 = store.add_group("学习", 2).unwrap();
        assert_ne!(g1.id, g2.id);
    }

    #[test]
    fn rename_group_rejects_duplicates_and_unknown() {
        let mut store = TodoStore::with_inbox(0);
        let g = store.add_group("工作", 1).unwrap();
        assert!(store.rename_group("missing", "新名字").is_err());
        assert!(store.rename_group(&g.id, "  ").is_err());
        assert!(store.rename_group(&g.id, "收集箱").is_err());
        // 改成自己原来的名字是允许的
        store.rename_group(&g.id, "工作").unwrap();
        store.rename_group(&g.id, "项目").unwrap();
        assert_eq!(store.groups[1].name, "项目");
    }

    #[test]
    fn delete_group_cascades_and_keeps_last() {
        let mut store = sample();
        let work = store.groups[1].id.clone();
        store.delete_group(&work).unwrap();
        assert_eq!(store.groups.len(), 1);
        assert!(store.todos.iter().all(|t| t.group_id == "inbox"));
        assert!(store.delete_group("inbox").is_err());
        assert!(store.delete_group("missing").is_err());
    }

    #[test]
    fn add_todo_validates_group_and_title() {
        let mut store = TodoStore::with_inbox(0);
        assert!(store.add_todo("missing", "标题", "", 1).is_err());
        assert!(store.add_todo("inbox", "   ", "", 1).is_err());
        let todo = store.add_todo("inbox", "  任务  ", "  备注  ", 5).unwrap();
        assert_eq!(todo.title, "任务");
        assert_eq!(todo.notes, "备注");
        assert_eq!(todo.created_at(), 5);
        assert_eq!(todo.activated_at(), 5);
        assert_eq!(todo.completed_at(), None);
        assert_eq!(
            todo.events,
            vec![TodoEvent {
                kind: TodoEventKind::Created,
                at: 5
            }]
        );
    }

    #[test]
    fn toggle_builds_full_timeline() {
        let mut store = TodoStore::with_inbox(0);
        let todo = store.add_todo("inbox", "任务", "", 100).unwrap();

        assert!(store.toggle_todo(&todo.id, 200).unwrap());
        let t = &store.todos[0];
        assert!(t.is_completed());
        assert_eq!(t.created_at(), 100);
        assert_eq!(t.activated_at(), 100);
        assert_eq!(t.completed_at(), Some(200));

        // 重新激活：记录激活时间，完成时间清空
        assert!(!store.toggle_todo(&todo.id, 300).unwrap());
        let t = &store.todos[0];
        assert!(!t.is_completed());
        assert_eq!(t.activated_at(), 300);
        assert_eq!(t.completed_at(), None);

        // 再次完成
        assert!(store.toggle_todo(&todo.id, 400).unwrap());
        let t = &store.todos[0];
        assert_eq!(t.completed_at(), Some(400));
        let kinds: Vec<TodoEventKind> = t.events.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TodoEventKind::Created,
                TodoEventKind::Completed,
                TodoEventKind::Activated,
                TodoEventKind::Completed
            ]
        );
        store.validate().unwrap();
    }

    #[test]
    fn toggle_clamps_backwards_clock() {
        let mut store = TodoStore::with_inbox(0);
        let todo = store.add_todo("inbox", "任务", "", 1_000).unwrap();
        store.toggle_todo(&todo.id, 500).unwrap();
        assert_eq!(store.todos[0].completed_at(), Some(1_000));
        store.toggle_todo(&todo.id, 400).unwrap();
        assert_eq!(store.todos[0].activated_at(), 1_000);
        store.validate().unwrap();
    }

    #[test]
    fn update_and_delete_todo() {
        let mut store = sample();
        let group = store.groups[1].id.clone();
        let id = store.todos[0].id.clone();
        store
            .update_todo(&id, &group, " 新标题 ", " 新备注 ")
            .unwrap();
        assert_eq!(store.todos[0].title, "新标题");
        assert_eq!(store.todos[0].notes, "新备注");
        assert_eq!(store.todos[0].group_id, group);

        assert!(store.update_todo(&id, "missing", "标题", "").is_err());
        assert!(store.update_todo(&id, &group, "  ", "").is_err());
        assert!(store.update_todo("missing", &group, "标题", "").is_err());

        store.delete_todo(&id).unwrap();
        assert_eq!(store.todos.len(), 1);
        assert!(store.delete_todo(&id).is_err());
    }

    #[test]
    fn validate_rejects_bad_timeline_and_refs() {
        // 空时间流
        let mut store = sample();
        store.todos[0].events.clear();
        assert!(store.validate().is_err());

        // 第一条不是创建
        let mut store = sample();
        store.todos[0].events[0].kind = TodoEventKind::Completed;
        assert!(store.validate().is_err());

        // 连续两次完成
        let mut store = sample();
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Completed,
            at: 2_000,
        });
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Completed,
            at: 2_100,
        });
        assert!(store.validate().is_err());

        // 完成之后直接再次创建
        let mut store = sample();
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Completed,
            at: 2_000,
        });
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Created,
            at: 2_100,
        });
        assert!(store.validate().is_err());

        // 时间倒退
        let mut store = sample();
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Completed,
            at: 900,
        });
        assert!(store.validate().is_err());

        // 分组不存在 / 空标题 / 重复 ID
        let mut store = sample();
        store.todos[0].group_id = "missing".into();
        assert!(store.validate().is_err());

        let mut store = sample();
        store.todos[0].title = "  ".into();
        assert!(store.validate().is_err());

        let mut store = sample();
        store.todos[1].id = store.todos[0].id.clone();
        assert!(store.validate().is_err());

        // 有待办却没有分组
        let mut store = sample();
        store.groups.clear();
        assert!(store.validate().is_err());
    }

    #[test]
    fn save_refuses_invalid_store() {
        let path = temp_file("invalid");
        let mut store = sample();
        store.todos[0].events.push(TodoEvent {
            kind: TodoEventKind::Activated,
            at: 5_000,
        });
        assert!(store.save(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn load_corrupt_or_invalid_file_reports_error() {
        let path = temp_file("corrupt");
        fs::write(&path, "{ not json").unwrap();
        assert!(TodoStore::load(&path).is_err());

        let path = temp_file("bad-events");
        fs::write(
            &path,
            r#"{"groups":[{"id":"g","name":"G","createdAt":1}],"todos":[{"id":"t","groupId":"g","title":"x","events":[{"kind":"completed","at":1}]}]}"#,
        )
        .unwrap();
        assert!(TodoStore::load(&path).is_err());
    }

    #[test]
    fn events_serialize_with_camel_case_kinds() {
        let mut store = TodoStore::with_inbox(1);
        let todo = store.add_todo("inbox", "任务", "", 10).unwrap();
        store.toggle_todo(&todo.id, 20).unwrap();
        store.toggle_todo(&todo.id, 30).unwrap();
        let json = serde_json::to_string(&store).unwrap();
        assert!(json.contains("\"created\""));
        assert!(json.contains("\"completed\""));
        assert!(json.contains("\"activated\""));
        assert!(json.contains("\"createdAt\""));
        assert!(json.contains("\"groupId\""));
        let parsed: TodoStore = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.todos, store.todos);
    }
    #[test]
    fn add_subtask_validates_parent_and_supports_nesting() {
        let mut store = sample();
        let parent_id = store.todos[0].id.clone();
        let sub = store
            .add_subtask(&parent_id, "  子任务  ", " 备注 ", 1_500)
            .unwrap();
        assert_eq!(sub.parent_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(sub.group_id, store.todos[0].group_id);
        assert_eq!(sub.title, "子任务");
        assert_eq!(sub.created_at(), 1_500);

        assert!(store.add_subtask("missing", "x", "", 1_600).is_err());
        assert!(store.add_subtask(&parent_id, "  ", "", 1_600).is_err());

        // 支持多层拆解
        let grand = store.add_subtask(&sub.id, "孙任务", "", 1_700).unwrap();
        assert_eq!(grand.parent_id.as_deref(), Some(sub.id.as_str()));
        store.validate().unwrap();
    }

    #[test]
    fn completing_parent_cascades_to_descendants_and_reactivating_restores() {
        let mut store = TodoStore::with_inbox(0);
        let parent = store.add_todo("inbox", "大任务", "", 100).unwrap();
        let a = store.add_subtask(&parent.id, "子任务 A", "", 110).unwrap();
        let b = store.add_subtask(&parent.id, "子任务 B", "", 120).unwrap();
        let a1 = store.add_subtask(&a.id, "孙任务", "", 130).unwrap();

        // 完成大任务 → 所有未完成的子孙都自动完成，并记录完成事件
        assert!(store.toggle_todo(&parent.id, 200).unwrap());
        for id in [&parent.id, &a.id, &b.id, &a1.id] {
            let t = store.todos.iter().find(|t| &t.id == id).unwrap();
            assert!(t.is_completed(), "{id} 应已完成");
            assert_eq!(t.completed_at(), Some(200));
        }
        store.validate().unwrap();

        // 重新激活大任务 → 所有已完成的子孙都重新激活
        assert!(!store.toggle_todo(&parent.id, 300).unwrap());
        for id in [&parent.id, &a.id, &b.id, &a1.id] {
            let t = store.todos.iter().find(|t| &t.id == id).unwrap();
            assert!(!t.is_completed(), "{id} 应重新激活");
            assert_eq!(t.activated_at(), 300);
        }
        store.validate().unwrap();
    }

    #[test]
    fn completing_all_children_auto_completes_parent_chain() {
        let mut store = TodoStore::with_inbox(0);
        let root = store.add_todo("inbox", "根任务", "", 100).unwrap();
        let mid = store.add_subtask(&root.id, "中间任务", "", 110).unwrap();
        let a = store.add_subtask(&mid.id, "A", "", 120).unwrap();
        let b = store.add_subtask(&mid.id, "B", "", 130).unwrap();

        // 只完成 A：上级都不动
        assert!(store.toggle_todo(&a.id, 200).unwrap());
        assert!(
            !store
                .todos
                .iter()
                .find(|t| t.id == mid.id)
                .unwrap()
                .is_completed()
        );
        assert!(
            !store
                .todos
                .iter()
                .find(|t| t.id == root.id)
                .unwrap()
                .is_completed()
        );

        // 完成 B：中间任务与根任务自动完成
        assert!(store.toggle_todo(&b.id, 300).unwrap());
        let mid_t = store.todos.iter().find(|t| t.id == mid.id).unwrap();
        let root_t = store.todos.iter().find(|t| t.id == root.id).unwrap();
        assert!(mid_t.is_completed());
        assert_eq!(mid_t.completed_at(), Some(300));
        assert!(root_t.is_completed());
        assert_eq!(root_t.completed_at(), Some(300));
        store.validate().unwrap();

        // 重新激活其中一个子任务：上级自动重新激活，另一个子任务保持完成
        assert!(!store.toggle_todo(&a.id, 400).unwrap());
        assert!(
            !store
                .todos
                .iter()
                .find(|t| t.id == mid.id)
                .unwrap()
                .is_completed()
        );
        assert!(
            !store
                .todos
                .iter()
                .find(|t| t.id == root.id)
                .unwrap()
                .is_completed()
        );
        assert!(
            store
                .todos
                .iter()
                .find(|t| t.id == b.id)
                .unwrap()
                .is_completed()
        );
        store.validate().unwrap();

        // 再完成 A：又全部完成，上级自动完成
        assert!(store.toggle_todo(&a.id, 500).unwrap());
        assert!(
            store
                .todos
                .iter()
                .find(|t| t.id == root.id)
                .unwrap()
                .is_completed()
        );
        assert_eq!(
            store
                .todos
                .iter()
                .find(|t| t.id == root.id)
                .unwrap()
                .completed_at(),
            Some(500)
        );
        store.validate().unwrap();
    }

    #[test]
    fn adding_subtask_to_completed_parent_reactivates_chain() {
        let mut store = TodoStore::with_inbox(0);
        let root = store.add_todo("inbox", "根任务", "", 100).unwrap();
        let parent = store.add_subtask(&root.id, "大任务", "", 110).unwrap();
        let a = store.add_subtask(&parent.id, "A", "", 120).unwrap();
        store.toggle_todo(&root.id, 200).unwrap();
        assert!(
            store
                .todos
                .iter()
                .find(|t| t.id == root.id)
                .unwrap()
                .is_completed()
        );
        assert!(
            store
                .todos
                .iter()
                .find(|t| t.id == parent.id)
                .unwrap()
                .is_completed()
        );

        let b = store.add_subtask(&parent.id, "B", "", 300).unwrap();
        let p = store.todos.iter().find(|t| t.id == parent.id).unwrap();
        assert!(!p.is_completed());
        assert_eq!(p.activated_at(), 300);
        let r = store.todos.iter().find(|t| t.id == root.id).unwrap();
        assert!(!r.is_completed());
        assert_eq!(r.activated_at(), 300);
        // 原已完成子任务保持完成，新子任务进行中
        assert!(
            store
                .todos
                .iter()
                .find(|t| t.id == a.id)
                .unwrap()
                .is_completed()
        );
        assert!(
            !store
                .todos
                .iter()
                .find(|t| t.id == b.id)
                .unwrap()
                .is_completed()
        );
        store.validate().unwrap();
    }

    #[test]
    fn updating_parent_group_moves_subtasks_and_subtask_group_follows_parent() {
        let mut store = sample();
        let work = store.groups[1].id.clone();
        let inbox_todo = store.todos[1].id.clone();
        let sub = store.add_subtask(&inbox_todo, "子任务", "", 1_400).unwrap();
        // 子任务传入别的分组也会被强制跟随上级
        store.update_todo(&sub.id, &work, "子任务改名", "").unwrap();
        let sub_now = store.todos.iter().find(|t| t.id == sub.id).unwrap();
        assert_eq!(sub_now.group_id, "inbox");
        assert_eq!(sub_now.title, "子任务改名");
        // 上级换分组 → 子任务一起迁移
        store.update_todo(&inbox_todo, &work, "买牛奶", "").unwrap();
        assert_eq!(
            store
                .todos
                .iter()
                .find(|t| t.id == inbox_todo)
                .unwrap()
                .group_id,
            work
        );
        assert_eq!(
            store
                .todos
                .iter()
                .find(|t| t.id == sub.id)
                .unwrap()
                .group_id,
            work
        );
        // 子任务编辑不存在的分组也被忽略
        store
            .update_todo(&sub.id, "missing", "子任务改名", "")
            .unwrap();
        store.validate().unwrap();
    }

    #[test]
    fn editing_completed_todo_keeps_timeline() {
        let mut store = TodoStore::with_inbox(0);
        let todo = store.add_todo("inbox", "旧标题", "旧备注", 100).unwrap();
        store.toggle_todo(&todo.id, 200).unwrap();
        let events_before = store.todos[0].events.clone();

        // 已完成任务可直接编辑内容与分组，不改变状态与时间流
        let work = store.add_group("工作", 250).unwrap();
        store
            .update_todo(&todo.id, &work.id, "新标题", "完成后的补充备注")
            .unwrap();
        let t = &store.todos[0];
        assert!(t.is_completed());
        assert_eq!(t.title, "新标题");
        assert_eq!(t.notes, "完成后的补充备注");
        assert_eq!(t.group_id, work.id);
        assert_eq!(t.events, events_before);
        store.validate().unwrap();
    }

    #[test]
    fn deleting_todo_cascades_to_subtasks() {
        let mut store = TodoStore::with_inbox(0);
        let parent = store.add_todo("inbox", "大任务", "", 100).unwrap();
        let a = store.add_subtask(&parent.id, "A", "", 110).unwrap();
        let a1 = store.add_subtask(&a.id, "A1", "", 120).unwrap();
        let other = store.add_todo("inbox", "其他", "", 130).unwrap();
        store.delete_todo(&parent.id).unwrap();
        assert_eq!(store.todos.len(), 1);
        assert_eq!(store.todos[0].id, other.id);
        assert!(store.todos.iter().all(|t| t.id != a.id && t.id != a1.id));
        assert!(store.delete_todo(&parent.id).is_err());
        store.validate().unwrap();
    }

    #[test]
    fn validate_rejects_bad_parent_links() {
        // 上级不存在
        let mut store = sample();
        store.todos[0].parent_id = Some("missing".into());
        assert!(store.validate().is_err());

        // 上级 ID 为空白
        let mut store = sample();
        store.todos[0].parent_id = Some("  ".into());
        assert!(store.validate().is_err());

        // 自己作为上级
        let mut store = sample();
        let id = store.todos[0].id.clone();
        store.todos[0].parent_id = Some(id);
        assert!(store.validate().is_err());

        // 循环引用
        let mut store = TodoStore::with_inbox(0);
        let a = store.add_todo("inbox", "A", "", 1).unwrap();
        let b = store.add_subtask(&a.id, "B", "", 2).unwrap();
        store
            .todos
            .iter_mut()
            .find(|t| t.id == a.id)
            .unwrap()
            .parent_id = Some(b.id.clone());
        assert!(store.validate().is_err());

        // 分组不一致
        let mut store = sample();
        let work = store.groups[1].id.clone();
        let inbox_id = store.todos[1].id.clone();
        let sub = store.add_subtask(&inbox_id, "子", "", 1_400).unwrap();
        store
            .todos
            .iter_mut()
            .find(|t| t.id == sub.id)
            .unwrap()
            .group_id = work;
        assert!(store.validate().is_err());
    }

    #[test]
    fn old_data_without_parent_id_still_loads() {
        let json = r#"{"groups":[{"id":"g","name":"G","createdAt":1}],"todos":[{"id":"t","groupId":"g","title":"x","events":[{"kind":"created","at":1}]}]}"#;
        let store: TodoStore = serde_json::from_str(json).unwrap();
        assert_eq!(store.todos[0].parent_id, None);
        assert_eq!(store.todos[0].due_at, None);
        store.validate().unwrap();
    }

    #[test]
    fn due_date_can_be_set_updated_and_cleared() {
        let mut store = TodoStore::with_inbox(0);
        let todo = store
            .add_todo_with_due("inbox", "交报告", "", Some(9_000), 100)
            .unwrap();
        assert_eq!(todo.due_at, Some(9_000));

        // 普通更新保留原有截止时间
        store
            .update_todo(&todo.id, "inbox", "交周报", "备注")
            .unwrap();
        assert_eq!(store.todos[0].due_at, Some(9_000));

        // 带截止时间的更新可以修改或清除
        store
            .update_todo_with_due(&todo.id, "inbox", "交周报", "备注", Some(12_000))
            .unwrap();
        assert_eq!(store.todos[0].due_at, Some(12_000));
        store
            .update_todo_with_due(&todo.id, "inbox", "交周报", "备注", None)
            .unwrap();
        assert_eq!(store.todos[0].due_at, None);

        // 负数截止时间被拒绝，且不产生副作用
        assert!(
            store
                .add_todo_with_due("inbox", "非法", "", Some(-1), 200)
                .is_err()
        );
        assert!(
            store
                .update_todo_with_due(&todo.id, "inbox", "交周报", "备注", Some(-5))
                .is_err()
        );
        assert_eq!(store.todos.len(), 1);
        assert_eq!(store.todos[0].due_at, None);
        store.validate().unwrap();
    }

    #[test]
    fn restore_deleted_subtree_keeps_timeline() {
        let mut store = TodoStore::with_inbox(0);
        let parent = store.add_todo("inbox", "大任务", "", 100).unwrap();
        let child = store.add_subtask(&parent.id, "子任务", "", 200).unwrap();
        store.toggle_todo(&child.id, 300).unwrap();
        store.toggle_todo(&parent.id, 400).unwrap();
        let snapshot = store.todos.clone();
        store.delete_todo(&parent.id).unwrap();
        assert!(store.todos.is_empty());

        // 校验失败（分组不存在）时整体不生效
        let mut bad = snapshot.clone();
        bad[0].group_id = "missing".into();
        assert!(store.restore_todos(bad).is_err());
        assert!(store.todos.is_empty());

        store.restore_todos(snapshot.clone()).unwrap();
        assert_eq!(store.todos, snapshot);
        store.validate().unwrap();

        // 重复恢复被拒绝，且不影响已恢复的数据
        assert!(store.restore_todos(snapshot).is_err());
        assert_eq!(store.todos.len(), 2);
    }

    #[test]
    fn restore_deleted_subtask_under_existing_parent() {
        let mut store = TodoStore::with_inbox(0);
        let parent = store.add_todo("inbox", "父", "", 10).unwrap();
        let child = store.add_subtask(&parent.id, "子", "", 20).unwrap();
        let snapshot = child.clone();
        store.delete_todo(&child.id).unwrap();
        store.restore_todos(vec![snapshot]).unwrap();
        assert_eq!(store.todos.len(), 2);
        assert_eq!(store.todos[1].id, child.id);
        assert_eq!(
            store.todos[1].parent_id.as_deref(),
            Some(parent.id.as_str())
        );
        store.validate().unwrap();
    }

    #[test]
    fn restore_deleted_group_and_its_todos() {
        let mut store = sample();
        let group = store.groups[1].clone();
        let todos: Vec<Todo> = store
            .todos
            .iter()
            .filter(|t| t.group_id == group.id)
            .cloned()
            .collect();
        assert!(!todos.is_empty());
        store.delete_group(&group.id).unwrap();
        assert!(store.groups.iter().all(|g| g.id != group.id));

        // 分组尚未恢复时，直接恢复其中的待办应失败
        assert!(store.restore_todos(todos.clone()).is_err());
        assert!(store.todos.iter().all(|t| t.group_id != group.id));

        store.restore_group(group.clone(), todos.clone()).unwrap();
        assert!(
            store
                .groups
                .iter()
                .any(|g| g.id == group.id && g.name == group.name)
        );
        assert_eq!(
            store
                .todos
                .iter()
                .filter(|t| t.group_id == group.id)
                .count(),
            todos.len()
        );
        store.validate().unwrap();

        // 重复恢复分组被拒绝，且不产生重复待办
        let group_id = group.id.clone();
        let before = store.todos.len();
        assert!(store.restore_group(group, todos).is_err());
        assert_eq!(store.todos.len(), before);
        assert_eq!(
            store
                .todos
                .iter()
                .filter(|t| t.group_id == group_id)
                .count(),
            before - 1
        );
    }
}
