import "@xterm/xterm/css/xterm.css";
import "highlight.js/styles/github-dark.css";
import "./style.css";

import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type FileEntry, type SearchHit } from "./api";
import { openDataModal } from "./data";
import { askText, confirmAction } from "./dialog";
import { createEditor } from "./editor";
import { FilePanel } from "./files";
import { hydrateIcons, icons } from "./icons";
import { Preview } from "./preview";
import { SftpPanel } from "./sftp";
import { SshPanel } from "./ssh";
import { TerminalManager } from "./terminal";
import { TodoPanel } from "./todo";

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`缺少界面元素 #${id}`);
  return node as T;
}

hydrateIcons();

const ui = {
  app: el("app"),
  featureNotes: el("feature-notes"),
  featureTodos: el("feature-todos"),
  featureSsh: el("feature-ssh"),
  featureFiles: el("feature-files"),
  btnOpen: el<HTMLButtonElement>("btn-open"),
  wsName: el("ws-name"),
  appVersion: el("app-version"),
  btnData: el<HTMLButtonElement>("btn-data"),
  dirtyDot: el("dirty-dot"),
  btnSave: el<HTMLButtonElement>("btn-save"),
  tabName: el("tab-name"),
  encodingBadge: el("encoding-badge"),
  editorArea: el("editor-area"),
  panelFiles: el("panel-files"),
  panelSearch: el("panel-search"),
  tree: el("file-tree"),
  btnNewFile: el<HTMLButtonElement>("btn-new-file"),
  btnNewDir: el<HTMLButtonElement>("btn-new-dir"),
  btnRename: el<HTMLButtonElement>("btn-rename"),
  btnDelete: el<HTMLButtonElement>("btn-delete"),
  btnRefresh: el<HTMLButtonElement>("btn-refresh"),
  searchInput: el<HTMLInputElement>("search-input"),
  searchMeta: el("search-meta"),
  searchResults: el("search-results"),
  btnReindex: el<HTMLButtonElement>("btn-reindex"),
  previewContent: el("preview-content"),
  sshGroups: el("ssh-groups"),
  btnNewGroup: el<HTMLButtonElement>("btn-new-group"),
  btnNewConn: el<HTMLButtonElement>("btn-new-conn"),
  btnTermLocal: el<HTMLButtonElement>("btn-term-local"),
  btnSftpToggle: el<HTMLButtonElement>("btn-sftp-toggle"),
  sftpPanel: el("sftp-panel"),
  picker: el("picker"),
  pickerClose: el<HTMLButtonElement>("picker-close"),
  pickerUp: el<HTMLButtonElement>("picker-up"),
  pickerInput: el<HTMLInputElement>("picker-input"),
  pickerGo: el<HTMLButtonElement>("picker-go"),
  pickerList: el("picker-list"),
  pickerHint: el("picker-hint"),
  pickerCancel: el<HTMLButtonElement>("picker-cancel"),
  pickerConfirm: el<HTMLButtonElement>("picker-confirm"),
  toast: el("toast"),
};

interface CurrentFile {
  key: string;
  path: string;
  name: string;
  encoding: string;
  hasBom: boolean;
}

let workspaceOpen = false;
let workspaceKey = "";
let current: CurrentFile | null = null;
let savedContent = "";
let dirty = false;
let activePanel: "files" | "search" = "files";
let viewMode: "edit" | "split" | "preview" = "split";
type Feature = "notes" | "todos" | "ssh" | "files";
const FEATURE_KEY = "devpad.feature";
let feature: Feature = "notes";

/** 目录路径键 -> 直接子项。仅缓存已展开过的目录；根目录的键是空串。 */
const dirCache = new Map<string, FileEntry[]>();
const expanded = new Set<string>();

export interface ToastAction {
  label: string;
  onClick: () => void;
}

