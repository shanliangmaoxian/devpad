import { api, type SftpEntry, type SftpTarget, type SshOptions } from "./api";
import { askText, confirmAction } from "./dialog";
import { pickLocal } from "./filepicker";
import { icons } from "./icons";

function iconEl(name: string, className: string): HTMLSpanElement {
  const span = document.createElement("span");
  span.className = className;
  span.innerHTML = icons[name] ?? "";
  return span;
}

function iconButton(icon: string, title: string, extraClass = ""): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.className = `icon-btn ${extraClass}`.trim();
  btn.title = title;
  btn.setAttribute("aria-label", title);
  btn.innerHTML = icons[icon] ?? "";
  return btn;
}

function connKey(opts: SshOptions): string {
  if (opts.connId) return `id:${opts.connId}`;
  return `${opts.user ?? ""}@${opts.host}:${opts.port ?? 22}`;
}

function joinRemote(dir: string, name: string): string {
  if (!dir || dir === "/") return `/${name}`;
  return dir.endsWith("/") ? `${dir}${name}` : `${dir}/${name}`;
}

function parentRemote(path: string): string | null {
  if (!path || path === "/") return null;
  const idx = path.lastIndexOf("/");
  if (idx <= 0) return "/";
  return path.slice(0, idx);
}

function fmtSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb < 10 ? kb.toFixed(1) : Math.round(kb)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
  const gb = mb / 1024;
  return `${gb.toFixed(1)} GB`;
}

/** SSH 页右侧的远程文件面板：浏览远程目录、上传本地文件、下载远程文件。 */
export class SftpPanel {
  private target: SftpTarget | null = null;
  private key = "";
  private label = "";
  private path = "";
  private entries: SftpEntry[] = [];
  private loading = false;
  private busyText: string | null = null;
  private error: string | null = null;
  /** 每条连接上次浏览到的远程目录，切换标签页后恢复 */
  private readonly lastPath = new Map<string, string>();
  /** 本地文件 / 文件夹选择器的起始目录 */
  private lastLocalKey: string | undefined;

  private readonly targetEl: HTMLElement;
  private readonly pathEl: HTMLElement;
  private readonly listEl: HTMLElement;
  private readonly statusEl: HTMLElement;
  private readonly upBtn: HTMLButtonElement;
  private readonly uploadBtn: HTMLButtonElement;
  private readonly mkdirBtn: HTMLButtonElement;
  private readonly refreshBtn: HTMLButtonElement;

  constructor(
    private readonly root: HTMLElement,
    private readonly toast: (message: string) => void,
    private readonly onClose: () => void,
  ) {
    this.targetEl = this.must("sftp-target");
    this.pathEl = this.must("sftp-path");
    this.listEl = this.must("sftp-list");
    this.statusEl = this.must("sftp-status");
    this.upBtn = this.must("btn-sftp-up");
    this.uploadBtn = this.must("btn-sftp-upload");
    this.mkdirBtn = this.must("btn-sftp-mkdir");
    this.refreshBtn = this.must("btn-sftp-refresh");

    this.upBtn.addEventListener("click", () => {
      const parent = parentRemote(this.path);
      if (parent !== null) void this.load(parent);
    });
    this.uploadBtn.addEventListener("click", () => void this.upload());
    this.mkdirBtn.addEventListener("click", () => void this.mkdir());
    this.refreshBtn.addEventListener("click", () => this.refresh());
    this.must<HTMLButtonElement>("btn-sftp-close").addEventListener("click", () => this.onClose());
    this.render();
  }

  private must<T extends HTMLElement>(id: string): T {
    const node = this.root.querySelector<T>(`#${id}`);
    if (!node) throw new Error(`缺少远程文件界面元素 #${id}`);
    return node;
  }

  /** 终端切换活动会话时调用：同步远程文件面板到该 SSH 连接。 */
  syncActive(info: { opts: SshOptions; label: string } | null): void {
    if (!info) {
      if (this.target === null) return;
      this.target = null;
      this.key = "";
      this.label = "";
      this.path = "";
      this.entries = [];
      this.error = null;
      this.loading = false;
      this.render();
      return;
    }
    const key = connKey(info.opts);
    if (this.target !== null && this.key === key) {
      this.label = info.label;
      this.render();
      return;
    }
    this.target = info.opts;
    this.key = key;
    this.label = info.label;
    this.path = this.lastPath.get(key) ?? "";
    this.entries = [];
    this.error = null;
    this.loading = false;
    this.render();
    if (!this.root.hidden) void this.load(this.path || null);
  }

  /** 打开面板或点击刷新时调用：重新读取当前目录（无连接时只显示提示）。 */
  refresh(): void {
    if (!this.target) {
      this.render();
      return;
    }
    if (this.busyText || this.loading) return;
    void this.load(this.path || null);
  }

  private setBusy(text: string): void {
    this.busyText = text;
    this.render();
  }

  private clearBusy(): void {
    this.busyText = null;
    this.render();
  }

