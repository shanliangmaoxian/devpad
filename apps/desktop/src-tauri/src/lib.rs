use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use devpad_core::localfs::{self, FsEntry, FsHit, FsListing, FsLocation, FsPreview};
use devpad_core::markdown::{self, Rendered};
use devpad_core::notes::{NoteIndex, SearchHit};
use devpad_core::pathkey;
use devpad_core::sftp::{self, SftpAuth, SftpListing, SftpTarget};
use devpad_core::ssh_secrets::SecretStore;
use devpad_core::ssh_store::SshStore;
use devpad_core::terminal::{Terminal, TerminalEvent, TerminalSpec};
use devpad_core::todo::{self, Todo, TodoGroup, TodoStore};
use devpad_core::transfer::{ExportBundle, ImportMode, ImportSummary};
use devpad_core::workspace::{FileEntry, MoveResult, TextFile, Workspace};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{Manager, State};

#[derive(Default)]
struct AppState {
    workspace: Mutex<Option<Workspace>>,
    notes: Mutex<NoteIndex>,
    terminals: Mutex<HashMap<u32, Arc<Terminal>>>,
    next_terminal: AtomicU32,
    /// 串行化对 `secrets.json` 的读改写，避免并发保存互相覆盖
    secrets_lock: Mutex<()>,
    /// 串行化对待办文件 `todos.json` 的读改写
    todo_lock: Mutex<()>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceInfo {
    root: String,
    name: String,
    note_count: usize,
}

/// 目录选择器的返回结果。`key` 是绝对路径的无损编码，前端原样回传。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PickedDir {
    key: String,
    display: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowseResult {
    key: String,
    display: String,
    parent_key: Option<String>,
    entries: Vec<BrowseEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowseEntry {
    name: String,
    key: String,
    is_dir: bool,
}

/// 终端通过 Channel 回传的消息：`data` 为 base64 编码的原始字节块，避免在 IPC 层截断多字节 UTF-8。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum TerminalMessage {
    Data { data: String },
    Exit,
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, String> {
    mutex.lock().map_err(|_| "内部状态锁已中毒".to_string())
}

fn with_workspace<T>(
    state: &AppState,
    f: impl FnOnce(&Workspace) -> devpad_core::Result<T>,
) -> Result<T, String> {
    let guard = lock(&state.workspace)?;
    let ws = guard.as_ref().ok_or_else(|| "尚未打开工作区".to_string())?;
    f(ws).map_err(|e| e.to_string())
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// 绝对路径的展示文本：逐段用 GB18030 兜底解码，避免非 UTF-8 文件名变成替换符。
fn display_abs(path: &Path) -> String {
    localfs::display_path(path)
}

/// 应用内目录选择器：返回起始目录（用户主目录）。
#[tauri::command]
fn default_workspace_dir() -> PickedDir {
    let home = home_dir();
    PickedDir {
        key: pathkey::encode(&home),
        display: display_abs(&home),
    }
}

/// 把路径键或用户输入的路径文本解析成绝对路径（支持 `~` 展开）。
fn resolve_fs_target(
    path_key: Option<String>,
    typed_path: Option<String>,
) -> Result<PathBuf, String> {
    match typed_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(text) => {
            if text == "~" {
                Ok(home_dir())
            } else if let Some(rest) = text.strip_prefix("~/") {
                Ok(home_dir().join(rest))
            } else {
                Ok(PathBuf::from(text))
            }
        }
        None => match path_key.filter(|k| !k.is_empty()) {
            Some(key) => pathkey::decode(&key).map_err(|e| e.to_string()),
            None => Ok(home_dir()),
        },
    }
}

fn decode_keys(keys: &[String]) -> Result<Vec<PathBuf>, String> {
    keys.iter()
        .map(|k| pathkey::decode(k).map_err(|e| e.to_string()))
        .collect()
}

/// 应用内目录 / 文件选择器：列出指定目录下的子目录；`include_files` 为 true 时同时列出文件。
///
/// - `path_key`：来自上一次 `browse_dir` / 条目点击的路径键（无损）；
/// - `typed_path`：用户在输入框里手动键入的路径文本。
#[tauri::command]
fn browse_dir(
    path_key: Option<String>,
    typed_path: Option<String>,
    include_files: Option<bool>,
) -> Result<BrowseResult, String> {
    let include_files = include_files.unwrap_or(false);
    let target = resolve_fs_target(path_key, typed_path)?;
    let dir = target
        .canonicalize()
        .map_err(|e| format!("无法打开目录 {}: {e}", display_abs(&target)))?;
    if !dir.is_dir() {
        return Err(format!("不是目录: {}", display_abs(&dir)));
    }

    let mut entries: Vec<BrowseEntry> = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("读取目录失败: {e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir && !include_files {
            continue;
        }
        let name = pathkey::display_name(&entry.file_name());
        if name.starts_with('.') {
            continue;
        }
        entries.push(BrowseEntry {
            name,
            key: pathkey::encode(&entry.path()),
            is_dir,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(BrowseResult {
        parent_key: dir.parent().map(pathkey::encode),
        display: display_abs(&dir),
        key: pathkey::encode(&dir),
        entries,
    })
}

// ---------- 本地文件管理 ----------

/// 列出任意本地目录；`path_key` / `typed_path` 二选一，均为空时返回用户主目录。
#[tauri::command]
fn fs_list(
    path_key: Option<String>,
    typed_path: Option<String>,
    include_hidden: Option<bool>,
) -> Result<FsListing, String> {
    let target = resolve_fs_target(path_key, typed_path)?;
    localfs::list_dir(&target, include_hidden.unwrap_or(false)).map_err(|e| e.to_string())
}

/// 左侧快捷位置（主目录 / 桌面 / 下载 / 文档 / 当前工作区）。
#[tauri::command]
fn fs_locations(state: State<'_, AppState>) -> Result<Vec<FsLocation>, String> {
    let workspace = lock(&state.workspace)?
        .as_ref()
        .map(|ws| ws.root().to_path_buf());
    Ok(localfs::locations(workspace.as_deref()))
}

/// 在指定目录下新建文件或文件夹。
#[tauri::command]
fn fs_create(parent_key: String, name: String, is_dir: bool) -> Result<FsEntry, String> {
    let parent = pathkey::decode(&parent_key).map_err(|e| e.to_string())?;
    localfs::create_entry(&parent, &name, is_dir).map_err(|e| e.to_string())
}

/// 重命名文件或文件夹。
#[tauri::command]
fn fs_rename(key: String, new_name: String) -> Result<FsEntry, String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    localfs::rename_entry(&path, &new_name).map_err(|e| e.to_string())
}

/// 复制文件 / 文件夹到目标目录（`overwrite` 为 true 时覆盖同名项）。
#[tauri::command]
async fn fs_copy(
    sources: Vec<String>,
    dest_dir_key: String,
    overwrite: Option<bool>,
) -> Result<Vec<FsEntry>, String> {
    let sources = decode_keys(&sources)?;
    let dest = pathkey::decode(&dest_dir_key).map_err(|e| e.to_string())?;
    let overwrite = overwrite.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let created = localfs::copy_into(&sources, &dest, overwrite).map_err(|e| e.to_string())?;
        created
            .iter()
            .map(|p| localfs::entry_from_path(p).map_err(|e| e.to_string()))
            .collect::<Result<Vec<FsEntry>, String>>()
    })
    .await
    .map_err(|e| format!("复制任务执行失败: {e}"))?
}

/// 移动文件 / 文件夹到目标目录（`overwrite` 为 true 时覆盖同名项）。
#[tauri::command]
async fn fs_move(
    sources: Vec<String>,
    dest_dir_key: String,
    overwrite: Option<bool>,
) -> Result<Vec<FsEntry>, String> {
    let sources = decode_keys(&sources)?;
    let dest = pathkey::decode(&dest_dir_key).map_err(|e| e.to_string())?;
    let overwrite = overwrite.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let moved = localfs::move_into(&sources, &dest, overwrite).map_err(|e| e.to_string())?;
        moved
            .iter()
            .map(|p| localfs::entry_from_path(p).map_err(|e| e.to_string()))
            .collect::<Result<Vec<FsEntry>, String>>()
    })
    .await
    .map_err(|e| format!("移动任务执行失败: {e}"))?
}