let toastTimer: number | undefined;
function toast(message: string, action?: ToastAction): void {
  ui.toast.innerHTML = "";
  const text = document.createElement("span");
  text.textContent = message;
  ui.toast.append(text);
  if (action) {
    const btn = document.createElement("button");
    btn.className = "toast-action";
    btn.textContent = action.label;
    btn.addEventListener("click", () => {
      window.clearTimeout(toastTimer);
      ui.toast.hidden = true;
      action.onClick();
    });
    ui.toast.append(btn);
  }
  ui.toast.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(
    () => {
      ui.toast.hidden = true;
    },
    action ? 8000 : 2600,
  );
}

const preview = new Preview(ui.previewContent);
const editor = createEditor(el("editor-pane"), {
  onChange: (value) => {
    setDirty(value !== savedContent);
    if (viewMode !== "edit") preview.update(value);
  },
  onSave: () => void saveCurrent(),
});

const terminals = new TerminalManager(el("term-container"), el("term-tabs"), el("term-empty"), toast);
const ssh = new SshPanel(ui.sshGroups, terminals, toast);
const todos = new TodoPanel(ui.featureTodos, toast);
const files = new FilePanel(ui.featureFiles, {
  toast,
  onOpenInNotes: async (file) => {
    await openFile({ key: file.key, path: file.path, name: file.name });
    switchFeature("notes");
  },
});

// ---------- 远程文件面板（SFTP） ----------

const SFTP_OPEN_KEY = "devpad.ssh.sftpOpen";

function setSftpOpen(open: boolean): void {
  ui.sftpPanel.hidden = !open;
  ui.btnSftpToggle.classList.toggle("active", open);
  try {
    localStorage.setItem(SFTP_OPEN_KEY, open ? "1" : "0");
  } catch {
    // 忽略本地存储失败
  }
  if (open) sftp.refresh();
}

const sftp = new SftpPanel(ui.sftpPanel, toast, () => setSftpOpen(false));
terminals.onActiveChange = () => sftp.syncActive(terminals.activeSsh());
ui.btnSftpToggle.addEventListener("click", () => setSftpOpen(ui.sftpPanel.hidden));

// ---------- 功能切换（笔记 / 待办 / SSH / 本地文件） ----------

function switchFeature(next: Feature): void {
  feature = next;
  ui.app.dataset.feature = next;
  ui.featureNotes.hidden = next !== "notes";
  ui.featureTodos.hidden = next !== "todos";
  ui.featureSsh.hidden = next !== "ssh";
  ui.featureFiles.hidden = next !== "files";
  document.querySelectorAll<HTMLButtonElement>(".rail-item").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.feature === next);
  });
  try {
    localStorage.setItem(FEATURE_KEY, next);
  } catch {
    // 忽略本地存储失败
  }
  // 终端容器从隐藏变为可见后尺寸才有效，需要重新适配当前会话
  if (next === "ssh") {
    requestAnimationFrame(() => terminals.fitActive());
  }
  if (next === "files") files.onShow();
}

function setDirty(value: boolean): void {
  dirty = value;
  ui.dirtyDot.hidden = !dirty;
  ui.btnSave.disabled = current === null;
}

function updateEditorBar(): void {
  ui.tabName.textContent = current?.name ?? "未打开文件";
  if (current) {
    ui.encodingBadge.hidden = false;
    ui.encodingBadge.textContent = current.encoding;
    ui.encodingBadge.classList.toggle("warn", current.encoding.toUpperCase() !== "UTF-8");
    ui.encodingBadge.title = `文件编码：${current.encoding}${current.hasBom ? "（带 BOM）" : ""}，保存时保持原编码`;
  } else {
    ui.encodingBadge.hidden = true;
  }
}

/** 应用版本号，启动时从后端读取；为空表示尚未读取完成 */
let appVersion = "";

function updateTitle(): void {
  const suffix = appVersion ? ` v${appVersion}` : "";
  const title = current ? `${current.name} — DevPad${suffix}` : `DevPad${suffix}`;
  document.title = title;
  // 同步系统窗口标题（浏览器或测试环境下可能不可用，失败忽略）
  try {
    void getCurrentWindow()
      .setTitle(title)
      .catch(() => {});
  } catch {
    // 非 Tauri 环境
  }
}

