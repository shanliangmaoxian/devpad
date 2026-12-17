import { api, type SshConnection, type SshGroup, type SshStore } from "./api";
import { askForm, askText, confirmAction, type FormField } from "./dialog";
import { icons } from "./icons";
import type { TerminalManager } from "./terminal";

function newId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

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
  btn.innerHTML = icons[icon] ?? "";
  return btn;
}

const COLLAPSE_KEY = "devpad.ssh.collapsed";

/** SSH 连接面板：管理分组与连接，双击连接在右侧终端中打开会话。 */
export class SshPanel {
  private store: SshStore = { groups: [], connections: [] };
  private collapsed = new Set<string>();
  /** 已保存服务器密码的连接 ID（密码本身保存在本地 secrets.json 中） */
  private savedIds = new Set<string>();
  private saveChain: Promise<void> = Promise.resolve();
  private activeConnId: string | null = null;

  constructor(
    private readonly groupsEl: HTMLElement,
    private readonly terminals: TerminalManager,
    private readonly toast: (message: string) => void,
  ) {
    try {
      const raw = localStorage.getItem(COLLAPSE_KEY);
      if (raw) {
        const ids: unknown = JSON.parse(raw);
        if (Array.isArray(ids)) {
          for (const id of ids) if (typeof id === "string") this.collapsed.add(id);
        }
      }
    } catch {
      // 忽略损坏的本地状态
    }
  }

  async init(): Promise<void> {
    try {
      const loaded = await api.loadSshStore();
      this.store = {
        groups: Array.isArray(loaded.groups) ? loaded.groups : [],
        connections: Array.isArray(loaded.connections) ? loaded.connections : [],
      };
    } catch (err) {
      this.toast(`读取 SSH 配置失败：${String(err)}`);
    }
    // 首次使用给一个默认分组，方便直接添加连接
    if (this.store.groups.length === 0) {
      this.store.groups.push({ id: newId(), name: "默认分组" });
      void this.persist();
    }
    await this.refreshSaved();
    this.render();
  }

  private async refreshSaved(): Promise<void> {
    const ids = this.store.connections.map((c) => c.id);
    if (ids.length === 0) {
      this.savedIds.clear();
      return;
    }
    try {
      this.savedIds = new Set(await api.savedSshPasswords(ids));
    } catch {
      // 密码文件不可用时按未保存处理
    }
  }

  /** 供外部（顶栏“新建连接”等）调用。 */
  async createConnection(groupId?: string): Promise<void> {
    if (this.store.groups.length === 0) {
      const group: SshGroup = { id: newId(), name: "默认分组" };
      this.store.groups.push(group);
      await this.persist();
      this.render();
      groupId = group.id;
    }
    await this.editConnection(groupId ?? this.store.groups[0].id, null);
  }

  async createGroup(): Promise<void> {
    const name = await askText({
      title: "新建分组",
      label: "分组名称",
      value: "新分组",
      confirmText: "创建",
    });
    if (!name || !name.trim()) return;
    this.store.groups.push({ id: newId(), name: name.trim() });
    await this.persist();
    this.render();
  }

  private persist(): Promise<void> {
    const snapshot: SshStore = {
      groups: this.store.groups.map((g) => ({ ...g })),
      connections: this.store.connections.map((c) => ({ ...c })),
    };
    this.saveChain = this.saveChain
      .then(() => api.saveSshStore(snapshot))
      .catch((err) => {
        this.toast(`保存 SSH 配置失败：${String(err)}`);
      });
    return this.saveChain;
  }

  private saveCollapsed(): void {
    try {
      localStorage.setItem(COLLAPSE_KEY, JSON.stringify([...this.collapsed]));
    } catch {
      // 忽略存储失败
    }
  }

  private connectionsOf(groupId: string): SshConnection[] {
    return this.store.connections.filter((c) => c.groupId === groupId);
  }