  private async load(path: string | null): Promise<void> {
    const target = this.target;
    if (!target) return;
    this.loading = true;
    this.error = null;
    this.render();
    try {
      const res = await api.sftpList(target, path && path.length > 0 ? path : null);
      if (this.target !== target) return;
      this.path = res.path;
      this.entries = res.entries;
      this.lastPath.set(this.key, res.path);
    } catch (err) {
      if (this.target !== target) return;
      this.error = String(err);
      this.entries = [];
    } finally {
      if (this.target === target) {
        this.loading = false;
        this.render();
      }
    }
  }

  private async upload(): Promise<void> {
    const target = this.target;
    if (!target || this.loading || this.busyText) return;
    const picked = await pickLocal({
      title: "选择要上传的文件",
      confirmText: "上传",
      includeFiles: true,
      startKey: this.lastLocalKey,
    });
    if (!picked?.file) return;
    this.lastLocalKey = picked.dirKey;
    const name = picked.file.name;
    if (this.entries.some((e) => e.name === name && !e.isDir)) {
      const ok = await confirmAction({
        title: "覆盖远程文件",
        message: `远程目录中已存在“${name}”，继续上传会覆盖它。`,
        confirmText: "覆盖上传",
        danger: true,
      });
      if (!ok) return;
    }
    const remotePath = joinRemote(this.path, name);
    this.setBusy(`正在上传 ${name}…`);
    try {
      await api.sftpUpload(target, picked.file.key, this.path);
      this.toast(`已上传：${remotePath}`);
      await this.load(this.path);
    } catch (err) {
      this.toast(String(err));
    } finally {
      this.clearBusy();
    }
  }

  private async download(entry: SftpEntry): Promise<void> {
    const target = this.target;
    if (!target || this.loading || this.busyText) return;
    const remotePath = joinRemote(this.path, entry.name);
    const picked = await pickLocal({
      title: "选择下载保存位置",
      confirmText: "保存到此处",
      includeFiles: false,
      startKey: this.lastLocalKey,
    });
    if (!picked) return;
    this.lastLocalKey = picked.dirKey;
    this.setBusy(`正在下载 ${entry.name}…`);
    try {
      let saved: string;
      try {
        saved = await api.sftpDownload(target, remotePath, picked.dirKey, false);
      } catch (err) {
        const message = String(err);
        if (!message.includes("已存在同名文件")) throw err;
        const ok = await confirmAction({
          title: "覆盖本地文件",
          message: `${message}。要覆盖本地文件吗？`,
          confirmText: "覆盖",
          danger: true,
        });
        if (!ok) return;
        saved = await api.sftpDownload(target, remotePath, picked.dirKey, true);
      }
      this.toast(`已下载到：${saved}`);
    } catch (err) {
      this.toast(String(err));
    } finally {
      this.clearBusy();
    }
  }

  private async mkdir(): Promise<void> {
    const target = this.target;
    if (!target || this.loading || this.busyText) return;
    let name: string | null = null;
    for (;;) {
      const input = await askText({
        title: "新建远程文件夹",
        label: "文件夹名称",
        placeholder: "例如：logs",
        confirmText: "创建",
      });
      if (input === null) return;
      const trimmed = input.trim();
      if (!trimmed) continue;
      if (trimmed.includes("/") || trimmed.includes("\\") || trimmed === "." || trimmed === "..") {
        this.toast("文件夹名称不能包含斜杠，也不能是 . 或 ..");
        continue;
      }
      name = trimmed;
      break;
    }
    const remotePath = joinRemote(this.path, name);
    this.setBusy(`正在创建 ${name}…`);
    try {
      await api.sftpMkdir(target, remotePath);
      this.toast(`已创建文件夹：${remotePath}`);
      await this.load(this.path);
    } catch (err) {
      this.toast(String(err));
    } finally {
      this.clearBusy();
    }
  }

  private async remove(entry: SftpEntry): Promise<void> {
    const target = this.target;
    if (!target || this.loading || this.busyText) return;
    const remotePath = joinRemote(this.path, entry.name);
    const ok = await confirmAction({
      title: entry.isDir ? "删除远程文件夹" : "删除远程文件",
      message: entry.isDir
        ? `确定删除远程文件夹“${entry.name}”吗？只能删除空文件夹。`
        : `确定删除远程文件“${entry.name}”吗？此操作不可撤销。`,
      confirmText: "删除",
      danger: true,
    });
    if (!ok) return;
    this.setBusy(`正在删除 ${entry.name}…`);
    try {
      await api.sftpDelete(target, remotePath, entry.isDir);
      this.toast(`已删除：${remotePath}`);
      await this.load(this.path);
    } catch (err) {
      this.toast(String(err));
    } finally {
      this.clearBusy();
    }
  }

  // ---------- 渲染 ----------