/** 读取版本号：显示在顶栏品牌旁，并写入页面与窗口标题。 */
async function loadAppVersion(): Promise<void> {
  try {
    const info = await api.appInfo();
    appVersion = info.version;
    ui.appVersion.textContent = `v${info.version}`;
    ui.appVersion.title = `当前版本 v${info.version}`;
    ui.appVersion.hidden = false;
    updateTitle();
  } catch {
    // 读取失败时不显示版本，不影响其他功能
  }
}

function applyViewMode(): void {
  ui.editorArea.classList.remove("mode-edit", "mode-split", "mode-preview");
  ui.editorArea.classList.add(`mode-${viewMode}`);
  document.querySelectorAll<HTMLButtonElement>("#view-switch button").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.view === viewMode);
  });
}

// ---------- 工作区与文件树 ----------

async function openWorkspaceAt(key: string): Promise<void> {
  try {
    const info = await api.openWorkspace(key);
    workspaceOpen = true;
    workspaceKey = key;
    ui.wsName.textContent = info.name;
    ui.btnOpen.title = `当前工作区：${info.root}（点击切换）`;
    dirCache.clear();
    expanded.clear();
    current = null;
    savedContent = "";
    editor.setValue("");
    setDirty(false);
    updateEditorBar();
    updateTitle();
    preview.clear();
    await reloadTree();
    ui.searchMeta.textContent = `已索引 ${info.noteCount} 篇笔记`;
    if (activePanel === "search" && ui.searchInput.value.trim()) void runSearch();
  } catch (err) {
    toast(String(err));
  }
}

async function reloadTree(): Promise<void> {
  dirCache.clear();
  try {
    dirCache.set("", await api.listDir(""));
    for (const dirKey of [...expanded]) {
      try {
        dirCache.set(dirKey, await api.listDir(dirKey));
      } catch {
        expanded.delete(dirKey);
      }
    }
  } catch (err) {
    toast(String(err));
  }
  renderTree();
}

function renderTree(): void {
  ui.tree.innerHTML = "";
  const hint = (text: string): void => {
    const div = document.createElement("div");
    div.className = "empty-hint";
    div.textContent = text;
    ui.tree.append(div);
  };
  if (!workspaceOpen) {
    hint("还没有打开工作区。点击左上角的“打开文件夹”选择任意目录，即可浏览文件、编辑 Markdown 和搜索笔记。");
    return;
  }
  const root = dirCache.get("");
  if (!root || root.length === 0) {
    hint("这个目录是空的。点击右上角的“新建文件”开始写点什么。");
    return;
  }
  const frag = document.createDocumentFragment();
  for (const entry of root) frag.append(renderNode(entry, 0));
  ui.tree.append(frag);
}

function iconSpan(className: string, iconName: string): HTMLSpanElement {
  const span = document.createElement("span");
  span.className = className;
  span.innerHTML = icons[iconName] ?? "";
  return span;
}

/** 当前正在拖拽的文件树条目（用于 drop 时定位与合法性判断）。 */
let dragState: { key: string; path: string } | null = null;

function clearDropStyles(): void {
  ui.tree.querySelectorAll(".drop-target, .dragging").forEach((node) => {
    node.classList.remove("drop-target", "dragging");
  });
  ui.tree.classList.remove("drop-root");
}

async function moveEntryTo(dragKey: string, dragPath: string, targetKey: string): Promise<void> {
  try {
    const res = await api.moveEntry(dragKey, targetKey, current?.key ?? null);
    if (res.openKey && current) {
      let newPath = current.path;
      if (current.path === dragPath) {
        newPath = res.entry.path;
      } else if (current.path.startsWith(`${dragPath}/`)) {
        newPath = res.entry.path + current.path.slice(dragPath.length);
      }
      current = { ...current, key: res.openKey, path: newPath };
      updateTitle();
    }
    if (targetKey) expanded.add(targetKey);
    await reloadTree();
    toast(`已移动：${res.entry.path}`);
  } catch (err) {
    toast(String(err));
  }
}

