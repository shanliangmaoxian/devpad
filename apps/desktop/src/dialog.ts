/** 应用内对话框：替代浏览器 prompt / confirm，样式与整体界面一致。 */

interface TextDialogOptions {
  title: string;
  label?: string;
  value?: string;
  placeholder?: string;
  confirmText?: string;
}

interface ConfirmDialogOptions {
  title: string;
  message: string;
  confirmText?: string;
  danger?: boolean;
}

function createOverlay(card: HTMLElement): { overlay: HTMLDivElement; close: () => void } {
  const overlay = document.createElement("div");
  overlay.className = "dialog-overlay";
  overlay.append(card);
  document.body.append(overlay);
  requestAnimationFrame(() => overlay.classList.add("visible"));
  return {
    overlay,
    close: () => {
      overlay.remove();
    },
  };
}

/** 弹出单行文本输入框，返回输入内容；取消或 Esc 返回 null。 */
export function askText(options: TextDialogOptions): Promise<string | null> {
  return new Promise((resolve) => {
    const card = document.createElement("div");
    card.className = "dialog-card";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");

    const title = document.createElement("div");
    title.className = "dialog-title";
    title.textContent = options.title;

    const body = document.createElement("div");
    body.className = "dialog-body";
    const label = document.createElement("label");
    label.className = "dialog-label";
    label.textContent = options.label ?? "";
    const input = document.createElement("input");
    input.className = "dialog-input";
    input.type = "text";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.value = options.value ?? "";
    input.placeholder = options.placeholder ?? "";
    body.append(label, input);

    const actions = document.createElement("div");
    actions.className = "dialog-actions";
    const cancel = document.createElement("button");
    cancel.className = "btn ghost";
    cancel.textContent = "取消";
    const confirm = document.createElement("button");
    confirm.className = "btn primary";
    confirm.textContent = options.confirmText ?? "确定";
    actions.append(cancel, confirm);
    card.append(title, body, actions);

    const { overlay, close } = createOverlay(card);
    const finish = (value: string | null): void => {
      document.removeEventListener("keydown", onKey, true);
      close();
      resolve(value);
    };
    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        finish(null);
      } else if (ev.key === "Enter") {
        ev.preventDefault();
        finish(input.value);
      }
    };
    document.addEventListener("keydown", onKey, true);
    cancel.addEventListener("click", () => finish(null));
    confirm.addEventListener("click", () => finish(input.value));
    overlay.addEventListener("mousedown", (ev) => {
      if (ev.target === overlay) finish(null);
    });

    input.focus();
    // 默认选中文件名主干，方便直接改扩展名前的部分
    const value = input.value;
    const dot = value.lastIndexOf(".");
    if (dot > 0) input.setSelectionRange(0, dot);
    else input.select();
  });
}

/** 弹出确认框，确认返回 true，取消返回 false。 */
export function confirmAction(options: ConfirmDialogOptions): Promise<boolean> {
  return new Promise((resolve) => {
    const card = document.createElement("div");
    card.className = "dialog-card compact";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");

    const title = document.createElement("div");
    title.className = "dialog-title";
    title.textContent = options.title;

    const message = document.createElement("div");
    message.className = "dialog-message";
    message.textContent = options.message;

    const actions = document.createElement("div");
    actions.className = "dialog-actions";
    const cancel = document.createElement("button");
    cancel.className = "btn ghost";
    cancel.textContent = "取消";
    const confirm = document.createElement("button");
    confirm.className = options.danger ? "btn danger" : "btn primary";
    confirm.textContent = options.confirmText ?? "确定";
    actions.append(cancel, confirm);
    card.append(title, message, actions);

    const { overlay, close } = createOverlay(card);
    const finish = (value: boolean): void => {
      document.removeEventListener("keydown", onKey, true);
      close();
      resolve(value);
    };
    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        finish(false);
      } else if (ev.key === "Enter") {
        ev.preventDefault();
        finish(true);
      }
    };
    document.addEventListener("keydown", onKey, true);
    cancel.addEventListener("click", () => finish(false));
    confirm.addEventListener("click", () => finish(true));
    overlay.addEventListener("mousedown", (ev) => {
      if (ev.target === overlay) finish(false);
    });

    requestAnimationFrame(() => (options.danger ? cancel : confirm).focus());
  });
}

export interface FormField {
  name: string;
  label: string;
  type?: "text" | "select" | "password" | "checkbox" | "textarea" | "date";
  value?: string;
  placeholder?: string;
  hint?: string;
  required?: boolean;
  options?: { label: string; value: string }[];
}

