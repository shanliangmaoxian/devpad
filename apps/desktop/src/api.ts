import { invoke, type Channel } from "@tauri-apps/api/core";

export interface FileEntry {
  name: string;
  /** 无损路径键，所有文件操作原样回传 */
  key: string;
  /** 展示用相对路径 */
  path: string;
  isDir: boolean;
  children?: FileEntry[];
}

export interface TextFile {
  content: string;
  encoding: string;
  hasBom: boolean;
}

export interface TocItem {
  level: number;
  id: string;
  text: string;
}

export interface Rendered {
  html: string;
  toc: TocItem[];
}

export interface SearchHit {
  key: string;
  path: string;
  title: string;
  tags: string[];
  score: number;
  snippet: string;
}

export interface WorkspaceInfo {
  root: string;
  name: string;
  noteCount: number;
}

export type TerminalMessage = { type: "data"; data: string } | { type: "exit" };

export interface MoveResult {
  entry: FileEntry;
  openKey?: string | null;
}

export interface SshOptions {
  connId?: string;
  host: string;
  user?: string;
  port?: number;
  identity?: string;
}

/** SFTP 操作使用的连接目标（与终端 SSH 会话同源）。 */
export type SftpTarget = SshOptions;

export interface SftpEntry {
  name: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  /** 远端 `ls -l` 的时间列原文，如 `Dec 17 12:02` */
  modified: string;
}

export interface SftpListing {
  path: string;
  entries: SftpEntry[];
}

export interface PickedDir {
  key: string;
  display: string;
}

export interface BrowseEntry {
  name: string;
  key: string;
  isDir: boolean;
}

export interface BrowseResult {
  key: string;
  display: string;
  parentKey: string | null;
  entries: BrowseEntry[];
}

export interface FsEntry {
  name: string;
  key: string;
  isDir: boolean;
  isSymlink: boolean;
  /** 普通文件大小；文件夹为 null */
  size: number | null;
  modifiedMs: number | null;
  createdMs: number | null;
  /** Unix 权限位（如 rwxr-xr-x）；非 Unix 平台为空串 */
  mode: string;
}

export interface FsCrumb {
  name: string;
  key: string;
}

export interface FsListing {
  key: string;
  display: string;
  parentKey: string | null;
  crumbs: FsCrumb[];
  entries: FsEntry[];
}

export interface FsHit {
  name: string;
  key: string;
  isDir: boolean;
  size: number | null;
  modifiedMs: number | null;
  /** 相对于搜索起点的上级目录展示路径 */
  relDir: string;
}

export interface FsLocation {
  id: string;
  label: string;
  key: string;
  display: string;
}

export interface FsPreview {
  kind: "text" | "image" | "binary" | "dir";
  text: string | null;
  encoding: string | null;
  hasBom: boolean;
  truncated: boolean;
  size: number;
  dataUrl: string | null;
}

export interface WorkspaceFile {
  key: string;
  path: string;
  name: string;
}

export interface SshGroup {
  id: string;
  name: string;
}

export interface SshConnection {
  id: string;
  groupId: string;
  name: string;
  host: string;
  user?: string | null;
  port: number;
  identity?: string | null;
}

export interface SshStore {
  groups: SshGroup[];
  connections: SshConnection[];
}

export type TodoEventKind = "created" | "completed" | "activated";

export interface TodoEvent {
  kind: TodoEventKind;
  at: number;
}

export interface TodoItem {
  id: string;
  groupId: string;
  /** 上级任务 ID（子任务使用）；顶层待办为 null / 缺省 */
  parentId?: string | null;
  title: string;
  notes: string;
  /** 截止时间（Unix 毫秒，可选）；不参与状态推导 */
  dueAt?: number | null;
  /** 完整时间流：首条必为 created，之后 completed / activated 交替出现 */
  events: TodoEvent[];
}

export interface TodoGroup {
  id: string;
  name: string;
  createdAt: number;
}

export interface TodoStore {
  groups: TodoGroup[];
  todos: TodoItem[];
}