function renderNode(entry: FileEntry, depth: number): HTMLElement {
  const node = document.createElement("div");
  node.className = "tree-node";

  const row = document.createElement("div");
  row.className = "tree-row" + (current?.key === entry.key ? " active" : "");
  row.dataset.dir = entry.isDir ? "true" : "false";
  row.style.paddingLeft = `${8 + depth * 14}px`;

  const label = document.createElement("span");
  label.className = "tree-label";
  label.textContent = entry.name;
  label.title = entry.path;

  // 文件与文件夹都可以拖拽；文件/文件夹行均可作为拖拽源
  row.draggable = true;
  row.addEventListener("dragstart", (ev) => {
    dragState = { key: entry.key, path: entry.path };
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", entry.path);
    }
    row.classList.add("dragging");
  });
  row.addEventListener("dragend", () => {
    dragState = null;
    clearDropStyles();
  });

  if (entry.isDir) {
    const isOpen = expanded.has(entry.key);
    row.append(
      iconSpan("tree-icon chevron", isOpen ? "chevron-down" : "chevron-right"),
      iconSpan("tree-icon dir", isOpen ? "folder-open" : "folder"),
      label,
    );
    row.addEventListener("click", () => void toggleDir(entry));

    // 只有文件夹能接收拖放；不能拖到自身或自己的子目录里
    const canDrop = (): boolean =>
      dragState !== null &&
      dragState.key !== entry.key &&
      entry.path !== dragState.path &&
      !entry.path.startsWith(`${dragState.path}/`);
    row.addEventListener("dragover", (ev) => {
      if (!canDrop()) return;
      ev.preventDefault();
      ev.stopPropagation();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
      row.classList.add("drop-target");
    });
    row.addEventListener("dragleave", (ev) => {
      if (!row.contains(ev.relatedTarget as Node | null)) row.classList.remove("drop-target");
    });
    row.addEventListener("drop", (ev) => {
      if (!canDrop() || !dragState) return;
      ev.preventDefault();
      ev.stopPropagation();
      const { key, path } = dragState;
      dragState = null;
      clearDropStyles();
      void moveEntryTo(key, path, entry.key);
    });

    node.append(row);
    if (isOpen) {
      const box = document.createElement("div");
      box.className = "tree-children";
      for (const child of dirCache.get(entry.key) ?? []) {
        box.append(renderNode(child, depth + 1));
      }
      node.append(box);
    }
  } else {
    row.append(iconSpan("tree-icon chevron", "file-text"), label);
    row.addEventListener("click", () => void openFile({ key: entry.key, path: entry.path, name: entry.name }));
    node.append(row);
  }
  return node;
}

async function toggleDir(entry: FileEntry): Promise<void> {
  if (expanded.has(entry.key)) {
    expanded.delete(entry.key);
    renderTree();
    return;
  }
  if (!dirCache.has(entry.key)) {
    try {
      dirCache.set(entry.key, await api.listDir(entry.key));
    } catch (err) {
      toast(String(err));
      return;
    }
  }
  expanded.add(entry.key);
  renderTree();
}

// ---------- 文件读写 ----------

async function openFile(target: { key: string; path: string; name: string }): Promise<void> {
  if (dirty && current) {
    const ok = await confirmAction({
      title: "放弃未保存的修改？",
      message: `“${current.name}” 还有未保存的修改，继续打开其他文件会丢失这些修改。`,
      confirmText: "继续打开",
      danger: true,
    });
    if (!ok) return;
  }
  try {
    const file = await api.readFile(target.key);
    current = { ...target, encoding: file.encoding, hasBom: file.hasBom };
    savedContent = file.content;
    editor.setValue(file.content);
    setDirty(false);
    updateEditorBar();
    updateTitle();
    renderTree();
    if (viewMode !== "edit") await preview.render(file.content);
    editor.focus();
  } catch (err) {
    toast(String(err));
  }
}