export interface FormDialogOptions {
  title: string;
  fields: FormField[];
  confirmText?: string;
}

/** 弹出多字段表单（文本 / 下拉），返回字段名到值的映射；取消或 Esc 返回 null。 */
export function askForm(options: FormDialogOptions): Promise<Record<string, string> | null> {
  return new Promise((resolve) => {
    const card = document.createElement("div");
    card.className = "dialog-card form-card";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");

    const title = document.createElement("div");
    title.className = "dialog-title";
    title.textContent = options.title;

    const body = document.createElement("div");
    body.className = "dialog-form";

    const controls: {
      field: FormField;
      control: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;
    }[] = [];

    for (const field of options.fields) {
      const row = document.createElement("div");
      row.className = "dialog-field";

      if (field.type === "checkbox") {
        row.classList.add("checkbox-field");
        const wrap = document.createElement("label");
        wrap.className = "dialog-check";
        const box = document.createElement("input");
        box.type = "checkbox";
        box.checked = field.value === "true";
        const text = document.createElement("span");
        text.textContent = field.label;
        wrap.append(box, text);
        row.append(wrap);
        body.append(row);
        controls.push({ field, control: box });
        continue;
      }

      const label = document.createElement("label");
      label.className = "dialog-label";
      label.textContent = field.label;
      if (field.required) {
        const star = document.createElement("span");
        star.className = "dialog-required";
        star.textContent = " *";
        label.append(star);
      }
      row.append(label);

      let control: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;
      if (field.type === "select") {
        const select = document.createElement("select");
        select.className = "dialog-input dialog-select";
        for (const opt of field.options ?? []) {
          const o = document.createElement("option");
          o.value = opt.value;
          o.textContent = opt.label;
          select.append(o);
        }
        if (field.value) select.value = field.value;
        control = select;
      } else if (field.type === "textarea") {
        const area = document.createElement("textarea");
        area.className = "dialog-input dialog-textarea";
        area.rows = 4;
        area.spellcheck = false;
        area.value = field.value ?? "";
        area.placeholder = field.placeholder ?? "";
        control = area;
      } else {
        const input = document.createElement("input");
        input.className = "dialog-input";
        input.type = field.type === "password" ? "password" : field.type === "date" ? "date" : "text";
        input.autocomplete = field.type === "password" ? "new-password" : "off";
        input.spellcheck = false;
        input.value = field.value ?? "";
        input.placeholder = field.placeholder ?? "";
        control = input;
      }
      control.addEventListener("input", () => control.classList.remove("invalid"));
      row.append(control);
      if (field.hint) {
        const hint = document.createElement("div");
        hint.className = "dialog-hint";
        hint.textContent = field.hint;
        row.append(hint);
      }
      body.append(row);
      controls.push({ field, control });
    }

    const actions = document.createElement("div");
    actions.className = "dialog-actions";
    const cancel = document.createElement("button");
    cancel.className = "btn ghost";
    cancel.textContent = "取消";
    const confirm = document.createElement("button");
    confirm.className = "btn primary";
    confirm.textContent = options.confirmText ?? "保存";
    actions.append(cancel, confirm);
    card.append(title, body, actions);

    const { overlay, close } = createOverlay(card);
    const finish = (value: Record<string, string> | null): void => {
      document.removeEventListener("keydown", onKey, true);
      close();
      resolve(value);
    };
    const submit = (): void => {
      const values: Record<string, string> = {};
      for (const { field, control } of controls) {
        if (control instanceof HTMLInputElement && control.type === "checkbox") {
          values[field.name] = control.checked ? "true" : "false";
          continue;
        }
        const raw = control.value;
        if (field.required && !raw.trim()) {
          control.classList.add("invalid");
          control.focus();
          return;
        }
        values[field.name] = raw;
      }
      finish(values);
    };
    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        finish(null);
      } else if (ev.key === "Enter") {
        // 多行文本框里回车用于换行，⌘/Ctrl + 回车才提交
        if (ev.target instanceof HTMLTextAreaElement && !ev.metaKey && !ev.ctrlKey) return;
        ev.preventDefault();
        submit();
      }
    };
    document.addEventListener("keydown", onKey, true);
    cancel.addEventListener("click", () => finish(null));
    confirm.addEventListener("click", submit);
    overlay.addEventListener("mousedown", (ev) => {
      if (ev.target === overlay) finish(null);
    });

    const first = controls[0]?.control;
    if (first) {
      first.focus();
      if (first instanceof HTMLInputElement && first.value) first.select();
    }
  });
}
