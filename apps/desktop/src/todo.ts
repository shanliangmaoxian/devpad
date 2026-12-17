import { api, type TodoEvent, type TodoGroup, type TodoItem, type TodoStore } from "./api";
import { askForm, askText, confirmAction, type FormField } from "./dialog";
import { icons } from "./icons";

type Filter = "all" | "active" | "completed" | "overdue";
type ViewMode = "list" | "stats";
type StatsRange = 7 | 14 | 30;
type ToastAction = { label: string; onClick: () => void };
type ToastFn = (message: string, action?: ToastAction) => void;

const FILTER_KEY = "devpad.todo.filter";
const GROUP_KEY = "devpad.todo.group";
const MODE_KEY = "devpad.todo.mode.v2";
const RANGE_KEY = "devpad.todo.range";
const COLLAPSED_KEY = "devpad.todo.collapsed";
const STATS_SUBTASKS_KEY = "devpad.todo.stats.subtasks";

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

function normalize(store: TodoStore): TodoStore {
  return {
    groups: Array.isArray(store.groups) ? store.groups : [],
    todos: (Array.isArray(store.todos) ? store.todos : []).map((todo) => ({
      ...todo,
      parentId: todo.parentId ?? null,
      notes: todo.notes ?? "",
      dueAt: todo.dueAt ?? null,
      events: Array.isArray(todo.events) ? todo.events : [],
    })),
  };
}

// ---------- 时间流推导（与 Rust 侧一致：最后一个事件决定状态） ----------

function isCompleted(todo: TodoItem): boolean {
  return todo.events[todo.events.length - 1]?.kind === "completed";
}

function createdAt(todo: TodoItem): number {
  return todo.events[0]?.at ?? 0;
}

/** 最近一次进入「进行中」的时间：创建或最近一次重新激活 */
function activatedAt(todo: TodoItem): number {
  for (let i = todo.events.length - 1; i >= 0; i--) {
    if (todo.events[i].kind !== "completed") return todo.events[i].at;
  }
  return createdAt(todo);
}

function completedAt(todo: TodoItem): number | null {
  const last = todo.events[todo.events.length - 1];
  return last?.kind === "completed" ? last.at : null;
}

function completionCount(todo: TodoItem): number {
  return todo.events.filter((event) => event.kind === "completed").length;
}

function reopenCount(todo: TodoItem): number {
  return todo.events.filter((event) => event.kind === "activated").length;
}