/// 把文件 / 文件夹移到系统废纸篓。
#[tauri::command]
async fn fs_trash(keys: Vec<String>) -> Result<(), String> {
    let paths = decode_keys(&keys)?;
    tauri::async_runtime::spawn_blocking(move || {
        localfs::trash_paths(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("移入废纸篓任务执行失败: {e}"))?
}

/// 永久删除文件 / 文件夹（不经过废纸篓）。
#[tauri::command]
async fn fs_delete(keys: Vec<String>) -> Result<(), String> {
    let paths = decode_keys(&keys)?;
    tauri::async_runtime::spawn_blocking(move || {
        localfs::remove_permanently(&paths).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("删除任务执行失败: {e}"))?
}

/// 在指定目录下递归按名称搜索。
#[tauri::command]
async fn fs_search(
    dir_key: String,
    query: String,
    include_hidden: Option<bool>,
) -> Result<Vec<FsHit>, String> {
    let dir = pathkey::decode(&dir_key).map_err(|e| e.to_string())?;
    let include_hidden = include_hidden.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        localfs::search_dir(&dir, &query, include_hidden).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("搜索任务执行失败: {e}"))?
}

/// 读取文件预览（文本 / 图片 / 二进制 / 目录）。
#[tauri::command]
async fn fs_preview(key: String) -> Result<FsPreview, String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || localfs::preview(&path).map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("预览任务执行失败: {e}"))?
}