async function saveCurrent(): Promise<void> {
  if (!current) {
    toast("请先打开或新建一个文件");
    return;
  }
  const content = editor.getValue();
  try {
    await api.writeFile(current.key, content, current.encoding, current.hasBom);
    savedContent = content;
    setDirty(false);
    toast("已保存");
  } catch (err) {
    toast(String(err));
  }
}

async function createEntry(isDir: boolean): Promise<void> {
  if (!workspaceOpen) {
    toast("请先打开工作区");
    return;
  }
  const name = await askText({
    title: isDir ? "新建文件夹" : "新建文件",
    label: isDir ? "文件夹名称" : "文件名",
    value: isDir ? "新建文件夹" : "untitled.md",
    confirmText: "创建",
  });
  if (!name || !name.trim()) return;
  try {
    const entry = await api.createEntry(current?.key ?? null, name.trim(), isDir);
    await reloadTree();
    if (!isDir) {
      await openFile({ key: entry.key, path: entry.path, name: entry.name });
    }
  } catch (err) {
    toast(String(err));
  }
}

async function renameCurrent(): Promise<void> {
  if (!current) {
    toast("请先选中一个文件");
    return;
  }
  const name = await askText({
    title: "重命名",
    label: "新名称",
    value: current.name,
    confirmText: "重命名",
  });
  if (!name || !name.trim() || name.trim() === current.name) return;
  try {
    const updated = await api.renameEntry(current.key, name.trim());
    current = { ...current, key: updated.key, path: updated.path, name: updated.name };
    updateEditorBar();
    updateTitle();
    await reloadTree();
  } catch (err) {
    toast(String(err));
  }
}

async function deleteCurrent(): Promise<void> {
  if (!current) {
    toast("请先选中一个文件");
    return;
  }
  const ok = await confirmAction({
    title: "删除文件",
    message: `确定删除 “${current.name}” 吗？此操作不可撤销。`,
    confirmText: "删除",
    danger: true,
  });
  if (!ok) return;
  try {
    await api.deleteEntry(current.key);
    current = null;
    savedContent = "";
    editor.setValue("");
    setDirty(false);
    updateEditorBar();
    updateTitle();
    preview.clear();
    await reloadTree();
  } catch (err) {
    toast(String(err));
  }
}

// ---------- 笔记搜索 ----------

let searchTimer: number | undefined;

async function runSearch(): Promise<void> {
  const query = ui.searchInput.value.trim();
  if (!query) {
    ui.searchMeta.textContent = "输入关键词开始搜索";
    ui.searchResults.innerHTML = "";
    return;
  }
  try {
    const hits = await api.searchNotes(query, 30);
    ui.searchMeta.textContent = hits.length ? `找到 ${hits.length} 篇笔记` : "没有匹配的笔记";
    renderHits(hits);
  } catch (err) {
    toast(String(err));
  }
}

function renderHits(hits: SearchHit[]): void {
  ui.searchResults.innerHTML = "";
  if (hits.length === 0) {
    const div = document.createElement("div");
    div.className = "empty-hint";
    div.textContent = "换个关键词试试，多个关键词用空格分隔。";
    ui.searchResults.append(div);
    return;
  }
  for (const hit of hits) {
    const item = document.createElement("div");
    item.className = "hit";

    const title = document.createElement("div");
    title.className = "hit-title";
    title.textContent = hit.title;

    const path = document.createElement("div");
    path.className = "hit-path";
    path.textContent = hit.path;

    item.append(title, path);

    if (hit.tags.length > 0) {
      const tags = document.createElement("div");
      tags.className = "hit-tags";
      for (const tag of hit.tags) {
        const pill = document.createElement("span");
        pill.className = "hit-tag";
        pill.textContent = `#${tag}`;
        tags.append(pill);
      }
      item.append(tags);
    }

    const snippet = document.createElement("div");
    snippet.className = "hit-snippet";
    snippet.textContent = hit.snippet;
    item.append(snippet);

    item.addEventListener("click", () =>
      void openFile({
        key: hit.key,
        path: hit.path,
        name: hit.path.split("/").pop() ?? hit.path,
      }),
    );
    ui.searchResults.append(item);
  }
}

// ---------- 目录选择器 ----------