function eventLabel(kind: TodoEvent["kind"]): string {
  switch (kind) {
    case "created":
      return "创建";
    case "completed":
      return "完成";
    case "activated":
      return "重新激活";
  }
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

/** 完整时间：YYYY-MM-DD HH:mm:ss */
function fmtFull(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

/** 列表里的短时间：同年省略年份 */
function fmtShort(ms: number): string {
  const d = new Date(ms);
  const short = `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  return d.getFullYear() === new Date().getFullYear() ? short : `${d.getFullYear()}-${short}`;
}

/** 时长：天 / 小时 / 分钟 / 秒 */
function fmtDuration(ms: number): string {
  const sec = Math.max(0, Math.floor(ms / 1000));
  const days = Math.floor(sec / 86400);
  const hours = Math.floor((sec % 86400) / 3600);
  const minutes = Math.floor((sec % 3600) / 60);
  const seconds = sec % 60;
  if (days > 0) return `${days} 天 ${hours} 小时`;
  if (hours > 0) return `${hours} 小时 ${minutes} 分钟`;
  if (minutes > 0) return `${minutes} 分钟`;
  return `${seconds} 秒`;
}

/** 统计卡片用的紧凑时长：1.5 天 / 3.2 小时 / 42 分钟 / 18 秒 */
function fmtDurationCompact(ms: number): string {
  const sec = Math.max(0, Math.round(ms / 1000));
  if (sec < 60) return `${sec} 秒`;
  const minutes = sec / 60;
  if (minutes < 60) return `${Math.round(minutes)} 分钟`;
  const hours = minutes / 60;
  if (hours < 24) return `${hours < 10 ? hours.toFixed(1) : Math.round(hours)} 小时`;
  const days = hours / 24;
  return `${days < 10 ? days.toFixed(1) : Math.round(days)} 天`;
}

interface Counts {
  active: number;
  completed: number;
  total: number;
}

/** 本地时区的日期键：YYYY-MM-DD（用于按天聚合事件） */
function dayKey(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

const DAY_MS = 86_400_000;

/** 本地时区当天 00:00 的时间戳 */
function startOfDay(ms: number): number {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** 把 <input type="date"> 的 YYYY-MM-DD 转成当天 23:59:59.999 的时间戳；空串或非法值返回 null */
function dueFromDateInput(value: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value.trim());
  if (!m) return null;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]), 23, 59, 59, 999);
  return Number.isNaN(d.getTime()) ? null : d.getTime();
}

/** 把截止时间转成日期输入框需要的 YYYY-MM-DD；未设置返回空串 */
function dateInputFromDue(dueAt: number | null | undefined): string {
  return dueAt == null ? "" : dayKey(dueAt);
}

/** 截止时间展示：YYYY-MM-DD HH:mm */
function fmtDueFull(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

interface DueInfo {
  label: string;
  state: "overdue" | "today" | "soon" | "normal";
}

/** 截止日期相对今天的展示文案；未设置截止日期返回 null。 */
function dueInfo(todo: TodoItem, now = Date.now()): DueInfo | null {
  if (todo.dueAt == null) return null;
  const due = new Date(todo.dueAt);
  const short = `${pad2(due.getMonth() + 1)}-${pad2(due.getDate())}`;
  if (isCompleted(todo)) return { label: `截止 ${short}`, state: "normal" };
  const diffDays = Math.round((startOfDay(todo.dueAt) - startOfDay(now)) / DAY_MS);
  if (diffDays < 0) return { label: `已逾期 ${-diffDays} 天`, state: "overdue" };
  if (diffDays === 0) return { label: "今天截止", state: "today" };
  if (diffDays === 1) return { label: "明天截止", state: "soon" };
  return { label: `截止 ${short}`, state: "normal" };
}

/** 是否已逾期：未完成且当前时间已过截止日期当天 23:59:59。 */
function isOverdue(todo: TodoItem, now = Date.now()): boolean {
  return !isCompleted(todo) && todo.dueAt != null && todo.dueAt < now;
}

/** 待办面板：左侧分组、右侧列表与详情（含完整时间流）。 */
export class TodoPanel {
  private store: TodoStore = { groups: [], todos: [] };
  private selectedGroup = "all";
  private filter: Filter = "all";
  private mode: ViewMode = "stats";
  private statsRange: StatsRange = 14;
  private selectedTodoId: string | null = null;
  private quickGroupId = "";
  private busy = false;
  /** 已折叠子任务的上级待办 ID；默认全部展开 */
  private collapsed = new Set<string>();
  /** 列表搜索关键词（标题 / 备注） */
  private query = "";
  /** 统计是否包含子任务；默认只统计顶层任务 */
  private statsIncludeSubtasks = false;

  private readonly rootEl: HTMLElement;
  private readonly groupsEl: HTMLElement;
  private readonly viewTitleEl: HTMLElement;
  private readonly statsEl: HTMLElement;
  private readonly modeEl: HTMLElement;
  private readonly filterEl: HTMLElement;
  private readonly searchWrapEl: HTMLElement;
  private readonly searchInput: HTMLInputElement;
  private readonly quickAddEl: HTMLElement;
  private readonly contentEl: HTMLElement;
  private readonly statsPanelEl: HTMLElement;
  private readonly quickInput: HTMLInputElement;
  private readonly quickDueInput: HTMLInputElement;
  private readonly quickGroupEl: HTMLSelectElement;
  private readonly quickBtn: HTMLButtonElement;
  private readonly listEl: HTMLElement;
  private readonly detailEl: HTMLElement;

  constructor(
    root: HTMLElement,
    private readonly toast: ToastFn,
  ) {
    this.rootEl = root;
    this.groupsEl = this.must(root, "todo-groups");
    this.viewTitleEl = this.must(root, "todo-view-title");
    this.statsEl = this.must(root, "todo-stats");
    this.modeEl = this.must(root, "todo-mode");
    this.filterEl = this.must(root, "todo-filter");
    this.searchWrapEl = this.must(root, "todo-search-wrap");
    this.searchInput = this.must(root, "todo-search");
    this.quickAddEl = this.must(root, "todo-quick-add");
    this.contentEl = this.must(root, "todo-content");
    this.statsPanelEl = this.must(root, "todo-stats-panel");
    this.quickInput = this.must(root, "todo-quick-input");
    this.quickDueInput = this.must(root, "todo-quick-due");
    this.quickGroupEl = this.must(root, "todo-quick-group");
    this.quickBtn = this.must(root, "todo-quick-btn");
    this.listEl = this.must(root, "todo-list");
    this.detailEl = this.must(root, "todo-detail");

    try {
      const savedFilter = localStorage.getItem(FILTER_KEY);
      if (
        savedFilter === "all" ||
        savedFilter === "active" ||
        savedFilter === "completed" ||
        savedFilter === "overdue"
      ) {
        this.filter = savedFilter;
      }
      const savedGroup = localStorage.getItem(GROUP_KEY);
      if (savedGroup) this.selectedGroup = savedGroup;
      const savedMode = localStorage.getItem(MODE_KEY);
      if (savedMode === "list" || savedMode === "stats") this.mode = savedMode;
      const savedRange = Number(localStorage.getItem(RANGE_KEY));
      if (savedRange === 7 || savedRange === 14 || savedRange === 30) this.statsRange = savedRange;
      this.statsIncludeSubtasks = localStorage.getItem(STATS_SUBTASKS_KEY) === "1";
      const savedCollapsed = localStorage.getItem(COLLAPSED_KEY);
      if (savedCollapsed) {
        const ids: unknown = JSON.parse(savedCollapsed);
        if (Array.isArray(ids)) {
          this.collapsed = new Set(ids.filter((id): id is string => typeof id === "string"));
        }
      }
    } catch {
      // 忽略本地存储失败
    }

    root.querySelector<HTMLButtonElement>("#btn-todo-new-group")?.addEventListener("click", () => {
      void this.createGroup();
    });
    root.querySelector<HTMLButtonElement>("#btn-todo-new")?.addEventListener("click", () => {
      void this.newTodo();
    });
    this.quickBtn.addEventListener("click", () => void this.quickAdd());
    this.quickInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.isComposing) {
        ev.preventDefault();
        void this.quickAdd();
      }
    });
    this.quickDueInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.isComposing) {
        ev.preventDefault();
        void this.quickAdd();
      }
    });
    this.quickGroupEl.addEventListener("change", () => {
      this.quickGroupId = this.quickGroupEl.value;
      this.renderQuickAdd();
      this.quickInput.focus();
    });
    this.searchInput.addEventListener("input", () => {
      this.query = this.searchInput.value.trim();
      this.renderList();
    });
    this.searchInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        this.setQuery("");
      }
    });
    this.modeEl.querySelectorAll<HTMLButtonElement>("button").forEach((btn) => {
      btn.addEventListener("click", () => {
        const next: ViewMode = btn.dataset.mode === "stats" ? "stats" : "list";
        if (this.mode === next) return;
        this.mode = next;
        this.persistUi();
        this.render();
      });
    });
    this.filterEl.querySelectorAll<HTMLButtonElement>("button").forEach((btn) => {
      btn.addEventListener("click", () => {
        const next = btn.dataset.filter;
        if (next !== "all" && next !== "active" && next !== "completed" && next !== "overdue") {
          return;
        }
        if (this.filter === next) return;
        this.filter = next;
        this.persistUi();
        this.render();
      });
    });
    document.addEventListener("keydown", (ev) => this.handleKeydown(ev));
  }

  private must<T extends HTMLElement>(root: HTMLElement, id: string): T {
    const node = root.querySelector<T>(`#${id}`);
    if (!node) throw new Error(`缺少待办界面元素 #${id}`);
    return node;
  }

  async init(): Promise<void> {
    try {
      this.store = normalize(await api.loadTodoStore());
    } catch (err) {
      this.toast(`读取待办失败：${String(err)}`);
    }
    if (this.selectedGroup !== "all" && !this.store.groups.some((g) => g.id === this.selectedGroup)) {
      this.selectedGroup = "all";
    }
    this.quickGroupId = this.store.groups[0]?.id ?? "";
    this.render();
  }

  private persistUi(): void {
    try {
      localStorage.setItem(FILTER_KEY, this.filter);
      localStorage.setItem(GROUP_KEY, this.selectedGroup);
      localStorage.setItem(MODE_KEY, this.mode);
      localStorage.setItem(RANGE_KEY, String(this.statsRange));
      localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...this.collapsed]));
      localStorage.setItem(STATS_SUBTASKS_KEY, this.statsIncludeSubtasks ? "1" : "0");
    } catch {
      // 忽略本地存储失败
    }
  }

  /** 更新搜索关键词并同步输入框，然后刷新列表。 */
  private setQuery(value: string): void {
    this.query = value.trim();
    if (this.searchInput.value !== value) this.searchInput.value = value;
    this.renderList();
  }

  /** 所有写操作都走 Rust 命令，成功后用返回的完整数据整体替换本地状态。 */
  private async mutate(
    action: () => Promise<TodoStore>,
    successMessage?: string,
    successAction?: ToastAction,
  ): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    try {
      const next = normalize(await action());
      this.store = next;
      if (this.selectedGroup !== "all" && !next.groups.some((g) => g.id === this.selectedGroup)) {
        this.selectedGroup = "all";
        this.persistUi();
      }
      if (this.selectedTodoId && !next.todos.some((t) => t.id === this.selectedTodoId)) {
        this.selectedTodoId = null;
      }
      if (!next.groups.some((g) => g.id === this.quickGroupId)) {
        this.quickGroupId = next.groups[0]?.id ?? "";
      }
      this.render();
      if (successMessage) this.toast(successMessage, successAction);
      return true;
    } catch (err) {
      this.toast(String(err));
      return false;
    } finally {
      this.busy = false;
    }
  }

  // ---------- 分组操作 ----------

  private async createGroup(): Promise<void> {
    const name = await askText({
      title: "新建分组",
      label: "分组名称",
      value: "",
      placeholder: "例如：工作 / 生活 / 本周",
      confirmText: "创建",
    });
    if (!name || !name.trim()) return;
    const before = new Set(this.store.groups.map((g) => g.id));
    const ok = await this.mutate(() => api.todoAddGroup(name.trim()));
    if (!ok) return;
    const created = this.store.groups.find((g) => !before.has(g.id));
    if (created) {
      this.selectedGroup = created.id;
      this.quickGroupId = created.id;
      this.persistUi();
      this.render();
    }
  }

  private async renameGroup(group: TodoGroup): Promise<void> {
    const name = await askText({
      title: "重命名分组",
      label: "分组名称",
      value: group.name,
      confirmText: "保存",
    });
    if (!name || !name.trim() || name.trim() === group.name) return;
    await this.mutate(() => api.todoRenameGroup(group.id, name.trim()));
  }

  private async deleteGroup(group: TodoGroup): Promise<void> {
    const removed = this.store.todos
      .filter((t) => t.groupId === group.id)
      .map((t) => ({ ...t, events: t.events.map((e) => ({ ...e })) }));
    const count = removed.length;
    const ok = await confirmAction({
      title: "删除分组",
      message:
        count > 0
          ? `分组“${group.name}”及其中的 ${count} 条待办（含完整时间流）将被删除，删除后可在提示条中撤销。`
          : `确定删除分组“${group.name}”吗？删除后可在提示条中撤销。`,
      confirmText: "删除",
      danger: true,
    });
    if (!ok) return;
    const groupCopy: TodoGroup = { ...group };
    await this.mutate(() => api.todoDeleteGroup(group.id), `已删除分组：${group.name}`, {
      label: "撤销",
      onClick: () => void this.undoDeleteGroup(groupCopy, removed),
    });
  }

  private async undoDeleteGroup(group: TodoGroup, todos: TodoItem[]): Promise<void> {
    const ok = await this.mutate(
      () => api.todoRestoreGroup(group, todos),
      `已恢复分组：${group.name}`,
    );
    if (!ok) return;
    this.selectedGroup = group.id;
    this.quickGroupId = group.id;
    this.persistUi();
    this.render();
  }

  // ---------- 待办操作 ----------

  private async newTodo(): Promise<void> {
    if (this.store.groups.length === 0) {
      this.toast("请先新建一个分组");
      return;
    }
    const defaultGroup =
      this.selectedGroup !== "all" ? this.selectedGroup : this.quickTargetGroupId();
    const values = await askForm({
      title: "新建待办",
      confirmText: "创建",
      fields: [
        {
          name: "title",
          label: "待办内容",
          placeholder: "要做什么？",
          required: true,
        },
        {
          name: "notes",
          label: "备注（可选）",
          type: "textarea",
          placeholder: "补充说明、步骤或链接…",
        },
        {
          name: "due",
          label: "截止日期（可选）",
          type: "date",
          hint: "留空表示不设截止日期；按所选日期当天 23:59 判断是否逾期。",
        },
        {
          name: "groupId",
          label: "所属分组",
          type: "select",
          value: defaultGroup,
          options: this.store.groups.map((g) => ({ label: g.name, value: g.id })),
        },
      ],
    });
    if (!values) return;
    const groupId = this.store.groups.some((g) => g.id === values.groupId)
      ? values.groupId
      : defaultGroup;
    const dueAt = dueFromDateInput(values.due ?? "");
    await this.mutate(
      () => api.todoAdd(groupId, values.title, values.notes ?? "", dueAt),
      "已创建待办",
    );
  }

  private quickTargetGroupId(): string {
    if (this.selectedGroup !== "all") return this.selectedGroup;
    if (this.store.groups.some((g) => g.id === this.quickGroupId)) return this.quickGroupId;
    return this.store.groups[0]?.id ?? "";
  }

  private async quickAdd(): Promise<void> {
    const title = this.quickInput.value.trim();
    if (!title) {
      this.quickInput.focus();
      return;
    }
    const groupId = this.quickTargetGroupId();
    if (!groupId) {
      this.toast("请先新建一个分组");
      return;
    }
    if (this.busy) return;
    const dueAt = dueFromDateInput(this.quickDueInput.value);
    this.quickInput.value = "";
    // 当前筛选 / 搜索会让新待办不可见时，自动回到“全部”并清空搜索
    if (this.filter === "completed" || this.filter === "overdue") {
      this.filter = "all";
      this.persistUi();
    }
    if (this.query) this.setQuery("");
    const ok = await this.mutate(() => api.todoAdd(groupId, title, "", dueAt));
    if (!ok) this.quickInput.value = title;
    else this.quickDueInput.value = "";
    this.quickInput.focus();
  }

  private async toggleTodo(todo: TodoItem): Promise<void> {
    const wasCompleted = isCompleted(todo);
    let message: string;
    if (wasCompleted) {
      const doneKids = this.childrenOf(todo.id).filter(isCompleted);
      if (doneKids.length > 0) {
        message = `已重新激活：${todo.title}（同时重新激活 ${doneKids.length} 个子任务）`;
      } else if (todo.parentId) {
        const parent = this.store.todos.find((t) => t.id === todo.parentId);
        message =
          parent && isCompleted(parent)
            ? `已重新激活：${todo.title}，上级「${parent.title}」已自动重新激活`
            : `已重新激活：${todo.title}`;
      } else {
        message = `已重新激活：${todo.title}`;
      }
    } else {
      const kids = this.childrenOf(todo.id);
      const activeKids = kids.filter((k) => !isCompleted(k));
      if (activeKids.length > 0) {
        message = `已完成：${todo.title}（同时完成 ${activeKids.length} 个子任务）`;
      } else if (todo.parentId) {
        const parent = this.store.todos.find((t) => t.id === todo.parentId);
        const siblings = parent ? this.childrenOf(parent.id) : [];
        const parentWillComplete =
          parent !== undefined &&
          !isCompleted(parent) &&
          siblings.every((s) => s.id === todo.id || isCompleted(s));
        message = parentWillComplete
          ? `已完成：${todo.title}，上级「${parent.title}」已自动完成`
          : `已完成：${todo.title}`;
      } else {
        message = `已完成：${todo.title}`;
      }
    }
    await this.mutate(() => api.todoToggle(todo.id), message);
  }

  /** 在上级任务下添加子任务；若上级已完成，后端会自动重新激活它。 */
  private async addSubtask(parent: TodoItem, title: string): Promise<boolean> {
    const trimmed = title.trim();
    if (!trimmed) return false;
    const parentCompleted = isCompleted(parent);
    // 展开所有上级，确保新子任务在列表中可见
    let pid: string | null = parent.id;
    while (pid) {
      this.collapsed.delete(pid);
      pid = this.store.todos.find((t) => t.id === pid)?.parentId ?? null;
    }
    // 上级已完成时后端会连同已完成的上级链一起重新激活，提示里如实说明
    let reopenedAncestors = 0;
    if (parentCompleted) {
      let ancId = parent.parentId;
      while (ancId) {
        const anc = this.store.todos.find((t) => t.id === ancId);
        if (!anc) break;
        if (isCompleted(anc)) reopenedAncestors++;
        ancId = anc.parentId;
      }
    }
    const message = parentCompleted
      ? reopenedAncestors > 0
        ? `已添加子任务，并重新激活「${parent.title}」及 ${reopenedAncestors} 个上级任务`
        : `已添加子任务，并重新激活「${parent.title}」`
      : `已添加子任务：${trimmed}`;
    return this.mutate(() => api.todoAddSubtask(parent.id, trimmed), message);
  }

  private async editTodo(todo: TodoItem): Promise<void> {
    const completed = isCompleted(todo);
    const fields: FormField[] = [
      {
        name: "title",
        label: "待办内容",
        value: todo.title,
        required: true,
        hint: completed
          ? "已完成的任务可以直接修改内容，不会改变完成状态与时间流；如需继续处理请使用“重新激活”。"
          : undefined,
      },
      {
        name: "notes",
        label: "备注（可选）",
        type: "textarea",
        value: todo.notes,
        placeholder: "补充说明、步骤或链接…",
      },
      {
        name: "due",
        label: "截止日期（可选）",
        type: "date",
        value: dateInputFromDue(todo.dueAt),
        hint: "清空即取消截止日期；按所选日期当天 23:59 判断是否逾期。",
      },
    ];
    // 子任务的分组跟随上级任务，不提供分组选择
    if (!todo.parentId) {
      fields.push({
        name: "groupId",
        label: "所属分组",
        type: "select",
        value: todo.groupId,
        options: this.store.groups.map((g) => ({ label: g.name, value: g.id })),
      });
    }
    const values = await askForm({
      title: todo.parentId ? "编辑子任务" : "编辑待办",
      confirmText: "保存",
      fields,
    });
    if (!values) return;
    const groupId = this.store.groups.some((g) => g.id === values.groupId)
      ? values.groupId
      : todo.groupId;
    const dueAt = dueFromDateInput(values.due ?? "");
    await this.mutate(
      () => api.todoUpdate(todo.id, groupId, values.title, values.notes ?? "", dueAt),
      "已保存修改",
    );
  }

  /** 双击标题快速改标题（只改标题，其余字段保持不变）。 */
  private async quickEditTitle(todo: TodoItem): Promise<void> {
    const next = await askText({
      title: todo.parentId ? "快速编辑子任务" : "快速编辑待办",
      label: "待办内容",
      value: todo.title,
      confirmText: "保存",
    });
    if (next === null) return;
    const title = next.trim();
    if (!title || title === todo.title) return;
    await this.mutate(
      () => api.todoUpdate(todo.id, todo.groupId, title, todo.notes, todo.dueAt ?? null),
      "已修改标题",
    );
  }

  /** 抓取待办及其全部子孙的深拷贝，用于删除后撤销。 */
  private snapshotSubtree(id: string): TodoItem[] {
    const ids = new Set<string>();
    const walk = (pid: string): void => {
      ids.add(pid);
      for (const child of this.childrenOf(pid)) walk(child.id);
    };
    walk(id);
    return this.store.todos
      .filter((t) => ids.has(t.id))
      .map((t) => ({ ...t, events: t.events.map((e) => ({ ...e })) }));
  }

  private async deleteTodo(todo: TodoItem): Promise<void> {
    const removed = this.snapshotSubtree(todo.id);
    const descendants = removed.length - 1;
    const extra =
      descendants > 0 ? `它的 ${descendants} 个子任务和完整时间流` : "它的完整时间流";
    const ok = await confirmAction({
      title: "删除待办",
      message: `确定删除“${todo.title}”吗？${extra}也会一并删除，删除后可在提示条中撤销。`,
      confirmText: "删除",
      danger: true,
    });
    if (!ok) return;
    await this.mutate(() => api.todoDelete(todo.id), `已删除待办：${todo.title}`, {
      label: "撤销",
      onClick: () => void this.undoDeleteTodos(removed),
    });
  }

  private async undoDeleteTodos(todos: TodoItem[]): Promise<void> {
    const ok = await this.mutate(() => api.todoRestoreTodos(todos), "已恢复待办");
    if (!ok) return;
    // 让恢复出来的待办一定可见：切回全部、清空搜索、展开上级并选中
    this.filter = "all";
    if (this.query) this.setQuery("");
    const root = todos.find((t) => !todos.some((other) => other.id === t.parentId));
    if (root) {
      this.selectedTodoId = root.id;
      let pid = root.parentId;
      while (pid) {
        this.collapsed.delete(pid);
        pid = this.store.todos.find((t) => t.id === pid)?.parentId ?? null;
      }
    }
    this.persistUi();
    this.render();
  }

  // ---------- 层级辅助 ----------

  /** 直接子任务（按存储顺序）。 */
  private childrenOf(id: string): TodoItem[] {
    return this.store.todos.filter((t) => t.parentId === id);
  }

  /** 只看顶层待办（列表以顶层任务为入口，子任务嵌套在下面展示）。 */
  private topLevelOf(todos: TodoItem[]): TodoItem[] {
    return todos.filter((t) => !t.parentId);
  }

  /** 子任务排序：未完成在前、已完成在后；同状态按创建时间升序。 */
  private sortChildren(todos: TodoItem[]): TodoItem[] {
    return [...todos].sort((a, b) => {
      const ca = isCompleted(a) ? 1 : 0;
      const cb = isCompleted(b) ? 1 : 0;
      if (ca !== cb) return ca - cb;
      return createdAt(a) - createdAt(b);
    });
  }

  private toggleCollapsed(id: string): void {
    if (this.collapsed.has(id)) this.collapsed.delete(id);
    else this.collapsed.add(id);
    this.persistUi();
    this.render();
  }

  /** 列表键盘操作：↑/↓ 移动选中项，空格切换完成，E 编辑，/ 聚焦搜索框。 */
  private handleKeydown(ev: KeyboardEvent): void {
    if (this.rootEl.hidden || this.mode !== "list") return;
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    if (document.querySelector(".dialog-overlay")) return;
    const active = document.activeElement;
    // 焦点在输入控件或按钮上时不拦截按键，避免和控件自身的空格 / 回车行为冲突
    const typing =
      active instanceof HTMLInputElement ||
      active instanceof HTMLTextAreaElement ||
      active instanceof HTMLSelectElement ||
      active instanceof HTMLButtonElement ||
      active instanceof HTMLAnchorElement ||
      (active instanceof HTMLElement && active.isContentEditable);
    if (typing) return;

    if (ev.key === "/") {
      ev.preventDefault();
      this.searchInput.focus();
      return;
    }
    const rows = [...this.listEl.querySelectorAll<HTMLElement>(".todo-item")];
    if (rows.length === 0) return;
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      const current = rows.findIndex((row) => row.dataset.todoId === this.selectedTodoId);
      const down = ev.key === "ArrowDown";
      const nextIndex =
        current === -1
          ? down
            ? 0
            : rows.length - 1
          : Math.min(rows.length - 1, Math.max(0, current + (down ? 1 : -1)));
      const id = rows[nextIndex]?.dataset.todoId;
      if (!id) return;
      this.selectedTodoId = id;
      this.render();
      this.listEl
        .querySelector<HTMLElement>(".todo-item.selected")
        ?.scrollIntoView({ block: "nearest" });
      return;
    }
    const selected = this.store.todos.find((t) => t.id === this.selectedTodoId);
    if (!selected) return;
    if (ev.key === " ") {
      ev.preventDefault();
      void this.toggleTodo(selected);
    } else if (ev.key === "e" || ev.key === "E") {
      ev.preventDefault();
      void this.editTodo(selected);
    }
  }

  /** 从统计页跳到列表视图，并按需切换筛选 / 选中项 / 分组。 */
  private goToList(next: {
    filter?: Filter;
    selectedTodoId?: string | null;
    group?: string;
  }): void {
    this.mode = "list";
    if (next.filter) this.filter = next.filter;
    if (next.group !== undefined) this.selectedGroup = next.group;
    if (next.selectedTodoId !== undefined) this.selectedTodoId = next.selectedTodoId;
    if (this.query) {
      this.query = "";
      this.searchInput.value = "";
    }
    this.persistUi();
    this.render();
  }

  /** 在列表中打开某条待办的详情（展开全部上级并滚动到可见位置）。 */
  private openTodoInList(todo: TodoItem): void {
    let pid = todo.parentId;
    while (pid) {
      this.collapsed.delete(pid);
      pid = this.store.todos.find((t) => t.id === pid)?.parentId ?? null;
    }
    this.goToList({ filter: "all", selectedTodoId: todo.id });
    requestAnimationFrame(() => {
      this.listEl
        .querySelector<HTMLElement>(".todo-item.selected")
        ?.scrollIntoView({ block: "center" });
    });
  }

  // ---------- 渲染 ----------

  private render(): void {
    this.renderGroups();
    this.renderHeader();
    const statsMode = this.mode === "stats";
    this.quickAddEl.hidden = statsMode;
    this.contentEl.hidden = statsMode;
    this.statsPanelEl.hidden = !statsMode;
    if (statsMode) {
      this.renderStats();
    } else {
      this.renderQuickAdd();
      this.renderList();
      this.renderDetail();
    }
  }

  private scopedTodos(groupId: string | null): TodoItem[] {
    return groupId === null
      ? this.store.todos
      : this.store.todos.filter((t) => t.groupId === groupId);
  }

  private counts(todos: TodoItem[]): Counts {
    const completed = todos.filter(isCompleted).length;
    return { active: todos.length - completed, completed, total: todos.length };
  }

  private renderGroups(): void {
    this.groupsEl.innerHTML = "";
    this.groupsEl.append(this.renderGroupRow(null, "全部待办", this.counts(this.store.todos)));
    for (const group of this.store.groups) {
      this.groupsEl.append(
        this.renderGroupRow(group, group.name, this.counts(this.scopedTodos(group.id))),
      );
    }
  }

  private renderGroupRow(group: TodoGroup | null, name: string, counts: Counts): HTMLElement {
    const id = group?.id ?? "all";
    const row = document.createElement("div");
    row.className = "todo-group-row" + (this.selectedGroup === id ? " active" : "");
    row.title = `${name}：进行中 ${counts.active}，已完成 ${counts.completed}`;
    row.addEventListener("click", () => {
      if (this.selectedGroup === id) return;
      this.selectedGroup = id;
      if (group) this.quickGroupId = group.id;
      this.persistUi();
      this.render();
    });

    row.append(iconEl(group ? "folder" : "layers", "tree-icon dir"));
    const label = document.createElement("span");
    label.className = "todo-group-name";
    label.textContent = name;
    row.append(label);

    const count = document.createElement("span");
    count.className = "todo-count" + (counts.active === 0 && counts.total > 0 ? " done" : "");
    count.textContent = String(counts.active);
    count.title = `${counts.active} 个进行中 / 共 ${counts.total} 个`;
    row.append(count);

    if (group) {
      const actions = document.createElement("div");
      actions.className = "row-actions";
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
      actions.append(renameBtn, delBtn);
      row.append(actions);
    }
    return row;
  }

  private renderHeader(): void {
    const group =
      this.selectedGroup === "all"
        ? null
        : (this.store.groups.find((g) => g.id === this.selectedGroup) ?? null);
    this.viewTitleEl.textContent = group ? group.name : "全部待办";
    const scoped = this.scopedTodos(group?.id ?? null);
    const counts = this.counts(scoped);
    const overdue = scoped.filter((t) => isOverdue(t)).length;
    this.statsEl.textContent = `进行中 ${counts.active} · 已完成 ${counts.completed}${overdue > 0 ? ` · 逾期 ${overdue}` : ""}`;
    this.filterEl.hidden = this.mode === "stats";
    this.searchWrapEl.hidden = this.mode === "stats";
    this.modeEl.querySelectorAll<HTMLButtonElement>("button").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.mode === this.mode);
    });
    this.filterEl.querySelectorAll<HTMLButtonElement>("button").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.filter === this.filter);
    });
  }

  private renderQuickAdd(): void {
    const targetId = this.quickTargetGroupId();
    const target = this.store.groups.find((g) => g.id === targetId);
    // 在具体分组视图里固定添加到当前分组；全部视图里允许选择目标分组
    const showSelect = this.selectedGroup === "all" && this.store.groups.length > 1;
    this.quickGroupEl.hidden = !showSelect;
    if (showSelect) {
      this.quickGroupEl.innerHTML = "";
      for (const group of this.store.groups) {
        const option = document.createElement("option");
        option.value = group.id;
        option.textContent = group.name;
        this.quickGroupEl.append(option);
      }
      this.quickGroupEl.value = targetId;
    }
    this.quickInput.placeholder = target
      ? `添加到「${target.name}」，回车创建待办…`
      : "添加待办，回车创建…";
  }

  private matchesFilter(todo: TodoItem): boolean {
    if (this.filter === "active") return !isCompleted(todo);
    if (this.filter === "completed") return isCompleted(todo);
    if (this.filter === "overdue") return this.hasOverdueInSubtree(todo);
    return true;
  }

  /** 自身或任意子孙已逾期（未完成且过了截止日期）。 */
  private hasOverdueInSubtree(todo: TodoItem): boolean {
    if (isOverdue(todo)) return true;
    return this.childrenOf(todo.id).some((child) => this.hasOverdueInSubtree(child));
  }

  /** 搜索：标题或备注包含关键词（忽略大小写）；子任务命中时保留其上级。 */
  private matchesQuery(todo: TodoItem): boolean {
    if (!this.query) return true;
    const q = this.query.toLowerCase();
    if (
      todo.title.toLowerCase().includes(q) ||
      todo.notes.toLowerCase().includes(q)
    ) {
      return true;
    }
    return this.childrenOf(todo.id).some((child) => this.matchesQuery(child));
  }

  /** 进行中在前（最近激活的靠前），已完成在后（最近完成的靠前）。 */
  private sortTodos(todos: TodoItem[]): TodoItem[] {
    return [...todos].sort((a, b) => {
      const ca = isCompleted(a);
      const cb = isCompleted(b);
      if (ca !== cb) return ca ? 1 : -1;
      if (ca) return (completedAt(b) ?? 0) - (completedAt(a) ?? 0);
      return activatedAt(b) - activatedAt(a) || createdAt(b) - createdAt(a);
    });
  }

  private renderEmpty(): HTMLElement {
    const box = document.createElement("div");
    box.className = "todo-empty";
    const title = document.createElement("div");
    title.className = "todo-empty-title";
    const text = document.createElement("div");
    text.className = "todo-empty-text";
    let icon = this.filter === "completed" ? "check" : "todo";
    if (this.query) {
      icon = "search";
      title.textContent = "没有匹配的待办";
      text.textContent = `没有找到包含“${this.query}”的待办，换个关键词，或清空搜索框查看全部。`;
    } else if (this.filter === "overdue") {
      icon = "alert";
      title.textContent = "没有逾期的待办";
      text.textContent = "当前范围内没有已过截止日期且未完成的待办，继续保持。";
    } else if (this.filter === "active") {
      title.textContent = "没有进行中的待办";
      text.textContent = "当前范围内的待办都已完成，休息一下，或在上方添加新的待办。";
    } else if (this.filter === "completed") {
      title.textContent = "还没有已完成的待办";
      text.textContent = "点击待办左侧的圆圈即可标记完成，完成后会记录完成时间。";
    } else {
      title.textContent = "还没有待办";
      text.textContent =
        "在上方输入框写下要做的事，按回车即可创建；点击“+”可以填写备注、截止日期并选择分组，选中待办后可在详情里拆解子任务。";
    }
    box.append(iconEl(icon, "ico big"), title, text);
    return box;
  }

  private renderList(): void {
    this.listEl.innerHTML = "";
    const group =
      this.selectedGroup === "all"
        ? null
        : (this.store.groups.find((g) => g.id === this.selectedGroup) ?? null);
    const frag = document.createDocumentFragment();
    const narrow = (todo: TodoItem): boolean =>
      this.matchesFilter(todo) && this.matchesQuery(todo);

    if (group) {
      const todos = this.sortTodos(this.topLevelOf(this.scopedTodos(group.id)).filter(narrow));
      if (todos.length === 0) frag.append(this.renderEmpty());
      for (const todo of todos) this.appendTodoTree(frag, todo, 0);
      this.listEl.append(frag);
      return;
    }

    // 全部待办：按分组分区展示；筛选或搜索时隐藏没有结果的分组
    const filtering = this.filter !== "all" || this.query !== "";
    let any = false;
    for (const g of this.store.groups) {
      const todos = this.sortTodos(this.topLevelOf(this.scopedTodos(g.id)).filter(narrow));
      if (todos.length === 0 && filtering) continue;
      any = true;
      const section = document.createElement("section");
      section.className = "todo-section";
      const head = document.createElement("div");
      head.className = "todo-section-head";
      head.append(iconEl("folder", "tree-icon dir"));
      const name = document.createElement("span");
      name.className = "todo-section-name";
      name.textContent = g.name;
      const count = document.createElement("span");
      count.className = "todo-section-count";
      count.textContent = `${todos.length} 项`;
      head.append(name, count);
      section.append(head);
      if (todos.length === 0) {
        const hint = document.createElement("div");
        hint.className = "todo-section-empty";
        hint.textContent = "这个分组还没有待办";
        section.append(hint);
      } else {
        for (const todo of todos) this.appendTodoTree(section, todo, 0);
      }
      frag.append(section);
    }
    if (!any) frag.append(this.renderEmpty());
    this.listEl.append(frag);
  }

  /** 先渲染待办本身，再递归渲染未折叠的子任务（支持多层拆解）。 */
  private appendTodoTree(
    container: Element | DocumentFragment,
    todo: TodoItem,
    depth: number,
  ): void {
    container.append(this.renderTodoItem(todo, depth));
    const children = this.childrenOf(todo.id);
    if (children.length === 0) return;
    // 搜索时忽略折叠状态，确保命中的子任务一定可见
    if (this.collapsed.has(todo.id) && !this.query) return;
    for (const child of this.sortChildren(children)) this.appendTodoTree(container, child, depth + 1);
  }

  private renderTodoItem(todo: TodoItem, depth = 0): HTMLElement {
    const completed = isCompleted(todo);
    const children = this.childrenOf(todo.id);
    const hasChildren = children.length > 0;
    const doneChildren = children.filter(isCompleted).length;
    const collapsed = this.collapsed.has(todo.id);
    const overdue = isOverdue(todo);
    const row = document.createElement("div");
    row.className =
      "todo-item" +
      (depth > 0 ? " subtask" : "") +
      (completed ? " completed" : "") +
      (overdue ? " overdue" : "") +
      (this.selectedTodoId === todo.id ? " selected" : "");
    row.dataset.todoId = todo.id;
    row.style.setProperty("--depth", String(depth));
    row.addEventListener("click", () => {
      if (this.selectedTodoId === todo.id) return;
      this.selectedTodoId = todo.id;
      this.render();
    });

    // 折叠 / 展开按钮（顶层任务始终占位保证勾选框对齐；子任务仅在确实有下级时显示）
    if (depth === 0 || hasChildren) {
      const expand = document.createElement("button");
      expand.className = "todo-expand" + (hasChildren ? "" : " placeholder");
      expand.title = collapsed ? "展开子任务" : "折叠子任务";
      expand.setAttribute("aria-label", expand.title);
      if (hasChildren) {
        expand.innerHTML = icons[collapsed ? "chevron-right" : "chevron-down"] ?? "";
        expand.addEventListener("click", (ev) => {
          ev.stopPropagation();
          this.toggleCollapsed(todo.id);
        });
      } else {
        expand.tabIndex = -1;
        expand.setAttribute("aria-hidden", "true");
      }
      row.append(expand);
    }

    const check = document.createElement("button");
    check.className = "todo-check";
    check.title = completed ? "重新激活" : "标记完成";
    check.setAttribute("aria-label", check.title);
    check.innerHTML = icons.check ?? "";
    check.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.toggleTodo(todo);
    });

    const body = document.createElement("div");
    body.className = "todo-body";
    const title = document.createElement("div");
    title.className = "todo-title";
    title.textContent = todo.title;
    title.title = "双击快速编辑标题";
    title.addEventListener("dblclick", (ev) => {
      ev.stopPropagation();
      void this.quickEditTitle(todo);
    });
    body.append(title);

    if (todo.notes.trim()) {
      const notes = document.createElement("div");
      notes.className = "todo-notes";
      notes.textContent = todo.notes;
      body.append(notes);
    }

    const meta = document.createElement("div");
    meta.className = "todo-meta";
    if (hasChildren) {
      const progress = document.createElement("span");
      progress.className =
        "meta-chip meta-progress" + (doneChildren === children.length ? " done" : "");
      progress.title = `子任务已完成 ${doneChildren} / 共 ${children.length}`;
      progress.append(iconEl("layers", "meta-ico"), `子任务 ${doneChildren}/${children.length}`);
      meta.append(progress);
    }
    const due = dueInfo(todo);
    if (due) {
      const dueChip = document.createElement("span");
      dueChip.className = `meta-chip meta-due ${due.state}`;
      dueChip.title = `截止时间：${fmtDueFull(todo.dueAt as number)}`;
      dueChip.append(iconEl("calendar", "meta-ico"), due.label);
      meta.append(dueChip);
    }
    const createdChip = document.createElement("span");
    createdChip.className = "meta-chip";
    createdChip.append(iconEl("clock", "meta-ico"), `创建 ${fmtShort(createdAt(todo))}`);
    meta.append(createdChip);

    const doneAt = completedAt(todo);
    if (doneAt !== null) {
      const doneChip = document.createElement("span");
      doneChip.className = "meta-chip meta-done";
      doneChip.append(iconEl("check", "meta-ico"), `完成 ${fmtShort(doneAt)}`);
      meta.append(doneChip);
    } else if (activatedAt(todo) > createdAt(todo)) {
      const activeChip = document.createElement("span");
      activeChip.className = "meta-chip meta-reopen";
      activeChip.append(
        iconEl("reactivate", "meta-ico"),
        `激活 ${fmtShort(activatedAt(todo))}`,
      );
      meta.append(activeChip);
    }
    if (todo.events.length > 1) {
      const flowChip = document.createElement("span");
      flowChip.className = "meta-chip";
      flowChip.textContent = `时间流 ${todo.events.length} 条`;
      meta.append(flowChip);
    }
    body.append(meta);

    const actions = document.createElement("div");
    actions.className = "todo-item-actions";
    const editBtn = iconButton("edit", todo.parentId ? "编辑子任务" : "编辑待办");
    editBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.editTodo(todo);
    });
    const delBtn = iconButton("trash", "删除待办", "danger");
    delBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.deleteTodo(todo);
    });
    actions.append(editBtn, delBtn);

    row.append(check, body, actions);
    return row;
  }

  // ---------- 统计 ----------

  private statsScopeTodos(): TodoItem[] {
    const scope = this.scopedTodos(this.selectedGroup === "all" ? null : this.selectedGroup);
    return this.statsIncludeSubtasks ? scope : this.topLevelOf(scope);
  }

  private statCard(
    title: string,
    value: string,
    sub: string,
    opts: { onClick?: () => void; extraClass?: string } = {},
  ): HTMLElement {
    const card: HTMLElement = document.createElement(opts.onClick ? "button" : "div");
    card.className =
      "todo-stat-card" +
      (opts.onClick ? " clickable" : "") +
      (opts.extraClass ? ` ${opts.extraClass}` : "");
    if (opts.onClick) {
      (card as HTMLButtonElement).type = "button";
      card.title = "点击在列表中查看";
      card.addEventListener("click", opts.onClick);
    }
    const t = document.createElement("div");
    t.className = "todo-stat-title";
    t.textContent = title;
    const v = document.createElement("div");
    v.className = "todo-stat-value";
    v.textContent = value;
    const s = document.createElement("div");
    s.className = "todo-stat-sub";
    s.textContent = sub;
    card.append(t, v, s);
    return card;
  }

  private renderStats(): void {
    this.statsPanelEl.innerHTML = "";
    const scope = this.statsScopeTodos();
    const counts = this.counts(scope);
    const todayKey = dayKey(Date.now());
    const overdue = scope.filter((t) => isOverdue(t)).length;

    // 顶部：统计范围 + 是否含子任务 + 时间范围切换
    const head = document.createElement("div");
    head.className = "todo-stats-head";
    const scopeEl = document.createElement("div");
    scopeEl.className = "todo-stats-scope";
    const scopeText = document.createElement("span");
    const currentGroup =
      this.selectedGroup === "all"
        ? null
        : (this.store.groups.find((g) => g.id === this.selectedGroup) ?? null);
    scopeText.textContent = `统计范围：${currentGroup ? currentGroup.name : "全部待办"} · ${
      this.statsIncludeSubtasks ? "含子任务" : "仅顶层任务"
    }`;
    scopeEl.append(iconEl("layers", "ico"), scopeText);

    const headRight = document.createElement("div");
    headRight.className = "todo-stats-head-right";

    const toggle = document.createElement("label");
    toggle.className = "todo-stats-toggle";
    toggle.title = "统计是否包含子任务；关闭时只统计顶层任务";
    const toggleBox = document.createElement("input");
    toggleBox.type = "checkbox";
    toggleBox.checked = this.statsIncludeSubtasks;
    toggleBox.addEventListener("change", () => {
      this.statsIncludeSubtasks = toggleBox.checked;
      this.persistUi();
      this.renderStats();
    });
    const toggleText = document.createElement("span");
    toggleText.textContent = "含子任务";
    toggle.append(toggleBox, toggleText);

    const rangeEl = document.createElement("div");
    rangeEl.className = "segmented";
    for (const range of [7, 14, 30] as StatsRange[]) {
      const btn = document.createElement("button");
      btn.textContent = `近 ${range} 天`;
      btn.classList.toggle("active", this.statsRange === range);
      btn.addEventListener("click", () => {
        if (this.statsRange === range) return;
        this.statsRange = range;
        this.persistUi();
        this.renderStats();
      });
      rangeEl.append(btn);
    }
    headRight.append(toggle, rangeEl);
    head.append(scopeEl, headRight);
    this.statsPanelEl.append(head);

    if (counts.total === 0) {
      const empty = document.createElement("div");
      empty.className = "todo-stats-empty";
      empty.textContent =
        "当前范围内还没有待办。创建并完成一些待办后，这里会显示按日期与完成度的统计。";
      this.statsPanelEl.append(empty);
    }

    // 概览指标
    const todayNew = scope.filter((t) => dayKey(createdAt(t)) === todayKey).length;
    let todayDone = 0;
    let completedEvents = 0;
    let reopenEvents = 0;
    let totalUseMs = 0;
    for (const todo of scope) {
      for (let i = 0; i < todo.events.length; i++) {
        const ev = todo.events[i];
        if (ev.kind === "completed") {
          completedEvents++;
          if (dayKey(ev.at) === todayKey) todayDone++;
          const prev = todo.events[i - 1];
          if (prev) totalUseMs += Math.max(0, ev.at - prev.at);
        } else if (ev.kind === "activated") {
          reopenEvents++;
        }
      }
    }
    const pct = counts.total > 0 ? Math.round((counts.completed / counts.total) * 100) : 0;

    const cards = document.createElement("div");
    cards.className = "todo-stat-cards";

    // 完成率卡片（环形进度），点击查看列表
    const rateCard = document.createElement("button");
    rateCard.type = "button";
    rateCard.className = "todo-stat-card rate clickable";
    rateCard.title = "点击在列表中查看";
    rateCard.addEventListener("click", () =>
      this.goToList({ filter: "all", selectedTodoId: null }),
    );
    const ring = document.createElement("div");
    ring.className = "todo-ring";
    ring.style.setProperty("--p", String(pct));
    const ringText = document.createElement("span");
    ringText.textContent = counts.total > 0 ? `${pct}%` : "—";
    ring.append(ringText);
    const rateInfo = document.createElement("div");
    rateInfo.className = "todo-stat-info";
    const rateTitle = document.createElement("div");
    rateTitle.className = "todo-stat-title";
    rateTitle.textContent = "完成率";
    const rateSub = document.createElement("div");
    rateSub.className = "todo-stat-sub";
    rateSub.textContent = `已完成 ${counts.completed} / ${counts.total} 条`;
    rateInfo.append(rateTitle, rateSub);
    rateCard.append(ring, rateInfo);
    cards.append(rateCard);

    cards.append(
      this.statCard(
        "进行中",
        String(counts.active),
        `已完成 ${counts.completed} · 总计 ${counts.total}`,
        { onClick: () => this.goToList({ filter: "active", selectedTodoId: null }) },
      ),
      this.statCard("今日完成", String(todayDone), `今日新增 ${todayNew} 条`, {
        onClick: () => this.goToList({ filter: "completed", selectedTodoId: null }),
      }),
      this.statCard(
        "平均完成用时",
        completedEvents > 0 ? fmtDurationCompact(totalUseMs / completedEvents) : "—",
        `基于 ${completedEvents} 次完成记录`,
      ),
      this.statCard("重新激活", `${reopenEvents} 次`, "完成后重新开启次数"),
      this.statCard(
        "已逾期",
        String(overdue),
        overdue > 0 ? "点击查看逾期任务" : "没有逾期任务",
        {
          onClick: () => this.goToList({ filter: "overdue", selectedTodoId: null }),
          extraClass: overdue > 0 ? "overdue" : "",
        },
      ),
    );
    this.statsPanelEl.append(cards);

    const recent = this.buildRecentCompleted(scope);
    if (recent) this.statsPanelEl.append(recent);

    this.statsPanelEl.append(this.buildDateChart(scope));
    this.statsPanelEl.append(this.buildGroupProgress());
  }

  /** 最近完成：当前范围内最近完成的 5 条，点击可跳到列表并打开详情。 */
  private buildRecentCompleted(scope: TodoItem[]): HTMLElement | null {
    const done = scope
      .filter(isCompleted)
      .map((todo) => ({ todo, at: completedAt(todo) ?? 0 }))
      .sort((a, b) => b.at - a.at)
      .slice(0, 5);
    if (done.length === 0) return null;

    const card = document.createElement("div");
    card.className = "todo-stat-card wide";
    const head = document.createElement("div");
    head.className = "todo-stat-head-row";
    const title = document.createElement("div");
    title.className = "todo-stat-head-title";
    title.textContent = "最近完成";
    const hint = document.createElement("div");
    hint.className = "todo-chart-summary";
    hint.textContent = "点击条目查看详情";
    head.append(title, hint);

    const list = document.createElement("div");
    list.className = "todo-recent-list";
    for (const { todo, at } of done) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "todo-recent-row";
      row.title = `打开“${todo.title}”详情`;
      const check = iconEl("check", "ico todo-recent-ico");
      const name = document.createElement("span");
      name.className = "todo-recent-name";
      name.textContent = todo.title;
      const group = this.store.groups.find((g) => g.id === todo.groupId);
      const meta = document.createElement("span");
      meta.className = "todo-recent-meta";
      meta.textContent = `${group?.name ?? "未知分组"} · 完成 ${fmtShort(at)}`;
      row.append(check, name, meta);
      row.addEventListener("click", () => this.openTodoInList(todo));
      list.append(row);
    }
    card.append(head, list);
    return card;
  }

  /** 按日期统计：最近 N 天每日的新增与完成数量（柱状图 + 悬停明细）。 */
  private buildDateChart(scope: TodoItem[]): HTMLElement {
    const card = document.createElement("div");
    card.className = "todo-stat-card wide";

    const head = document.createElement("div");
    head.className = "todo-stat-head-row";
    const title = document.createElement("div");
    title.className = "todo-stat-head-title";
    title.textContent = "按日期统计";

    const legend = document.createElement("div");
    legend.className = "todo-legend";
    const legendItem = (cls: string, text: string): HTMLElement => {
      const item = document.createElement("span");
      const dot = document.createElement("i");
      dot.className = cls;
      item.append(dot, text);
      return item;
    };
    legend.append(legendItem("legend-new", "新增"), legendItem("legend-done", "完成"));

    const summary = document.createElement("div");
    summary.className = "todo-chart-summary";

    const days: { key: string; label: string }[] = [];
    const today = new Date();
    for (let i = this.statsRange - 1; i >= 0; i--) {
      const d = new Date(today.getFullYear(), today.getMonth(), today.getDate() - i);
      days.push({
        key: dayKey(d.getTime()),
        label: `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`,
      });
    }
    const index = new Map(days.map((d, i) => [d.key, i]));
    const created = days.map(() => 0);
    const completed = days.map(() => 0);
    const activated = days.map(() => 0);
    for (const todo of scope) {
      for (const ev of todo.events) {
        const i = index.get(dayKey(ev.at));
        if (i === undefined) continue;
        if (ev.kind === "created") created[i]++;
        else if (ev.kind === "completed") completed[i]++;
        else activated[i]++;
      }
    }
    const sumNew = created.reduce((a, b) => a + b, 0);
    const sumDone = completed.reduce((a, b) => a + b, 0);
    summary.textContent = `近 ${this.statsRange} 天：新增 ${sumNew} · 完成 ${sumDone}`;
    head.append(title, legend, summary);

    const rawMax = Math.max(1, ...created, ...completed);
    // 刻度取整：4 以内逐 1 一格，超过 4 时取 4 的倍数，四等分后仍是整数
    const maxVal = rawMax <= 4 ? rawMax : Math.ceil(rawMax / 4) * 4;
    const tickValues =
      rawMax <= 4
        ? Array.from({ length: maxVal + 1 }, (_, i) => i)
        : [0, maxVal / 4, maxVal / 2, (maxVal * 3) / 4, maxVal];
    const step = this.statsRange <= 7 ? 1 : this.statsRange <= 14 ? 2 : 5;

    const chart = document.createElement("div");
    chart.className = "todo-chart";
    const tip = document.createElement("div");
    tip.className = "todo-chart-tip";
    tip.hidden = true;

    const row = document.createElement("div");
    row.className = "todo-chart-row";

    // 左侧 Y 轴刻度
    const yAxis = document.createElement("div");
    yAxis.className = "todo-chart-yaxis";
    const yInner = document.createElement("div");
    yInner.className = "todo-chart-yaxis-inner";
    for (const tick of tickValues) {
      const label = document.createElement("span");
      label.textContent = String(tick);
      label.style.bottom = `${(tick / maxVal) * 100}%`;
      yInner.append(label);
    }
    yAxis.append(yInner);

    const plot = document.createElement("div");
    plot.className = "todo-chart-plot";
    const grid = document.createElement("div");
    grid.className = "todo-chart-grid";
    for (const tick of tickValues) {
      const line = document.createElement("i");
      line.style.bottom = `${(tick / maxVal) * 100}%`;
      grid.append(line);
    }
    plot.append(grid);

    const axisWrap = document.createElement("div");
    axisWrap.className = "todo-chart-axis-wrap";
    const axisPad = document.createElement("div");
    axisPad.className = "todo-chart-axis-pad";
    const axis = document.createElement("div");
    axis.className = "todo-chart-axis";

    days.forEach((day, i) => {
      const col = document.createElement("div");
      col.className = "todo-chart-col";
      const bars = document.createElement("div");
      bars.className = "todo-chart-bars";
      const makeBar = (value: number, cls: string): HTMLElement => {
        const el = document.createElement("div");
        el.className = `todo-chart-bar ${cls}${value === 0 ? " zero" : ""}`;
        el.style.height = value === 0 ? "0%" : `${Math.max(4, (value / maxVal) * 100)}%`;
        return el;
      };
      bars.append(makeBar(created[i], "bar-new"), makeBar(completed[i], "bar-done"));
      col.append(bars);
      col.addEventListener("mouseenter", () => {
        tip.hidden = false;
        tip.innerHTML = "";
        const tipTitle = document.createElement("div");
        tipTitle.className = "todo-chart-tip-title";
        tipTitle.textContent = day.key;
        const tipRow = document.createElement("div");
        tipRow.className = "todo-chart-tip-row";
        const addTipItem = (cls: string, label: string, value: number): void => {
          const item = document.createElement("span");
          item.className = "todo-chart-tip-item";
          const dot = document.createElement("i");
          dot.className = cls;
          const txt = document.createElement("span");
          txt.textContent = `${label} ${value}`;
          item.append(dot, txt);
          tipRow.append(item);
        };
        addTipItem("legend-new", "新增", created[i]);
        addTipItem("legend-done", "完成", completed[i]);
        if (activated[i] > 0) addTipItem("legend-reopen", "重新激活", activated[i]);
        tip.append(tipTitle, tipRow);
        const chartRect = chart.getBoundingClientRect();
        const colRect = col.getBoundingClientRect();
        const half = tip.offsetWidth / 2;
        const raw = colRect.left - chartRect.left + colRect.width / 2;
        tip.style.left = `${Math.min(Math.max(raw, half), Math.max(half, chartRect.width - half))}px`;
      });
      col.addEventListener("mouseleave", () => {
        tip.hidden = true;
      });
      plot.append(col);

      const tick = document.createElement("div");
      tick.className = "todo-chart-tick";
      tick.textContent = (days.length - 1 - i) % step === 0 ? day.label : "";
      axis.append(tick);
    });

    row.append(yAxis, plot);
    axisWrap.append(axisPad, axis);
    chart.append(tip, row, axisWrap);
    card.append(head, chart);
    return card;
  }

  /** 各分组完成度：已完成 / 总数 与进度条，点击切换统计范围。 */
  private buildGroupProgress(): HTMLElement {
    const card = document.createElement("div");
    card.className = "todo-stat-card wide";
    const head = document.createElement("div");
    head.className = "todo-stat-head-row";
    const title = document.createElement("div");
    title.className = "todo-stat-head-title";
    title.textContent = "各分组完成度";
    const hint = document.createElement("div");
    hint.className = "todo-chart-summary";
    hint.textContent = "点击分组切换统计范围";
    head.append(title, hint);

    const list = document.createElement("div");
    list.className = "todo-gp-list";
    const pick = (todos: TodoItem[]): TodoItem[] =>
      this.statsIncludeSubtasks ? todos : this.topLevelOf(todos);
    const rows: { id: string; name: string; todos: TodoItem[] }[] = [
      { id: "all", name: "全部待办", todos: pick(this.store.todos) },
      ...this.store.groups.map((g) => ({
        id: g.id,
        name: g.name,
        todos: pick(this.scopedTodos(g.id)),
      })),
    ];
    for (const row of rows) {
      const c = this.counts(row.todos);
      const pct = c.total > 0 ? Math.round((c.completed / c.total) * 100) : 0;
      const el = document.createElement("div");
      el.className = "todo-gp-row" + (this.selectedGroup === row.id ? " active" : "");
      el.title = `${row.name}：已完成 ${c.completed} / 共 ${c.total}`;
      el.addEventListener("click", () => {
        if (this.selectedGroup === row.id) return;
        this.selectedGroup = row.id;
        if (row.id !== "all") this.quickGroupId = row.id;
        this.persistUi();
        this.render();
      });

      const name = document.createElement("div");
      name.className = "todo-gp-name";
      name.append(iconEl(row.id === "all" ? "layers" : "folder", "tree-icon dir"));
      const nameText = document.createElement("span");
      nameText.textContent = row.name;
      name.append(nameText);

      const track = document.createElement("div");
      track.className = "todo-gp-track";
      const fill = document.createElement("div");
      fill.className = "todo-gp-fill";
      fill.style.width = `${pct}%`;
      track.append(fill);

      const meta = document.createElement("div");
      meta.className = "todo-gp-meta";
      meta.textContent = `${c.completed} / ${c.total}`;
      const pctEl = document.createElement("div");
      pctEl.className = "todo-gp-pct";
      pctEl.textContent = c.total > 0 ? `${pct}%` : "—";

      el.append(name, track, meta, pctEl);
      list.append(el);
    }
    card.append(head, list);
    return card;
  }

  /** 详情里的子任务区：列出直接子任务（可勾选 / 点击进入详情），并提供快速添加。 */
  private renderSubtasks(todo: TodoItem): HTMLElement {
    const children = this.sortChildren(this.childrenOf(todo.id));
    const doneCount = children.filter(isCompleted).length;
    const section = document.createElement("div");
    section.className = "todo-subtasks";

    const head = document.createElement("div");
    head.className = "todo-subtasks-head";
    const title = document.createElement("span");
    title.className = "todo-subtasks-title";
    title.textContent = "子任务";
    const count = document.createElement("span");
    count.className = "todo-subtasks-count";
    count.textContent = children.length > 0 ? `${doneCount}/${children.length} 已完成` : "暂无";
    head.append(title, count);
    section.append(head);

    if (children.length > 0) {
      const list = document.createElement("div");
      list.className = "todo-subtask-list";
      for (const child of children) {
        const childDone = isCompleted(child);
        const row = document.createElement("div");
        row.className =
          "todo-subtask-row" +
          (childDone ? " completed" : "") +
          (this.selectedTodoId === child.id ? " selected" : "");
        row.addEventListener("click", () => {
          if (this.selectedTodoId === child.id) return;
          this.selectedTodoId = child.id;
          this.render();
        });

        const check = document.createElement("button");
        check.className = "todo-check small";
        check.title = childDone ? "重新激活" : "标记完成";
        check.setAttribute("aria-label", check.title);
        check.innerHTML = icons.check ?? "";
        check.addEventListener("click", (ev) => {
          ev.stopPropagation();
          void this.toggleTodo(child);
        });

        const body = document.createElement("div");
        body.className = "todo-subtask-body";
        const name = document.createElement("div");
        name.className = "todo-subtask-name";
        name.textContent = child.title;
        const meta = document.createElement("div");
        meta.className = "todo-subtask-meta";
        const doneAt = completedAt(child);
        const grand = this.childrenOf(child.id);
        let metaText = doneAt !== null ? `完成 ${fmtShort(doneAt)}` : `创建 ${fmtShort(createdAt(child))}`;
        const childDue = dueInfo(child);
        if (childDue) metaText += ` · ${childDue.label}`;
        if (grand.length > 0) {
          metaText += ` · 子任务 ${grand.filter(isCompleted).length}/${grand.length}`;
        }
        meta.textContent = metaText;
        body.append(name, meta);
        row.append(check, body);
        list.append(row);
      }
      section.append(list);
    }

    const add = document.createElement("div");
    add.className = "todo-subtask-add";
    const input = document.createElement("input");
    input.className = "todo-subtask-input";
    input.placeholder = "添加子任务，回车创建…";
    input.autocomplete = "off";
    input.spellcheck = false;
    const btn = document.createElement("button");
    btn.className = "btn primary small";
    btn.textContent = "添加";
    const submit = (): void => {
      const value = input.value.trim();
      if (!value || this.busy) return;
      void this.addSubtask(todo, value).then((ok) => {
        if (!ok) return;
        // 重新渲染后把焦点放回输入框，方便连续添加
        requestAnimationFrame(() => {
          this.detailEl.querySelector<HTMLInputElement>(".todo-subtask-input")?.focus();
        });
      });
    };
    btn.addEventListener("click", submit);
    input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.isComposing) {
        ev.preventDefault();
        submit();
      }
    });
    add.append(input, btn);
    section.append(add);

    if (isCompleted(todo)) {
      const hint = document.createElement("div");
      hint.className = "todo-subtask-hint";
      hint.textContent = "该任务已完成，添加子任务会自动重新激活它并记录激活时间。";
      section.append(hint);
    }
    return section;
  }

  private renderDetail(): void {
    const todo = this.store.todos.find((t) => t.id === this.selectedTodoId);
    if (!todo) {
      this.detailEl.hidden = true;
      this.detailEl.innerHTML = "";
      return;
    }
    this.detailEl.hidden = false;
    this.detailEl.innerHTML = "";
    const completed = isCompleted(todo);
    const doneAt = completedAt(todo);

    const parent = todo.parentId
      ? this.store.todos.find((t) => t.id === todo.parentId)
      : undefined;
    const head = document.createElement("div");
    head.className = "todo-detail-head";
    if (parent) {
      const back = document.createElement("button");
      back.className = "todo-detail-back";
      back.title = `返回上级：${parent.title}`;
      back.innerHTML = `${icons["arrow-left"] ?? ""}<span>返回上级</span>`;
      back.addEventListener("click", () => {
        this.selectedTodoId = parent.id;
        this.render();
      });
      head.append(back);
    } else {
      const label = document.createElement("span");
      label.className = "todo-detail-label";
      label.textContent = "待办详情";
      head.append(label);
    }
    const closeBtn = iconButton("x", "关闭详情");
    closeBtn.addEventListener("click", () => {
      this.selectedTodoId = null;
      this.render();
    });
    head.append(closeBtn);

    const status = document.createElement("div");
    status.className = "todo-detail-status";
    const check = document.createElement("button");
    check.className = "todo-check large" + (completed ? " completed" : "");
    check.title = completed ? "重新激活" : "标记完成";
    check.setAttribute("aria-label", check.title);
    check.innerHTML = icons.check ?? "";
    check.addEventListener("click", () => void this.toggleTodo(todo));
    const titleWrap = document.createElement("div");
    titleWrap.className = "todo-detail-title-wrap";
    const title = document.createElement("div");
    title.className = "todo-detail-title" + (completed ? " completed" : "");
    title.textContent = todo.title;
    const pill = document.createElement("span");
    pill.className = `todo-pill ${completed ? "completed" : "active"}`;
    pill.textContent = completed ? "已完成" : "进行中";
    titleWrap.append(title, pill);
    status.append(check, titleWrap);
    this.detailEl.append(head, status);

    if (todo.notes.trim()) {
      const notes = document.createElement("div");
      notes.className = "todo-detail-notes";
      notes.textContent = todo.notes;
      this.detailEl.append(notes);
    }

    const actions = document.createElement("div");
    actions.className = "todo-detail-actions";
    const toggleBtn = document.createElement("button");
    toggleBtn.className = completed ? "btn" : "btn primary";
    toggleBtn.innerHTML = `${icons[completed ? "reactivate" : "check"] ?? ""}<span>${completed ? "重新激活" : "标记完成"}</span>`;
    toggleBtn.addEventListener("click", () => void this.toggleTodo(todo));
    const editBtn = document.createElement("button");
    editBtn.className = "btn";
    editBtn.innerHTML = `${icons.edit ?? ""}<span>编辑</span>`;
    editBtn.addEventListener("click", () => void this.editTodo(todo));
    const delBtn = document.createElement("button");
    delBtn.className = "btn danger";
    delBtn.innerHTML = `${icons.trash ?? ""}<span>删除</span>`;
    delBtn.addEventListener("click", () => void this.deleteTodo(todo));
    actions.append(toggleBtn, editBtn, delBtn);
    this.detailEl.append(actions);
    this.detailEl.append(this.renderSubtasks(todo));

    // 基本信息
    const facts = document.createElement("dl");
    facts.className = "todo-facts";
    const addFact = (name: string, value: string, mono = false): void => {
      const dt = document.createElement("dt");
      dt.textContent = name;
      const dd = document.createElement("dd");
      dd.textContent = value;
      if (mono) dd.classList.add("mono");
      facts.append(dt, dd);
    };
    const group = this.store.groups.find((g) => g.id === todo.groupId);
    if (parent) addFact("上级任务", parent.title);
    addFact("所属分组", group?.name ?? "未知分组");
    addFact("创建时间", fmtFull(createdAt(todo)), true);
    addFact("激活时间", fmtFull(activatedAt(todo)), true);
    addFact(
      "截止时间",
      todo.dueAt != null
        ? `${fmtDueFull(todo.dueAt)}${isOverdue(todo) ? "（已逾期）" : ""}`
        : "—",
      todo.dueAt != null,
    );
    addFact("完成时间", doneAt !== null ? fmtFull(doneAt) : "—", doneAt !== null);
    addFact("完成次数", `${completionCount(todo)} 次`);
    addFact("重新激活", `${reopenCount(todo)} 次`);
    this.detailEl.append(facts);

    // 完整时间流
    const tlHead = document.createElement("div");
    tlHead.className = "todo-timeline-head";
    const tlTitle = document.createElement("span");
    tlTitle.textContent = "时间流";
    const tlCount = document.createElement("span");
    tlCount.className = "todo-timeline-count";
    tlCount.textContent = `${todo.events.length} 条记录`;
    tlHead.append(tlTitle, tlCount);

    const timeline = document.createElement("div");
    timeline.className = "todo-timeline";
    // 最新记录排在最上面；每条记录的耗时仍相对它的上一条（更早的）事件计算
    const entries = todo.events.map((event, index) => ({
      event,
      prev: index > 0 ? todo.events[index - 1] : null,
    }));
    entries.reverse().forEach(({ event, prev }) => {
      const item = document.createElement("div");
      item.className = `todo-tl-item ${event.kind}`;
      const rail = document.createElement("div");
      rail.className = "todo-tl-rail";
      const dot = document.createElement("span");
      dot.className = "todo-tl-dot";
      rail.append(dot);

      const content = document.createElement("div");
      content.className = "todo-tl-content";
      const kind = document.createElement("div");
      kind.className = "todo-tl-kind";
      kind.textContent = eventLabel(event.kind);
      const time = document.createElement("div");
      time.className = "todo-tl-time";
      time.textContent = fmtFull(event.at);
      content.append(kind, time);

      if (prev) {
        const delta = document.createElement("div");
        delta.className = "todo-tl-delta";
        const gap = fmtDuration(event.at - prev.at);
        delta.textContent = event.kind === "completed" ? `本次用时 ${gap}` : `搁置 ${gap}`;
        content.append(delta);
      }
      item.append(rail, content);
      timeline.append(item);
    });
    this.detailEl.append(tlHead, timeline);
  }
}