/// 用系统默认应用打开文件或文件夹。
#[tauri::command]
fn fs_open(key: String) -> Result<(), String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    if !path.exists() {
        return Err(format!("文件不存在: {}", display_abs(&path)));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("无法打开: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(&path)
            .spawn()
            .map_err(|e| format!("无法打开: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("无法打开: {e}"))?;
    }
    Ok(())
}

/// 在系统文件管理器中显示（macOS 访达 / Windows 资源管理器 / Linux 默认文件管理器）。
#[tauri::command]
fn fs_reveal(key: String) -> Result<(), String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    if !path.exists() {
        return Err(format!("文件不存在: {}", display_abs(&path)));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("无法在访达中显示: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map_err(|e| format!("无法打开资源管理器: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = if path.is_dir() {
            path.clone()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or(path.clone())
        };
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("无法打开文件管理器: {e}"))?;
    }
    Ok(())
}

/// 在系统终端中打开该目录（文件则打开其所在目录）。
#[tauri::command]
fn fs_open_terminal(key: String) -> Result<(), String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    if !path.exists() {
        return Err(format!("路径不存在: {}", display_abs(&path)));
    }
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or(path)
    };
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-a", "Terminal"])
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("无法打开终端: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "cmd"])
            .current_dir(&dir)
            .spawn()
            .map_err(|e| format!("无法打开终端: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("x-terminal-emulator")
            .current_dir(&dir)
            .spawn()
            .map_err(|e| format!("无法打开终端: {e}"))?;
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceFile {
    key: String,
    path: String,
    name: String,
}

/// 判断路径是否位于当前笔记工作区内；是则返回它在工作区中的相对路径键与展示路径。
#[tauri::command]
fn fs_workspace_file(
    state: State<'_, AppState>,
    key: String,
) -> Result<Option<WorkspaceFile>, String> {
    let path = pathkey::decode(&key).map_err(|e| e.to_string())?;
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("无法定位文件 {}: {e}", display_abs(&path)))?;
    let guard = lock(&state.workspace)?;
    let Some(ws) = guard.as_ref() else {
        return Ok(None);
    };
    let Ok(rel) = canonical.strip_prefix(ws.root()) else {
        return Ok(None);
    };
    if rel.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(WorkspaceFile {
        key: pathkey::encode(rel),
        path: display_abs(rel),
        name: rel
            .file_name()
            .map(pathkey::display_name)
            .unwrap_or_else(|| display_abs(rel)),
    }))
}

#[tauri::command]
fn open_workspace(state: State<'_, AppState>, path_key: String) -> Result<WorkspaceInfo, String> {
    let root = pathkey::decode(&path_key).map_err(|e| e.to_string())?;
    let ws = Workspace::open(&root).map_err(|e| e.to_string())?;
    let index = NoteIndex::build(ws.root()).map_err(|e| e.to_string())?;
    let info = WorkspaceInfo {
        root: display_abs(ws.root()),
        name: ws.name(),
        note_count: index.len(),
    };
    *lock(&state.workspace)? = Some(ws);
    *lock(&state.notes)? = index;
    Ok(info)
}

#[tauri::command]
fn list_dir(state: State<'_, AppState>, key: String) -> Result<Vec<FileEntry>, String> {
    with_workspace(&state, |ws| ws.list_dir_key(&key))
}

#[tauri::command]
fn read_file(state: State<'_, AppState>, key: String) -> Result<TextFile, String> {
    with_workspace(&state, |ws| ws.read_text_key(&key))
}

#[tauri::command]
fn write_file(
    state: State<'_, AppState>,
    key: String,
    content: String,
    encoding: Option<String>,
    has_bom: Option<bool>,
) -> Result<(), String> {
    with_workspace(&state, |ws| {
        ws.write_text_key(
            &key,
            &content,
            encoding.as_deref(),
            has_bom.unwrap_or(false),
        )
    })
}

#[tauri::command]
fn create_entry(
    state: State<'_, AppState>,
    base_key: Option<String>,
    name: String,
    is_dir: bool,
) -> Result<FileEntry, String> {
    let base_key = base_key.unwrap_or_default();
    with_workspace(&state, |ws| ws.create_entry(&base_key, &name, is_dir))
}

#[tauri::command]
fn rename_entry(
    state: State<'_, AppState>,
    key: String,
    new_name: String,
) -> Result<FileEntry, String> {
    with_workspace(&state, |ws| ws.rename_entry(&key, &new_name))
}

#[tauri::command]
fn delete_entry(state: State<'_, AppState>, key: String) -> Result<(), String> {
    with_workspace(&state, |ws| ws.delete_entry(&key))
}

/// 把文件或文件夹移动到另一个目录下（`target_key` 为空串表示工作区根目录）。
/// `open_key` 是当前编辑器打开的文件，若位于被移动项内，返回其新路径键。
#[tauri::command]
fn move_entry(
    state: State<'_, AppState>,
    key: String,
    target_key: String,
    open_key: Option<String>,
) -> Result<MoveResult, String> {
    with_workspace(&state, |ws| {
        ws.move_entry(&key, &target_key, open_key.as_deref())
    })
}

#[tauri::command]
fn render_markdown(source: String) -> Rendered {
    markdown::render(&source)
}

#[tauri::command]
fn search_notes(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<SearchHit>, String> {
    let notes = lock(&state.notes)?;
    Ok(notes.search(&query, limit.unwrap_or(30).min(100)))
}

#[tauri::command]
fn reindex_notes(state: State<'_, AppState>) -> Result<usize, String> {
    let root = {
        let guard = lock(&state.workspace)?;
        guard
            .as_ref()
            .ok_or_else(|| "尚未打开工作区".to_string())?
            .root()
            .to_path_buf()
    };
    let index = NoteIndex::build(&root).map_err(|e| e.to_string())?;
    let count = index.len();
    *lock(&state.notes)? = index;
    Ok(count)
}

fn ssh_store_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("ssh.json"))
        .map_err(|e| format!("无法定位应用配置目录: {e}"))
}