  private render(): void {
    const target = this.target;
    const disabled = !target || this.loading || this.busyText !== null;
    this.uploadBtn.disabled = disabled;
    this.mkdirBtn.disabled = disabled;
    this.refreshBtn.disabled = disabled;
    this.upBtn.disabled = disabled || !this.path || this.path === "/";

    // 连接信息
    this.targetEl.innerHTML = "";
    if (target) {
      this.targetEl.append(iconEl("server", "ico sftp-target-ico"));
      const text = document.createElement("span");
      text.className = "sftp-target-text";
      const host = target.user
        ? `${target.user}@${target.host}`
        : target.host;
      const port = target.port && target.port !== 22 ? `:${target.port}` : "";
      text.textContent = this.label ? `${this.label} · ${host}${port}` : `${host}${port}`;
      text.title = text.textContent;
      this.targetEl.append(text);
    } else {
      this.targetEl.append(iconEl("server", "ico sftp-target-ico"));
      const text = document.createElement("span");
      text.className = "sftp-target-text";
      text.textContent = "未连接 SSH 会话";
      this.targetEl.append(text);
    }

    // 路径
    this.pathEl.textContent = this.path || "—";
    this.pathEl.title = this.path;

    // 状态行
    this.statusEl.hidden = !this.busyText;
    this.statusEl.textContent = this.busyText ?? "";
    this.statusEl.classList.toggle("busy", this.busyText !== null);

    // 列表
    this.listEl.innerHTML = "";
    if (!target) {
      this.listEl.append(
        this.emptyBox(
          "server",
          "还没有 SSH 会话",
          "在左侧双击一条 SSH 连接打开终端后，这里可以浏览远程文件，并上传或下载。",
        ),
      );
      return;
    }
    if (this.error) {
      const box = document.createElement("div");
      box.className = "sftp-error";
      const title = document.createElement("div");
      title.className = "sftp-error-title";
      title.textContent = "读取远程目录失败";
      const text = document.createElement("div");
      text.className = "sftp-error-text";
      text.textContent = this.error;
      const retry = document.createElement("button");
      retry.className = "btn small";
      retry.textContent = "重试";
      retry.addEventListener("click", () => void this.load(this.path || null));
      box.append(title, text, retry);
      this.listEl.append(box);
      return;
    }
    if (this.loading && this.entries.length === 0) {
      const hint = document.createElement("div");
      hint.className = "sftp-hint";
      hint.textContent = "正在读取远程目录…";
      this.listEl.append(hint);
      return;
    }
    if (this.entries.length === 0) {
      this.listEl.append(this.emptyBox("folder", "这个目录是空的", "点击上方上传按钮把本地文件传到这里。"));
      return;
    }
    const frag = document.createDocumentFragment();
    for (const entry of this.entries) frag.append(this.renderRow(entry));
    this.listEl.append(frag);
  }

  private emptyBox(icon: string, title: string, text: string): HTMLElement {
    const box = document.createElement("div");
    box.className = "sftp-empty";
    box.append(iconEl(icon, "ico big"));
    const t = document.createElement("div");
    t.className = "sftp-empty-title";
    t.textContent = title;
    const p = document.createElement("div");
    p.className = "sftp-empty-text";
    p.textContent = text;
    box.append(t, p);
    return box;
  }

  private renderRow(entry: SftpEntry): HTMLElement {
    const row = document.createElement("div");
    row.className = "sftp-row" + (entry.isDir ? " dir" : "");
    const disabled = this.loading || this.busyText !== null;
    row.title = entry.isDir
      ? `${entry.name}\n点击进入目录`
      : `${entry.name}\n${fmtSize(entry.size)} · ${entry.modified}\n双击下载`;

    const ico = iconEl(entry.isDir ? "folder" : "file-text", "ico sftp-row-ico");
    const main = document.createElement("div");
    main.className = "sftp-row-main";
    const name = document.createElement("div");
    name.className = "sftp-row-name";
    name.textContent = entry.name;
    const meta = document.createElement("div");
    meta.className = "sftp-row-meta";
    if (entry.isDir) {
      meta.textContent = `文件夹${entry.isSymlink ? "（符号链接）" : ""} · ${entry.modified}`;
    } else {
      meta.textContent = `${fmtSize(entry.size)}${entry.isSymlink ? " · 符号链接" : ""} · ${entry.modified}`;
    }
    main.append(name, meta);

    const actions = document.createElement("div");
    actions.className = "sftp-row-actions";
    if (!entry.isDir) {
      const dl = iconButton("download", "下载到本地");
      dl.addEventListener("click", (ev) => {
        ev.stopPropagation();
        void this.download(entry);
      });
      actions.append(dl);
    }
    const del = iconButton("trash", entry.isDir ? "删除文件夹" : "删除文件", "danger");
    del.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.remove(entry);
    });
    actions.append(del);

    row.append(ico, main, actions);
    if (entry.isDir) {
      row.addEventListener("click", () => {
        if (disabled) return;
        void this.load(joinRemote(this.path, entry.name));
      });
    } else {
      row.addEventListener("dblclick", () => {
        if (disabled) return;
        void this.download(entry);
      });
    }
    return row;
  }
}