let pickerKey = "";
let pickerDisplay = "";

async function browseTo(params: { pathKey?: string; typedPath?: string }): Promise<void> {
  try {
    const res = await api.browseDir(params);
    pickerKey = res.key;
    pickerDisplay = res.display;
    ui.pickerInput.value = res.display;
    ui.pickerHint.textContent = res.display;
    ui.pickerUp.disabled = !res.parentKey;
    ui.pickerUp.dataset.parent = res.parentKey ?? "";
    ui.pickerList.innerHTML = "";
    if (res.entries.length === 0) {
      const div = document.createElement("div");
      div.className = "empty-hint";
      div.textContent = "此目录下没有子文件夹，可以直接点击“选择此文件夹”。";
      ui.pickerList.append(div);
    }
    for (const entry of res.entries) {
      const row = document.createElement("button");
      row.className = "picker-row";
      row.title = entry.name;
      const label = document.createElement("span");
      label.textContent = entry.name;
      row.append(iconSpan("ico", "folder"), label);
      row.addEventListener("click", () => void browseTo({ pathKey: entry.key }));
      ui.pickerList.append(row);
    }
  } catch (err) {
    toast(String(err));
  }
}

async function openPicker(): Promise<void> {
  ui.picker.hidden = false;
  if (workspaceKey) {
    await browseTo({ pathKey: workspaceKey });
  } else {
    const start = await api.defaultWorkspaceDir();
    await browseTo({ pathKey: start.key });
  }
}

function closePicker(): void {
  ui.picker.hidden = true;
}

/** 输入框内容未改动时按路径键导航（避免展示名与实际字节不一致导致定位失败）。 */
function goTyped(): void {
  const typed = ui.pickerInput.value.trim();
  if (!typed) return;
  if (typed === pickerDisplay && pickerKey) {
    void browseTo({ pathKey: pickerKey });
  } else {
    void browseTo({ typedPath: typed });
  }
}

// ---------- 事件绑定 ----------

ui.btnOpen.addEventListener("click", () => void openPicker());
ui.pickerClose.addEventListener("click", closePicker);
ui.pickerCancel.addEventListener("click", closePicker);
ui.picker.addEventListener("click", (ev) => {
  if (ev.target === ui.picker) closePicker();
});
ui.pickerGo.addEventListener("click", goTyped);
ui.pickerInput.addEventListener("keydown", (ev) => {
  if (ev.key === "Enter") {
    ev.preventDefault();
    goTyped();
  }
});
ui.pickerUp.addEventListener("click", () => {
  const parent = ui.pickerUp.dataset.parent;
  if (parent) void browseTo({ pathKey: parent });
});
ui.pickerConfirm.addEventListener("click", async () => {
  if (!pickerKey) return;
  closePicker();
  await openWorkspaceAt(pickerKey);
});

ui.btnSave.addEventListener("click", () => void saveCurrent());
ui.btnNewFile.addEventListener("click", () => void createEntry(false));
ui.btnNewDir.addEventListener("click", () => void createEntry(true));
ui.btnRename.addEventListener("click", () => void renameCurrent());
ui.btnDelete.addEventListener("click", () => void deleteCurrent());
ui.btnRefresh.addEventListener("click", () => {
  if (workspaceOpen) void reloadTree();
});

// 拖到文件树空白处（非文件夹行）表示移动到工作区根目录
ui.tree.addEventListener("dragover", (ev) => {
  if (!dragState) return;
  const row = (ev.target as HTMLElement | null)?.closest<HTMLElement>(".tree-row");
  // 落在任意条目行上都不算“拖到空白处”：文件夹行由自己的处理器接收，文件行不接受放置
  if (row) return;
  ev.preventDefault();
  if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
  ui.tree.classList.add("drop-root");
});
ui.tree.addEventListener("dragleave", (ev) => {
  if (!ui.tree.contains(ev.relatedTarget as Node | null)) ui.tree.classList.remove("drop-root");
});
ui.tree.addEventListener("drop", (ev) => {
  if (!dragState) return;
  const row = (ev.target as HTMLElement | null)?.closest<HTMLElement>(".tree-row");
  if (row) return;
  ev.preventDefault();
  const { key, path } = dragState;
  dragState = null;
  clearDropStyles();
  // 已经在根目录里就不用移动
  if (!path.includes("/")) return;
  void moveEntryTo(key, path, "");
});