/// 读取已保存的 SSH 分组与连接（文件不存在时返回空配置）。
#[tauri::command]
fn load_ssh_store(app: tauri::AppHandle) -> Result<SshStore, String> {
    let path = ssh_store_path(&app)?;
    SshStore::load(&path).map_err(|e| e.to_string())
}

/// 校验并保存 SSH 分组与连接。
#[tauri::command]
fn save_ssh_store(app: tauri::AppHandle, store: SshStore) -> Result<(), String> {
    let path = ssh_store_path(&app)?;
    store.save(&path).map_err(|e| e.to_string())
}

/// 本地保存 SSH 服务器密码的文件：应用配置目录下的 `secrets.json`（AES-256-GCM 加密，
/// 密钥在同目录 `secrets.key`，两个文件权限均为 0600）。
fn secrets_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("secrets.json"))
        .map_err(|e| format!("无法定位应用配置目录: {e}"))
}

/// 保存某条连接的服务器登录密码到本地加密文件 `secrets.json`。
#[tauri::command]
fn save_ssh_password(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conn_id: String,
    password: String,
) -> Result<(), String> {
    let id = conn_id.trim();
    if id.is_empty() {
        return Err("连接 ID 不能为空".into());
    }
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let path = secrets_path(&app)?;
    let _guard = lock(&state.secrets_lock)?;
    let mut store = SecretStore::load(&path).map_err(|e| e.to_string())?;
    store.set(id, &password);
    store.save(&path).map_err(|e| e.to_string())
}