  private connLabel(conn: SshConnection): string {
    const name = conn.name.trim();
    if (name) return name;
    return conn.user?.trim() ? `${conn.user.trim()}@${conn.host.trim()}` : conn.host.trim();
  }

  private connSubtitle(conn: SshConnection): string {
    const user = conn.user?.trim();
    const host = conn.host.trim();
    const port = conn.port && conn.port !== 22 ? `:${conn.port}` : "";
    return `${user ? `${user}@` : ""}${host}${port}`;
  }

  render(): void {
    this.groupsEl.innerHTML = "";
    if (this.store.groups.length === 0) {
      const box = document.createElement("div");
      box.className = "ssh-empty";
      const text = document.createElement("div");
      text.className = "empty-hint";
      text.textContent = "还没有分组。先新建一个分组，再把常用服务器添加进去。";
      const btn = document.createElement("button");
      btn.className = "btn primary small";
      btn.innerHTML = `${icons["folder-plus"] ?? ""}<span>新建分组</span>`;
      btn.addEventListener("click", () => void this.createGroup());
      box.append(text, btn);
      this.groupsEl.append(box);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const group of this.store.groups) {
      frag.append(this.renderGroup(group));
    }
    this.groupsEl.append(frag);
  }

  private renderGroup(group: SshGroup): HTMLElement {
    const isCollapsed = this.collapsed.has(group.id);
    const conns = this.connectionsOf(group.id);
    const wrap = document.createElement("div");
    wrap.className = "ssh-group";

    const head = document.createElement("div");
    head.className = "ssh-group-head";
    head.title = isCollapsed ? "点击展开分组" : "点击收起分组";
    head.addEventListener("click", () => {
      if (isCollapsed) this.collapsed.delete(group.id);
      else this.collapsed.add(group.id);
      this.saveCollapsed();
      this.render();
    });

    const chevron = iconEl(isCollapsed ? "chevron-right" : "chevron-down", "tree-icon chevron");
    const folder = iconEl(isCollapsed ? "folder" : "folder-open", "tree-icon dir");
    const name = document.createElement("span");
    name.className = "ssh-group-name";
    name.textContent = group.name;
    name.title = group.name;
    const count = document.createElement("span");
    count.className = "ssh-count";
    count.textContent = String(conns.length);

    const actions = document.createElement("div");
    actions.className = "row-actions";
    const addBtn = iconButton("plus", "在此分组新建连接");
    addBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.editConnection(group.id, null);
    });
    const renameBtn = iconButton("edit", "重命名分组");
    renameBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.renameGroup(group);
    });
    const delBtn = iconButton("trash", "删除分组", "danger");
    delBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.deleteGroup(group);
    });
    actions.append(addBtn, renameBtn, delBtn);
    head.append(chevron, folder, name, count, actions);
    wrap.append(head);

    if (!isCollapsed) {
      const body = document.createElement("div");
      body.className = "ssh-group-body";
      if (conns.length === 0) {
        const hint = document.createElement("div");
        hint.className = "ssh-group-empty";
        hint.textContent = "该分组还没有连接";
        body.append(hint);
      } else {
        for (const conn of conns) body.append(this.renderConnection(conn));
      }
      wrap.append(body);
    }
    return wrap;
  }

  private renderConnection(conn: SshConnection): HTMLElement {
    const row = document.createElement("div");
    row.className = "ssh-conn" + (this.activeConnId === conn.id ? " active" : "");
    row.title = `${this.connLabel(conn)}\n${this.connSubtitle(conn)}\n单击选中，双击打开终端`;
    // 单击只选中，避免误触频繁建立连接；双击才真正打开终端
    row.addEventListener("click", () => {
      if (this.activeConnId === conn.id) return;
      this.activeConnId = conn.id;
      this.render();
    });
    row.addEventListener("dblclick", () => void this.connect(conn));

    const icon = iconEl("server", "tree-icon conn-ico");
    const text = document.createElement("div");
    text.className = "ssh-conn-text";
    const name = document.createElement("div");
    name.className = "ssh-conn-name";
    name.textContent = this.connLabel(conn);
    const sub = document.createElement("div");
    sub.className = "ssh-conn-sub";
    sub.textContent = this.connSubtitle(conn);
    text.append(name, sub);

    if (this.savedIds.has(conn.id)) {
      const key = iconEl("key", "ico conn-key");
      key.title = "已保存服务器密码";
      row.append(icon, text, key);
    } else {
      row.append(icon, text);
    }

    const actions = document.createElement("div");
    actions.className = "row-actions";
    const editBtn = iconButton("edit", "编辑连接");
    editBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.editConnection(conn.groupId, conn);
    });
    const delBtn = iconButton("trash", "删除连接", "danger");
    delBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.deleteConnection(conn);
    });
    actions.append(editBtn, delBtn);
    row.append(actions);
    return row;
  }

  private async connect(conn: SshConnection): Promise<void> {
    this.activeConnId = conn.id;
    this.render();
    const user = conn.user?.trim() || undefined;
    const identity = conn.identity?.trim() || undefined;
    await this.terminals.openSsh(
      { connId: conn.id, host: conn.host.trim(), user, port: conn.port || 22, identity },
      this.connLabel(conn),
    );
  }

  private async renameGroup(group: SshGroup): Promise<void> {
    const name = await askText({
      title: "重命名分组",
      label: "分组名称",
      value: group.name,
      confirmText: "保存",
    });
    if (!name || !name.trim() || name.trim() === group.name) return;
    group.name = name.trim();
    await this.persist();
    this.render();
  }

  private async deleteGroup(group: SshGroup): Promise<void> {
    const count = this.connectionsOf(group.id).length;
    const ok = await confirmAction({
      title: "删除分组",
      message:
        count > 0
          ? `分组“${group.name}”及其中的 ${count} 个连接将被删除，此操作不可撤销。`
          : `确定删除分组“${group.name}”吗？`,
      confirmText: "删除",
      danger: true,
    });
    if (!ok) return;
    this.store.groups = this.store.groups.filter((g) => g.id !== group.id);
    const removed = this.connectionsOf(group.id);
    this.store.connections = this.store.connections.filter((c) => c.groupId !== group.id);
    for (const conn of removed) {
      if (this.savedIds.has(conn.id)) {
        this.savedIds.delete(conn.id);
        void api.deleteSshPassword(conn.id).catch(() => {});
      }
    }
    if (this.activeConnId && removed.some((c) => c.id === this.activeConnId)) this.activeConnId = null;
    this.collapsed.delete(group.id);
    this.saveCollapsed();
    await this.persist();
    this.render();
  }

  private async deleteConnection(conn: SshConnection): Promise<void> {
    const ok = await confirmAction({
      title: "删除连接",
      message: `确定删除连接“${this.connLabel(conn)}”吗？已打开的终端会话不会关闭。`,
      confirmText: "删除",
      danger: true,
    });
    if (!ok) return;
    this.store.connections = this.store.connections.filter((c) => c.id !== conn.id);
    if (this.savedIds.has(conn.id)) {
      this.savedIds.delete(conn.id);
      try {
        await api.deleteSshPassword(conn.id);
      } catch (err) {
        this.toast(`清除已保存密码失败：${String(err)}`);
      }
    }
    if (this.activeConnId === conn.id) this.activeConnId = null;
    await this.persist();
    this.render();
  }

  private async editConnection(groupId: string, existing: SshConnection | null): Promise<void> {
    let draft: Record<string, string> = {
      name: existing?.name ?? "",
      host: existing?.host ?? "",
      port: String(existing?.port ?? 22),
      // 新连接默认 root 用户，可按需修改
      user: existing ? (existing.user ?? "") : "root",
      identity: existing?.identity ?? "",
      groupId: existing?.groupId ?? groupId,
      password: "",
      clearPassword: "false",
    };

    for (;;) {
      const hasSaved = existing !== null && this.savedIds.has(existing.id);
      const fields: FormField[] = [
        {
          name: "name",
          label: "名称（可选）",
          value: draft.name,
          placeholder: "例如：生产 Web 服务器",
        },
        {
          name: "host",
          label: "主机",
          value: draft.host,
          placeholder: "IP 或域名，如 10.0.0.1 / example.com",
          required: true,
        },
        { name: "port", label: "端口", value: draft.port, placeholder: "22" },
        { name: "user", label: "用户", value: draft.user, placeholder: "登录用户名，如 root" },
        {
          name: "password",
          label: hasSaved ? "服务器密码（已保存）" : "服务器密码（可选）",
          type: "password",
          value: draft.password,
          placeholder: hasSaved ? "留空保持已保存的密码" : "加密保存到本地，下次双击直接登录",
          hint: hasSaved
            ? "密码以 AES-256-GCM 加密保存在本地 secrets.json（密钥 secrets.key，权限 600），不会写入 ssh.json"
            : "填写后以 AES-256-GCM 加密保存在本地 secrets.json（密钥 secrets.key，权限 600），不会写入 ssh.json；留空则由 ssh 在终端里提示输入或使用密钥",
        },
        {
          name: "identity",
          label: "私钥路径（可选）",
          value: draft.identity,
          placeholder: "~/.ssh/id_ed25519，留空使用 ssh 默认配置",
        },
        {
          name: "groupId",
          label: "所属分组",
          type: "select",
          value: draft.groupId,
          options: this.store.groups.map((g) => ({ label: g.name, value: g.id })),
        },
      ];
      if (hasSaved && existing) {
        fields.push({
          name: "clearPassword",
          label: "清除已保存的服务器密码",
          type: "checkbox",
          value: draft.clearPassword,
        });
      }

      const values = await askForm({
        title: existing ? "编辑连接" : "新建连接",
        confirmText: existing ? "保存" : "创建",
        fields,
      });
      if (!values) return;

      const portText = values.port.trim();
      const port = portText === "" ? 22 : Number(portText);
      if (!Number.isInteger(port) || port < 1 || port > 65535) {
        this.toast("端口无效，应为 1-65535 的整数");
        draft = values;
        continue;
      }

      const groupExists = this.store.groups.some((g) => g.id === values.groupId);
      const targetGroup = groupExists ? values.groupId : (this.store.groups[0]?.id ?? groupId);
      const next: SshConnection = {
        id: existing?.id ?? newId(),
        groupId: targetGroup,
        name: values.name.trim(),
        host: values.host.trim(),
        user: values.user.trim() || null,
        port,
        identity: values.identity.trim() || null,
      };

      if (existing) {
        const idx = this.store.connections.findIndex((c) => c.id === existing.id);
        if (idx >= 0) this.store.connections[idx] = next;
        else this.store.connections.push(next);
      } else {
        this.store.connections.push(next);
      }
      // 新连接所在分组若处于收起状态，展开以便看到
      this.collapsed.delete(targetGroup);
      this.saveCollapsed();
      await this.persist();

      // 密码单独存入本地 secrets.json：填了新密码就保存/覆盖，勾选了清除就删除，留空则保持原状
      const password = values.password ?? "";
      if (password) {
        try {
          await api.saveSshPassword(next.id, password);
          this.savedIds.add(next.id);
        } catch (err) {
          this.toast(`保存密码失败：${String(err)}`);
        }
      } else if (existing && values.clearPassword === "true") {
        try {
          await api.deleteSshPassword(existing.id);
          this.savedIds.delete(existing.id);
        } catch (err) {
          this.toast(`清除密码失败：${String(err)}`);
        }
      }

      this.render();
      return;
    }
  }
}