export interface AppInfo {
  version: string;
  dataDir: string;
}

export interface ExportOutcome {
  path: string;
  todos: number;
  connections: number;
}

export type ImportMode = "merge" | "replace";

export interface ImportSummary {
  mode: ImportMode;
  groupsAdded: number;
  groupsSkipped: number;
  todosAdded: number;
  todosSkipped: number;
  sshGroupsAdded: number;
  sshGroupsSkipped: number;
  connectionsAdded: number;
  connectionsSkipped: number;
}

export interface ImportOutcome {
  summary: ImportSummary;
  preferences: Record<string, string>;
  backupDir: string | null;
}

export const api = {
  defaultWorkspaceDir: () => invoke<PickedDir>("default_workspace_dir"),
  browseDir: (params: { pathKey?: string; typedPath?: string; includeFiles?: boolean }) =>
    invoke<BrowseResult>("browse_dir", {
      pathKey: params.pathKey ?? null,
      typedPath: params.typedPath ?? null,
      includeFiles: params.includeFiles ?? false,
    }),
  openWorkspace: (pathKey: string) => invoke<WorkspaceInfo>("open_workspace", { pathKey }),
  listDir: (key: string) => invoke<FileEntry[]>("list_dir", { key }),
  readFile: (key: string) => invoke<TextFile>("read_file", { key }),
  writeFile: (key: string, content: string, encoding: string, hasBom: boolean) =>
    invoke<void>("write_file", { key, content, encoding, hasBom }),
  createEntry: (baseKey: string | null, name: string, isDir: boolean) =>
    invoke<FileEntry>("create_entry", { baseKey, name, isDir }),
  renameEntry: (key: string, newName: string) => invoke<FileEntry>("rename_entry", { key, newName }),
  deleteEntry: (key: string) => invoke<void>("delete_entry", { key }),
  moveEntry: (key: string, targetKey: string, openKey: string | null) =>
    invoke<MoveResult>("move_entry", { key, targetKey, openKey }),
  renderMarkdown: (source: string) => invoke<Rendered>("render_markdown", { source }),
  searchNotes: (query: string, limit = 30) => invoke<SearchHit[]>("search_notes", { query, limit }),
  reindexNotes: () => invoke<number>("reindex_notes"),
  loadSshStore: () => invoke<SshStore>("load_ssh_store"),
  saveSshStore: (store: SshStore) => invoke<void>("save_ssh_store", { store }),
  saveSshPassword: (connId: string, password: string) =>
    invoke<void>("save_ssh_password", { connId, password }),
  deleteSshPassword: (connId: string) => invoke<void>("delete_ssh_password", { connId }),
  savedSshPasswords: (connIds: string[]) => invoke<string[]>("ssh_password_saved", { connIds }),
  loadTodoStore: () => invoke<TodoStore>("load_todo_store"),
  todoAddGroup: (name: string) => invoke<TodoStore>("todo_add_group", { name }),
  todoRenameGroup: (groupId: string, name: string) =>
    invoke<TodoStore>("todo_rename_group", { groupId, name }),
  todoDeleteGroup: (groupId: string) => invoke<TodoStore>("todo_delete_group", { groupId }),
  todoAdd: (groupId: string, title: string, notes = "", dueAt: number | null = null) =>
    invoke<TodoStore>("todo_add_todo", { groupId, title, notes, dueAt }),
  todoAddSubtask: (parentId: string, title: string, notes = "") =>
    invoke<TodoStore>("todo_add_subtask", { parentId, title, notes }),
  todoUpdate: (
    todoId: string,
    groupId: string,
    title: string,
    notes: string,
    dueAt: number | null = null,
  ) => invoke<TodoStore>("todo_update_todo", { todoId, groupId, title, notes, dueAt }),
  todoToggle: (todoId: string) => invoke<TodoStore>("todo_toggle_todo", { todoId }),
  todoDelete: (todoId: string) => invoke<TodoStore>("todo_delete_todo", { todoId }),
  todoRestoreTodos: (todos: TodoItem[]) => invoke<TodoStore>("todo_restore_todos", { todos }),
  todoRestoreGroup: (group: TodoGroup, todos: TodoItem[]) =>
    invoke<TodoStore>("todo_restore_group", { group, todos }),
  appInfo: () => invoke<AppInfo>("app_info"),
  exportData: (dirKey: string, fileName: string, preferences: Record<string, string>) =>
    invoke<ExportOutcome>("export_data", { dirKey, fileName, preferences }),
  importData: (fileKey: string, mode: ImportMode) =>
    invoke<ImportOutcome>("import_data", { fileKey, mode }),
  fsList: (params: { pathKey?: string; typedPath?: string; includeHidden?: boolean }) =>
    invoke<FsListing>("fs_list", {
      pathKey: params.pathKey ?? null,
      typedPath: params.typedPath ?? null,
      includeHidden: params.includeHidden ?? false,
    }),
  fsLocations: () => invoke<FsLocation[]>("fs_locations"),
  fsCreate: (parentKey: string, name: string, isDir: boolean) =>
    invoke<FsEntry>("fs_create", { parentKey, name, isDir }),
  fsRename: (key: string, newName: string) => invoke<FsEntry>("fs_rename", { key, newName }),
  fsCopy: (sources: string[], destDirKey: string, overwrite = false) =>
    invoke<FsEntry[]>("fs_copy", { sources, destDirKey, overwrite }),
  fsMove: (sources: string[], destDirKey: string, overwrite = false) =>
    invoke<FsEntry[]>("fs_move", { sources, destDirKey, overwrite }),
  fsTrash: (keys: string[]) => invoke<void>("fs_trash", { keys }),
  fsDelete: (keys: string[]) => invoke<void>("fs_delete", { keys }),
  fsSearch: (dirKey: string, query: string, includeHidden = false) =>
    invoke<FsHit[]>("fs_search", { dirKey, query, includeHidden }),
  fsPreview: (key: string) => invoke<FsPreview>("fs_preview", { key }),
  fsOpen: (key: string) => invoke<void>("fs_open", { key }),
  fsReveal: (key: string) => invoke<void>("fs_reveal", { key }),
  fsOpenTerminal: (key: string) => invoke<void>("fs_open_terminal", { key }),
  fsWorkspaceFile: (key: string) => invoke<WorkspaceFile | null>("fs_workspace_file", { key }),
  terminalOpenLocal: (cols: number, rows: number, onOutput: Channel<TerminalMessage>) =>
    invoke<number>("terminal_open_local", { cols, rows, onOutput }),
  terminalOpenSsh: (opts: SshOptions, cols: number, rows: number, onOutput: Channel<TerminalMessage>) =>
    invoke<number>("terminal_open_ssh", {
      connId: opts.connId ?? null,
      host: opts.host,
      user: opts.user ?? null,
      port: opts.port ?? null,
      identity: opts.identity ?? null,
      cols,
      rows,
      onOutput,
    }),
  terminalWrite: (id: number, data: string) => invoke<void>("terminal_write", { id, data }),
  sftpList: (target: SftpTarget, path: string | null) =>
    invoke<SftpListing>("sftp_list", { target, path }),
  sftpUpload: (target: SftpTarget, localKey: string, remoteDir: string) =>
    invoke<string>("sftp_upload", { target, localKey, remoteDir }),
  sftpDownload: (
    target: SftpTarget,
    remotePath: string,
    localDirKey: string,
    overwrite: boolean,
  ) =>
    invoke<string>("sftp_download", { target, remotePath, localDirKey, overwrite }),
  sftpMkdir: (target: SftpTarget, remotePath: string) =>
    invoke<void>("sftp_mkdir", { target, remotePath }),
  sftpDelete: (target: SftpTarget, remotePath: string, isDir: boolean) =>
    invoke<void>("sftp_delete", { target, remotePath, isDir }),
  terminalResize: (id: number, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  terminalClose: (id: number) => invoke<void>("terminal_close", { id }),
};