/// 删除某条连接已保存的服务器密码。
#[tauri::command]
fn delete_ssh_password(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conn_id: String,
) -> Result<(), String> {
    let path = secrets_path(&app)?;
    let _guard = lock(&state.secrets_lock)?;
    let mut store = SecretStore::load(&path).map_err(|e| e.to_string())?;
    if store.remove(&conn_id) {
        store.save(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 返回给定连接 ID 中已保存密码的那些（用于界面显示钥匙标记与表单提示）。
#[tauri::command]
fn ssh_password_saved(app: tauri::AppHandle, conn_ids: Vec<String>) -> Vec<String> {
    let Ok(path) = secrets_path(&app) else {
        return Vec::new();
    };
    let Ok(store) = SecretStore::load(&path) else {
        return Vec::new();
    };
    conn_ids
        .into_iter()
        .filter(|id| store.contains(id))
        .collect()
}

fn spawn_terminal(
    state: &AppState,
    spec: TerminalSpec,
    cols: u16,
    rows: u16,
    on_output: Channel<TerminalMessage>,
) -> Result<u32, String> {
    let term = Terminal::spawn(&spec, cols, rows, move |event| {
        let msg = match event {
            TerminalEvent::Data(bytes) => TerminalMessage::Data {
                data: B64.encode(bytes),
            },
            TerminalEvent::Closed => TerminalMessage::Exit,
        };
        let _ = on_output.send(msg);
    })
    .map_err(|e| e.to_string())?;
    let id = state.next_terminal.fetch_add(1, Ordering::SeqCst);
    lock(&state.terminals)?.insert(id, Arc::new(term));
    Ok(id)
}

#[tauri::command]
fn terminal_open_local(
    state: State<'_, AppState>,
    cols: u16,
    rows: u16,
    on_output: Channel<TerminalMessage>,
) -> Result<u32, String> {
    let cwd = lock(&state.workspace)?
        .as_ref()
        .map(|ws| ws.root().to_path_buf());
    let spec = TerminalSpec::local(cwd);
    spawn_terminal(&state, spec, cols, rows, on_output)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn terminal_open_ssh(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conn_id: Option<String>,
    host: String,
    user: Option<String>,
    port: Option<u16>,
    identity: Option<String>,
    cols: u16,
    rows: u16,
    on_output: Channel<TerminalMessage>,
) -> Result<u32, String> {
    let port = port.unwrap_or(22);
    let conn_id = conn_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let secrets_file = secrets_path(&app)?;
    let has_saved = conn_id.is_some_and(|id| {
        SecretStore::load(&secrets_file)
            .map(|store| store.contains(id))
            .unwrap_or(false)
    });
    // 若该连接在本地 secrets.json 里存有密码，则让 ssh 通过 askpass 自动取密码，无需手动输入；
    // 否则走普通 ssh，密码由终端交互输入或使用密钥认证。
    let spec = match conn_id {
        Some(id) if has_saved => {
            let askpass =
                std::env::current_exe().map_err(|e| format!("无法定位当前程序路径: {e}"))?;
            TerminalSpec::ssh_with_askpass(
                &host,
                user.as_deref(),
                port,
                identity.as_deref(),
                None,
                &askpass,
                id,
                &secrets_file,
            )
            .map_err(|e| e.to_string())?
        }
        _ => TerminalSpec::ssh(&host, user.as_deref(), port, identity.as_deref(), None)
            .map_err(|e| e.to_string())?,
    };
    spawn_terminal(&state, spec, cols, rows, on_output)
}

#[tauri::command]
fn terminal_write(state: State<'_, AppState>, id: u32, data: String) -> Result<(), String> {
    let term = lock(&state.terminals)?
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("终端会话不存在: {id}"))?;
    term.write(data.as_bytes()).map_err(|e| e.to_string())
}

#[tauri::command]
fn terminal_resize(
    state: State<'_, AppState>,
    id: u32,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let term = lock(&state.terminals)?
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("终端会话不存在: {id}"))?;
    term.resize(cols, rows).map_err(|e| e.to_string())
}

#[tauri::command]
fn terminal_close(state: State<'_, AppState>, id: u32) -> Result<(), String> {
    let term = lock(&state.terminals)?.remove(&id);
    if let Some(term) = term {
        term.kill().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 前端传入的 SFTP 连接目标。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SftpTargetInput {
    conn_id: Option<String>,
    host: String,
    user: Option<String>,
    port: Option<u16>,
    identity: Option<String>,
}

impl SftpTargetInput {
    fn into_target(self) -> SftpTarget {
        SftpTarget {
            host: self.host,
            user: self.user.filter(|s| !s.trim().is_empty()),
            port: self.port.filter(|p| *p != 0).unwrap_or(22),
            identity: self.identity.filter(|s| !s.trim().is_empty()),
        }
    }
}

/// 构造 SFTP 的 askpass 认证信息：该连接在本地 secrets.json 存有密码时自动提供密码，
/// 否则返回 None（走密钥 / ssh-agent 认证）。
fn sftp_auth(app: &tauri::AppHandle, conn_id: Option<&str>) -> Result<Option<SftpAuth>, String> {
    let conn_id = conn_id.map(str::trim).filter(|id| !id.is_empty());
    let secrets_file = secrets_path(app)?;
    let has_saved = conn_id.is_some_and(|id| {
        SecretStore::load(&secrets_file)
            .map(|store| store.contains(id))
            .unwrap_or(false)
    });
    match conn_id {
        Some(id) if has_saved => {
            let askpass =
                std::env::current_exe().map_err(|e| format!("无法定位当前程序路径: {e}"))?;
            Ok(Some(SftpAuth {
                askpass_program: askpass,
                conn_id: id.to_string(),
                secrets_file,
            }))
        }
        _ => Ok(None),
    }
}

/// 在阻塞线程池中执行 SFTP 操作，避免文件传输阻塞界面与事件循环。
async fn run_sftp<T, F>(app: tauri::AppHandle, target: SftpTargetInput, op: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&SftpTarget, Option<&SftpAuth>) -> devpad_core::Result<T> + Send + 'static,
{
    let conn_id = target.conn_id.clone();
    let target = target.into_target();
    let auth = sftp_auth(&app, conn_id.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || {
        op(&target, auth.as_ref()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("SFTP 任务执行失败: {e}"))?
}

/// 列出远程目录；`path` 为空时列出登录主目录。
#[tauri::command]
async fn sftp_list(
    app: tauri::AppHandle,
    target: SftpTargetInput,
    path: Option<String>,
) -> Result<SftpListing, String> {
    run_sftp(app, target, move |t, auth| {
        sftp::list_dir(t, path.as_deref(), auth)
    })
    .await
}

/// 上传本地文件（`local_key` 为路径键）到远程目录，返回远程完整路径。
#[tauri::command]
async fn sftp_upload(
    app: tauri::AppHandle,
    target: SftpTargetInput,
    local_key: String,
    remote_dir: String,
) -> Result<String, String> {
    let local = pathkey::decode(&local_key).map_err(|e| e.to_string())?;
    run_sftp(app, target, move |t, auth| {
        sftp::upload(t, &local, &remote_dir, auth)
    })
    .await
}

/// 下载远程文件到本地目录（`local_dir_key` 为路径键），返回保存后的本地路径。
#[tauri::command]
async fn sftp_download(
    app: tauri::AppHandle,
    target: SftpTargetInput,
    remote_path: String,
    local_dir_key: String,
    overwrite: bool,
) -> Result<String, String> {
    let local_dir = pathkey::decode(&local_dir_key).map_err(|e| e.to_string())?;
    let saved = run_sftp(app, target, move |t, auth| {
        sftp::download(t, &remote_path, &local_dir, overwrite, auth)
    })
    .await?;
    Ok(display_abs(&saved))
}

/// 在远程新建文件夹。
#[tauri::command]
async fn sftp_mkdir(
    app: tauri::AppHandle,
    target: SftpTargetInput,
    remote_path: String,
) -> Result<(), String> {
    run_sftp(app, target, move |t, auth| {
        sftp::mkdir(t, &remote_path, auth)
    })
    .await
}

/// 删除远程文件或空文件夹。
#[tauri::command]
async fn sftp_delete(
    app: tauri::AppHandle,
    target: SftpTargetInput,
    remote_path: String,
    is_dir: bool,
) -> Result<(), String> {
    run_sftp(app, target, move |t, auth| {
        sftp::remove(t, &remote_path, is_dir, auth)
    })
    .await
}

/// 待办数据文件：应用配置目录下的 `todos.json`（分组、待办与完整时间流）。
fn todo_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("todos.json"))
        .map_err(|e| format!("无法定位应用配置目录: {e}"))
}

/// 在锁内读取待办文件、执行修改、校验并原子写回，返回最新的完整数据。
fn mutate_todo_store(
    app: &tauri::AppHandle,
    state: &AppState,
    f: impl FnOnce(&mut TodoStore) -> devpad_core::Result<()>,
) -> Result<TodoStore, String> {
    let path = todo_path(app)?;
    let _guard = lock(&state.todo_lock)?;
    let mut store = TodoStore::load_or_init(&path).map_err(|e| e.to_string())?;
    f(&mut store).map_err(|e| e.to_string())?;
    store.save(&path).map_err(|e| e.to_string())?;
    Ok(store)
}

/// 读取待办数据；首次使用时自动补一个「收集箱」分组。
#[tauri::command]
fn load_todo_store(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<TodoStore, String> {
    let path = todo_path(&app)?;
    let _guard = lock(&state.todo_lock)?;
    TodoStore::load_or_init(&path).map_err(|e| e.to_string())
}

#[tauri::command]
fn todo_add_group(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    name: String,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| {
        store.add_group(&name, todo::now_ms()).map(|_| ())
    })
}

#[tauri::command]
fn todo_rename_group(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    group_id: String,
    name: String,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| store.rename_group(&group_id, &name))
}

#[tauri::command]
fn todo_delete_group(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    group_id: String,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| store.delete_group(&group_id))
}

#[tauri::command]
fn todo_add_todo(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    group_id: String,
    title: String,
    notes: Option<String>,
    due_at: Option<i64>,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| {
        store
            .add_todo_with_due(
                &group_id,
                &title,
                notes.as_deref().unwrap_or(""),
                due_at,
                todo::now_ms(),
            )
            .map(|_| ())
    })
}

#[tauri::command]
fn todo_add_subtask(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    parent_id: String,
    title: String,
    notes: Option<String>,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| {
        store
            .add_subtask(
                &parent_id,
                &title,
                notes.as_deref().unwrap_or(""),
                todo::now_ms(),
            )
            .map(|_| ())
    })
}