document.querySelectorAll<HTMLButtonElement>("#view-switch button").forEach((btn) => {
  btn.addEventListener("click", () => {
    const view = btn.dataset.view;
    if (view !== "edit" && view !== "split" && view !== "preview") return;
    viewMode = view;
    applyViewMode();
    if (viewMode !== "edit") void preview.render(editor.getValue());
    if (viewMode !== "preview") editor.focus();
  });
});

document.querySelectorAll<HTMLButtonElement>(".side-tab").forEach((tab) => {
  tab.addEventListener("click", () => {
    const panel = tab.dataset.panel === "search" ? "search" : "files";
    activePanel = panel;
    document.querySelectorAll<HTMLButtonElement>(".side-tab").forEach((t) => t.classList.toggle("active", t === tab));
    ui.panelFiles.hidden = panel !== "files";
    ui.panelSearch.hidden = panel !== "search";
    if (panel === "search") {
      ui.searchInput.focus();
      if (ui.searchInput.value.trim()) void runSearch();
    }
  });
});

ui.searchInput.addEventListener("input", () => {
  window.clearTimeout(searchTimer);
  searchTimer = window.setTimeout(() => void runSearch(), 200);
});

ui.btnReindex.addEventListener("click", async () => {
  if (!workspaceOpen) {
    toast("请先打开工作区");
    return;
  }
  try {
    const count = await api.reindexNotes();
    ui.searchMeta.textContent = `已索引 ${count} 篇笔记`;
    toast(`索引完成：${count} 篇笔记`);
    if (ui.searchInput.value.trim()) void runSearch();
  } catch (err) {
    toast(String(err));
  }
});

// 终端

ui.btnTermLocal.addEventListener("click", () => void terminals.openLocal());

// 左侧功能切换栏
document.querySelectorAll<HTMLButtonElement>(".rail-item").forEach((btn) => {
  btn.addEventListener("click", () => {
    const value = btn.dataset.feature;
    const next: Feature =
      value === "ssh" ? "ssh" : value === "todos" ? "todos" : value === "files" ? "files" : "notes";
    if (next !== feature) switchFeature(next);
  });
});
ui.btnNewGroup.addEventListener("click", () => void ssh.createGroup());
ui.btnNewConn.addEventListener("click", () => void ssh.createConnection());
ui.btnData.addEventListener("click", () => {
  openDataModal({
    toast,
    onImported: async () => {
      await Promise.all([ssh.init(), todos.init()]);
    },
  });
});

window.addEventListener("keydown", (ev) => {
  if (feature === "notes" && (ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === "s") {
    ev.preventDefault();
    void saveCurrent();
  }
  if (ev.key === "Escape" && !ui.picker.hidden) {
    closePicker();
  }
});

applyViewMode();
updateEditorBar();
renderTree();

// 恢复上次停留的功能页；首次启动默认进入笔记
let initialFeature: Feature = "notes";
try {
  const saved = localStorage.getItem(FEATURE_KEY);
  if (saved === "ssh" || saved === "todos" || saved === "files") initialFeature = saved;
} catch {
  // 忽略本地存储失败
}
switchFeature(initialFeature);
void ssh.init();
void todos.init();
void loadAppVersion();

// 恢复远程文件面板上次的展开状态
try {
  setSftpOpen(localStorage.getItem(SFTP_OPEN_KEY) === "1");
} catch {
  setSftpOpen(false);
}

// 导入数据后页面会刷新一次，用会话存储把导入结果提示带过来
try {
  const notice = sessionStorage.getItem("devpad.importNotice");
  if (notice) {
    sessionStorage.removeItem("devpad.importNotice");
    toast(notice);
  }
} catch {
  // 忽略会话存储失败
}
