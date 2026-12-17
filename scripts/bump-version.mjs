#!/usr/bin/env node
// 统一升级 DevPad 版本号。
//
// 版本号的唯一事实来源是根目录 Cargo.toml 的 [workspace.package].version：
// - apps/desktop/src-tauri/Cargo.toml 通过 version.workspace = true 继承；
// - tauri.conf.json 不再写 version，Tauri 会回退使用 Cargo.toml 的版本；
// - apps/desktop/package.json（及 package-lock.json）与 Cargo.lock 由本脚本同步。
//
// 用法：
//   node scripts/bump-version.mjs patch      # 0.1.0 -> 0.1.1
//   node scripts/bump-version.mjs minor      # 0.1.0 -> 0.2.0
//   node scripts/bump-version.mjs major      # 0.1.0 -> 1.0.0
//   node scripts/bump-version.mjs 0.2.0-rc.1 # 指定版本
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SEMVER = /^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$/;

function fail(message) {
  console.error(`错误：${message}`);
  process.exit(1);
}

function parse(version) {
  const match = SEMVER.exec(version);
  if (!match) fail(`版本号不是合法的 semver：${version}`);
  return { major: Number(match[1]), minor: Number(match[2]), patch: Number(match[3]) };
}

function nextVersion(current, arg) {
  if (arg === "patch") {
    const v = parse(current);
    return `${v.major}.${v.minor}.${v.patch + 1}`;
  }
  if (arg === "minor") {
    const v = parse(current);
    return `${v.major}.${v.minor + 1}.0`;
  }
  if (arg === "major") {
    const v = parse(current);
    return `${v.major + 1}.0.0`;
  }
  if (!SEMVER.test(arg ?? "")) {
    fail("用法：node scripts/bump-version.mjs <patch|minor|major|x.y.z>");
  }
  return arg;
}

function readText(relative) {
  return readFileSync(join(root, relative), "utf8");
}

function writeText(relative, text) {
  writeFileSync(join(root, relative), text);
}

function readJson(relative) {
  return JSON.parse(readText(relative));
}

function writeJson(relative, value) {
  writeText(relative, `${JSON.stringify(value, null, 2)}\n`);
}

// 1. 根 Cargo.toml 的 [workspace.package].version
const cargoTomlPath = "Cargo.toml";
const cargoToml = readText(cargoTomlPath);
const sectionMatch = /\[workspace\.package\]([\s\S]*?)(?=\n\[|$)/.exec(cargoToml);
if (!sectionMatch) fail("Cargo.toml 中找不到 [workspace.package]");
const versionMatch = /^(\s*version\s*=\s*")([^"]+)(")/m.exec(sectionMatch[1]);
if (!versionMatch) fail("Cargo.toml 的 [workspace.package] 中找不到 version");
const current = versionMatch[2];
const next = nextVersion(current, process.argv[2]);
if (next === current) fail(`版本号已经是 ${current}`);

const updatedSection = sectionMatch[1].replace(
  versionMatch[0],
  `${versionMatch[1]}${next}${versionMatch[3]}`,
);
writeText(
  cargoTomlPath,
  cargoToml.replace(sectionMatch[0], sectionMatch[0].replace(sectionMatch[1], updatedSection)),
);

// 2. 前端 package.json 与 package-lock.json
const pkgPath = "apps/desktop/package.json";
const pkg = readJson(pkgPath);
pkg.version = next;
writeJson(pkgPath, pkg);

const lockPath = "apps/desktop/package-lock.json";
const pkgLock = readJson(lockPath);
pkgLock.version = next;
if (pkgLock.packages?.[""]) pkgLock.packages[""].version = next;
writeJson(lockPath, pkgLock);

// 3. Cargo.lock 中 workspace 成员（devpad-app / devpad-core）的版本
const cargoLockPath = "Cargo.lock";
const cargoLock = readText(cargoLockPath);
const updatedLock = cargoLock.replace(
  /(name = "devpad-(?:app|core)"\nversion = ")[^"]+(")/g,
  `$1${next}$2`,
);
if (updatedLock === cargoLock) {
  console.warn("警告：Cargo.lock 中没有找到 devpad-app / devpad-core 条目，请运行 cargo check 更新");
} else {
  writeText(cargoLockPath, updatedLock);
}

// 4. 提醒：tauri.conf.json 不应再单独写 version
const tauriConf = readJson("apps/desktop/src-tauri/tauri.conf.json");
if (tauriConf.version !== undefined) {
  console.warn(
    "警告：apps/desktop/src-tauri/tauri.conf.json 里仍有 version 字段，会覆盖 Cargo.toml 的版本，建议删除",
  );
}

console.log(`版本号已更新：${current} -> ${next}`);
console.log("");
console.log("接下来可以：");
console.log(`  git add -A && git commit -m "chore(release): v${next}"`);
console.log(`  git tag v${next}`);
console.log("  git push && git push --tags");
console.log("推送标签后 GitHub Actions 会自动构建各平台安装包并创建 Release 草稿。");