#[tauri::command]
fn todo_update_todo(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    todo_id: String,
    group_id: String,
    title: String,
    notes: Option<String>,
    due_at: Option<i64>,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| {
        store.update_todo_with_due(
            &todo_id,
            &group_id,
            &title,
            notes.as_deref().unwrap_or(""),
            due_at,
        )
    })
}

/// 切换待办完成状态：进行中 → 完成，已完成 → 重新激活，均追加时间流记录。
#[tauri::command]
fn todo_toggle_todo(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    todo_id: String,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| {
        store.toggle_todo(&todo_id, todo::now_ms()).map(|_| ())
    })
}

#[tauri::command]
fn todo_delete_todo(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    todo_id: String,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| store.delete_todo(&todo_id))
}

/// 撤销删除待办：把之前删除的待办（含子孙）原样放回，保留原 ID 与完整时间流。
#[tauri::command]
fn todo_restore_todos(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    todos: Vec<Todo>,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| store.restore_todos(todos))
}

/// 撤销删除分组：把分组及其中的待办一起放回。
#[tauri::command]
fn todo_restore_group(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    group: TodoGroup,
    todos: Vec<Todo>,
) -> Result<TodoStore, String> {
    mutate_todo_store(&app, &state, |store| store.restore_group(group, todos))
}

// ---------- 数据与版本：应用信息、全局导入导出 ----------

/// 单个备份文件的大小上限，避免误选大文件导致内存占用过高。
const MAX_IMPORT_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: String,
    data_dir: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportOutcome {
    path: String,
    todos: usize,
    connections: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportOutcome {
    summary: ImportSummary,
    preferences: BTreeMap<String, String>,
    /// 导入前自动备份的目录（当前没有数据文件时为 None）
    backup_dir: Option<String>,
}

fn app_data_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map_err(|e| format!("无法定位应用配置目录: {e}"))
}

/// 应用版本与数据目录，用于“数据与版本”弹窗展示。
#[tauri::command]
fn app_info(app: tauri::AppHandle) -> Result<AppInfo, String> {
    let dir = app_data_dir(&app)?;
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: display_abs(&dir),
    })
}

/// 校验前端传来的导出文件名：只允许纯文件名，禁止路径分隔符与隐藏文件。
fn validate_export_file_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 120
        || trimmed.starts_with('.')
        || !trimmed.ends_with(".json")
        || trimmed.contains(['/', '\\', '\0'])
    {
        return Err("导出文件名不合法".to_string());
    }
    Ok(trimmed.to_string())
}

/// 把待办、SSH 连接配置与界面偏好导出为备份文件，写入用户选择的文件夹。
#[tauri::command]
fn export_data(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    dir_key: String,
    file_name: String,
    preferences: BTreeMap<String, String>,
) -> Result<ExportOutcome, String> {
    let dir = pathkey::decode(&dir_key).map_err(|e| e.to_string())?;
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("无法打开导出目录 {}: {e}", display_abs(&dir)))?;
    if !dir.is_dir() {
        return Err(format!("导出位置不是文件夹：{}", display_abs(&dir)));
    }
    let file_name = validate_export_file_name(&file_name)?;
    // 只保留应用自己的偏好键，并限制长度
    let preferences: BTreeMap<String, String> = preferences
        .into_iter()
        .filter(|(k, v)| k.starts_with("devpad.") && k.len() <= 80 && v.len() <= 4096)
        .collect();

    let todo_file = todo_path(&app)?;
    let ssh_file = ssh_store_path(&app)?;
    let todos = {
        let _guard = lock(&state.todo_lock)?;
        TodoStore::load_or_init(&todo_file).map_err(|e| e.to_string())?
    };
    let ssh = SshStore::load(&ssh_file).map_err(|e| e.to_string())?;
    let bundle = ExportBundle::new(
        env!("CARGO_PKG_VERSION"),
        todo::now_ms(),
        todos,
        ssh,
        preferences,
    );
    let json = bundle.to_json().map_err(|e| e.to_string())?;
    let path = dir.join(&file_name);
    std::fs::write(&path, json).map_err(|e| format!("写入备份文件失败: {e}"))?;
    Ok(ExportOutcome {
        path: display_abs(&path),
        todos: bundle.todos.todos.len(),
        connections: bundle.ssh.connections.len(),
    })
}

/// 从备份文件导入数据；导入前先把当前 `todos.json` / `ssh.json` 复制到配置目录下的
/// `backups/import-<时间戳>/`，导入失败或需要回滚时可直接取回。
#[tauri::command]
fn import_data(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    file_key: String,
    mode: ImportMode,
) -> Result<ImportOutcome, String> {
    let file = pathkey::decode(&file_key).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&file)
        .map_err(|e| format!("无法读取备份文件 {}: {e}", display_abs(&file)))?;
    if !meta.is_file() {
        return Err(format!("所选路径不是文件：{}", display_abs(&file)));
    }
    if meta.len() > MAX_IMPORT_BYTES {
        return Err("备份文件过大（超过 20 MB），已取消导入".to_string());
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("读取备份文件失败: {e}"))?;
    let bundle = ExportBundle::parse(&text).map_err(|e| e.to_string())?;

    let todo_file = todo_path(&app)?;
    let ssh_file = ssh_store_path(&app)?;
    let _guard = lock(&state.todo_lock)?;

    // 先备份当前数据（不复制 secrets：密码不在导入导出范围内）
    let backup = app_data_dir(&app)?
        .join("backups")
        .join(format!("import-{}", todo::now_ms()));
    std::fs::create_dir_all(&backup).map_err(|e| format!("创建备份目录失败: {e}"))?;
    let mut backed_up = false;
    for (src, name) in [(&todo_file, "todos.json"), (&ssh_file, "ssh.json")] {
        if src.exists() {
            std::fs::copy(src, backup.join(name)).map_err(|e| format!("备份当前数据失败: {e}"))?;
            backed_up = true;
        }
    }
    let backup_dir = if backed_up {
        Some(display_abs(&backup))
    } else {
        let _ = std::fs::remove_dir(&backup);
        None
    };

    let mut todos = TodoStore::load_or_init(&todo_file).map_err(|e| e.to_string())?;
    let mut ssh = SshStore::load(&ssh_file).map_err(|e| e.to_string())?;
    let summary = bundle
        .apply(&mut todos, &mut ssh, mode)
        .map_err(|e| e.to_string())?;
    todos.save(&todo_file).map_err(|e| e.to_string())?;
    ssh.save(&ssh_file).map_err(|e| e.to_string())?;

    Ok(ImportOutcome {
        summary,
        preferences: bundle.preferences,
        backup_dir,
    })
}

/// 被 ssh 作为 `SSH_ASKPASS` 程序调用时的入口。
///
/// 启动带已保存密码的 SSH 会话时，会向 ssh 注入 `SSH_ASKPASS=<本程序>`、
/// `SSH_ASKPASS_REQUIRE=force`、`DEVPAD_ASKPASS_CONN=<连接 ID>` 与
/// `DEVPAD_ASKPASS_SECRETS=<密码文件路径>`。ssh 需要密码时会以提示文本为参数
/// 再次执行本程序；这里从本地加密密码文件解密取出对应连接的密码写到 stdout 并退出。
///
/// 返回 `Some(exit_code)` 表示本次进程是 askpass 调用，调用方应直接退出；正常启动返回 `None`。
pub fn maybe_run_askpass() -> Option<i32> {
    // 只有 ssh 子进程环境里才带这个变量，正常启动应用时不会出现
    let conn_id = std::env::var("DEVPAD_ASKPASS_CONN").ok()?;
    let Some(secrets_file) = std::env::var_os("DEVPAD_ASKPASS_SECRETS").map(PathBuf::from) else {
        eprintln!("DevPad askpass: 缺少 DEVPAD_ASKPASS_SECRETS");
        return Some(1);
    };
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").ok();
    // 主机确认、验证码等非密码提示绝不自动应答
    if !devpad_core::terminal::askpass_wants_password(&prompt, hint.as_deref()) {
        return Some(1);
    }
    let store = match SecretStore::load(&secrets_file) {
        Ok(store) => store,
        Err(err) => {
            eprintln!("DevPad askpass: {err}");
            return Some(1);
        }
    };
    match store.get(&conn_id) {
        Some(password) => {
            use std::io::Write;
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            if writeln!(lock, "{password}")
                .and_then(|_| lock.flush())
                .is_ok()
            {
                Some(0)
            } else {
                Some(1)
            }
        }
        None => Some(1),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            default_workspace_dir,
            browse_dir,
            fs_list,
            fs_locations,
            fs_create,
            fs_rename,
            fs_copy,
            fs_move,
            fs_trash,
            fs_delete,
            fs_search,
            fs_preview,
            fs_open,
            fs_reveal,
            fs_open_terminal,
            fs_workspace_file,
            open_workspace,
            list_dir,
            read_file,
            write_file,
            create_entry,
            rename_entry,
            delete_entry,
            move_entry,
            render_markdown,
            search_notes,
            reindex_notes,
            load_ssh_store,
            save_ssh_store,
            save_ssh_password,
            delete_ssh_password,
            ssh_password_saved,
            terminal_open_local,
            terminal_open_ssh,
            terminal_write,
            terminal_resize,
            terminal_close,
            sftp_list,
            sftp_upload,
            sftp_download,
            sftp_mkdir,
            sftp_delete,
            load_todo_store,
            todo_add_group,
            todo_rename_group,
            todo_delete_group,
            todo_add_todo,
            todo_add_subtask,
            todo_update_todo,
            todo_toggle_todo,
            todo_delete_todo,
            todo_restore_todos,
            todo_restore_group,
            app_info,
            export_data,
            import_data,
        ])
        .run(tauri::generate_context!())
        .expect("DevPad 启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_file_name_is_restricted_to_plain_json() {
        assert_eq!(
            validate_export_file_name(" devpad-backup.json ").unwrap(),
            "devpad-backup.json"
        );
        for bad in [
            "",
            ".json",
            "../x.json",
            "a/b.json",
            "a\\b.json",
            "x.txt",
            "x.json\0",
        ] {
            assert!(validate_export_file_name(bad).is_err(), "应拒绝 {bad:?}");
        }
        assert!(validate_export_file_name(&"a".repeat(121)).is_err());
    }

    #[test]
    fn browse_entry_serializes_camel_case() {
        let json = serde_json::to_value(BrowseEntry {
            name: "docs".into(),
            key: "k".into(),
            is_dir: true,
        })
        .unwrap();
        assert_eq!(json["isDir"], true);
        assert!(json.get("is_dir").is_none());
    }
}
