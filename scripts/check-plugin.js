#!/usr/bin/env node
// WorkrPi 插件包本地校验器。
//
// 为什么需要它：宿主的拒绝发生在 TAR 导入的预览阶段，错误只显示在 GUI 上，
// 一次只报一条。把已知的拒绝规则前置到本地，就能一次跑完全部检查。
//
// 规则来源（全部实测确认，均有宿主原文错误串对应）：
//   - plugin.json 字段白名单（unknown field 报错列出 11 个字段）
//   - contributions[].icon 枚举只含 clock
//   - 单组件入口 ≤ 64 KiB
//   - TAR 必须是未压缩 POSIX ustar，≤ 32 MiB，不允许空目录
//   - 每个载荷文件必须属于某个资源或组件面板（孤儿文件会被拒）
'use strict';

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

// 同 pack-plugin.js：Git Bash 的 tar 是 GNU ar，必须用系统 tar.exe。
const TAR = process.platform === 'win32' ? 'C:/Windows/System32/tar.exe' : 'tar';

const ROOT = process.argv[2] || path.join(__dirname, 'desktop-plugin');

/**
 * 源码清单可含的展示字段。规范：它们用于官网文案，**打包时必须移除**。
 * 宿主安装器只接受下列 PLUGIN_FIELDS，多一个就报 unknown field。
 */
const SOURCE_ONLY_FIELDS = new Set([
  'nameEn', 'description', 'descriptionZh', 'descriptionEn', 'screenshotCapture',
]);

/** plugin.json 允许的顶层字段（宿主 unknown field 报错原文给出）。 */
const PLUGIN_FIELDS = new Set([
  'schemaVersion', 'id', 'version', 'name', 'engines',
  'resources', 'dependencies', 'contributions', 'slots',
  'onboarding', 'navigationIcons',
]);

/** 规范：id 单段或以点分隔，每段小写字母开头，末字符为字母或数字，总长 ≤64。 */
function isValidPluginId(id) {
  if (typeof id !== 'string' || id.length === 0 || id.length > 64) return false;
  return id.split('.').every((seg) => /^[a-z]([a-z0-9-]*[a-z0-9])?$/.test(seg));
}

/** contribution.icon 唯一允许值（宿主 unknown variant 报错原文给出）。 */
const ALLOWED_ICONS = new Set(['clock']);

/** 已知槽位（宿主 UiAction 枚举原文）。 */
const SLOTS = new Set([
  'home.cards', 'sidebar.entries', 'sidebar.rail.actions', 'sidebar.footer.actions',
  'conversation.message.actions', 'conversation.turn.after', 'conversation.tool.result',
  'inspector.tabs', 'composer.actions', 'composer.footer.items',
  'settings.menu.items', 'settings.sections', 'nested.components',
  'session.row.menu', 'session.title.view', 'inspector.menu',
  'composer.controls', 'markdown.code.block', 'markdown.code.after',
]);

const MAX_ENTRY_BYTES = 64 * 1024;
const MAX_TAR_BYTES = 32 * 1024 * 1024;
/** 规范：v2 最多 32 个 contribution，resources 最多 16 项。 */
const MAX_CONTRIBUTIONS = 32;
const MAX_RESOURCES = 16;
/** 规范：TAR 最多 512 条记录，清单上限 64 KiB。 */
const MAX_TAR_RECORDS = 512;
const MAX_MANIFEST_BYTES = 64 * 1024;

const errors = [];
const warnings = [];
const ok = [];
const fail = (msg) => errors.push(msg);
const warn = (msg) => warnings.push(msg);
const pass = (msg) => ok.push(msg);

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch (err) {
    fail(`${path.relative(ROOT, file)} 不是合法 JSON：${err.message}`);
    return null;
  }
}

// --- 1. plugin.json -------------------------------------------------------
const pluginPath = path.join(ROOT, 'plugin.json');
if (!fs.existsSync(pluginPath)) {
  fail('缺少 plugin.json');
}
const plugin = fs.existsSync(pluginPath) ? readJson(pluginPath) : null;

if (plugin) {
  for (const key of Object.keys(plugin)) {
    if (SOURCE_ONLY_FIELDS.has(key)) {
      fail(`plugin.json 含仅限源码清单的字段 \`${key}\`（打包时必须移除，否则宿主报 unknown field）`);
    } else if (!PLUGIN_FIELDS.has(key)) {
      fail(`plugin.json 含未允许字段 \`${key}\`（宿主会报 unknown field）`);
    }
  }
  for (const required of ['schemaVersion', 'id', 'version', 'name']) {
    if (plugin[required] === undefined) fail(`plugin.json 缺少必填字段 \`${required}\``);
  }
  if (plugin.schemaVersion !== 2) fail(`plugin.json schemaVersion 应为 2，实际 ${plugin.schemaVersion}`);
  if (!isValidPluginId(plugin.id)) {
    fail(`plugin.json id 不符合规范（小写字母开头、点分、总长≤64）：${JSON.stringify(plugin.id)}`);
  }
  if (typeof plugin.version !== 'string' || !/^\d+\.\d+\.\d+$/.test(plugin.version || '')) {
    fail(`plugin.json version 必须是 x.y.z：${JSON.stringify(plugin.version)}`);
  }
  if (!Array.isArray(plugin.contributions) || plugin.contributions.length === 0) {
    fail('plugin.json contributions 必须是非空数组');
  } else if (plugin.contributions.length > MAX_CONTRIBUTIONS) {
    fail(`contributions 超过上限 ${MAX_CONTRIBUTIONS}：${plugin.contributions.length}`);
  } else {
    const seenIds = new Set();
    for (const [i, c] of plugin.contributions.entries()) {
      const where = `contributions[${i}]`;
      if (!c || typeof c !== 'object') { fail(`${where} 不是对象`); continue; }
      if (c.type !== 'ui' && c.type !== 'promptTemplate' && c.type !== 'settingsPanel') {
        warn(`${where}.type = ${JSON.stringify(c.type)}（已知值：ui / promptTemplate / settingsPanel）`);
      }
      if (typeof c.id !== 'string' || c.id === '') fail(`${where}.id 缺失`);
      else if (seenIds.has(c.id)) fail(`${where}.id 重复：${c.id}`);
      else seenIds.add(c.id);
      if (c.slot !== undefined && !SLOTS.has(c.slot)) fail(`${where}.slot 未知：${JSON.stringify(c.slot)}`);
      if (c.icon !== undefined && !ALLOWED_ICONS.has(c.icon)) {
        fail(`${where}.icon = ${JSON.stringify(c.icon)}，宿主只接受 ${[...ALLOWED_ICONS].map((x) => '`' + x + '`').join('/')}`);
      }
      if (c.action && c.action.type === 'openPanel' && typeof c.action.target !== 'string') {
        fail(`${where}.action.target 必须是字符串`);
      }
    }
  if (Array.isArray(plugin.resources) && plugin.resources.length > MAX_RESOURCES) {
    fail(`resources 超过上限 ${MAX_RESOURCES}：${plugin.resources.length}`);
  }
  // 内嵌资源的版本必须与插件版本一致。宿主的全局注册表用
  // name + version + 内容摘要做身份判定：DLL 内容变了而 version 没变时
  // 安装会报 HTTP 409（missing, modified, or has different provenance）。
  for (const r of plugin.resources ?? []) {
    if (typeof r?.version === 'string' && r.version !== plugin.version) {
      fail(
        `resources[${r.name ?? r.kind}].version (${r.version}) 必须等于 ` +
          `plugin.version (${plugin.version})`,
      );
    }
  }
  // 规范：至少声明一项资源、界面贡献或 v2 原生依赖。
  const hasUi = (plugin.contributions ?? []).some((c) => c && c.type === 'ui');
  const hasResource = Array.isArray(plugin.resources) && plugin.resources.length > 0;
  const hasDeps = Array.isArray(plugin.dependencies) && plugin.dependencies.length > 0;
  if (!hasUi && !hasResource && !hasDeps) {
    fail('清单必须至少声明一项资源、界面贡献或原生资源依赖');
  }
  pass(`plugin.json：${plugin.contributions.length} 个 contribution，字段全部合法`);
  }
}

// --- 2. panels/component.json --------------------------------------------
const componentPath = path.join(ROOT, 'panels', 'component.json');
let component = null;
if (fs.existsSync(componentPath)) {
  component = readJson(componentPath);
}
if (component) {
  if (component.schemaVersion !== 1) fail(`component.json schemaVersion 应为 1`);
  if (plugin && component.id !== plugin.id) fail(`component.json id (${component.id}) 与 plugin.json id (${plugin.id}) 不一致`);
  if (plugin && component.version !== plugin.version) fail(`component.json version 与 plugin.json 不一致`);

  const panels = Array.isArray(component.panels) ? component.panels : [];
  if (panels.length < 1 || panels.length > 16) fail(`component.json panels 数量应为 1–16，实际 ${panels.length}`);

  const contributionIds = new Set((plugin?.contributions ?? []).map((c) => c.id));
  for (const [i, p] of panels.entries()) {
    const where = `panels[${i}]`;
    if (typeof p.id !== 'string' || p.id === '') fail(`${where}.id 缺失`);
    if (p.slot && p.slot !== 'inspector.tabs') {
      fail(`${where}.slot = ${JSON.stringify(p.slot)}；组件面板必须挂在 inspector.tabs`);
    }
    if (p.protocol !== 1) fail(`${where}.protocol 应为 1`);
    if (!contributionIds.has(p.id)) {
      fail(`${where}.id (${p.id}) 没有对应的 inspector.tabs contribution（宿主会拒）`);
    }
    if (typeof p.entry !== 'string') {
      fail(`${where}.entry 缺失`);
    } else {
      const entryPath = path.join(ROOT, 'panels', p.entry);
      if (!fs.existsSync(entryPath)) {
        fail(`${where}.entry 指向不存在的文件：panels/${p.entry}`);
      } else {
        const size = fs.statSync(entryPath).size;
        if (size > MAX_ENTRY_BYTES) {
          fail(`${where}.entry 超过 64 KiB：${size} 字节`);
        } else {
          pass(`面板入口 ${p.entry}：${size} 字节（上限 65536）`);
        }
      }
    }
  }

  for (const [name, action] of Object.entries(component.actions ?? {})) {
    const capability = action?.capability;
    if (typeof capability !== 'string' || !capability.startsWith('desktop.')) {
      fail(`actions.${name}.capability 必须是 desktop.* 形式：${JSON.stringify(capability)}`);
    }
    // 宿主对项目级（scope=project）面板的强制要求：能力必须显式标记
    // localOnly，否则安装时报 `Project capabilities require localOnly`。
    if (action?.localOnly !== true) {
      fail(
        `actions.${name}.localOnly 必须为 true（项目级面板的要求）：` +
          JSON.stringify(action?.localOnly),
      );
    }
  }
  pass(`component.json：${panels.length} 个面板，${Object.keys(component.actions ?? {}).length} 个能力`);
}

// --- 3. 载荷归属（孤儿文件检查） -----------------------------------------
const owned = new Set(['plugin.json', 'panels/component.json']);
for (const p of component?.panels ?? []) {
  if (typeof p.entry === 'string') owned.add(path.posix.join('panels', p.entry));
}
// 资源目录里声明的文件也算被拥有。
for (const r of plugin?.resources ?? []) {
  // 旧写法：直接给 path。
  if (typeof r?.path === 'string') owned.add(r.path.replace(/^\.?\//, ''));
  // 新写法：source.type=bundled 用 path，prebuilt 用 targets 的每个值。
  const source = r?.source;
  if (source && typeof source === 'object') {
    if (typeof source.path === 'string') owned.add(source.path.replace(/^\.?\//, ''));
    for (const rel of Object.values(source.targets ?? {})) {
      if (typeof rel === 'string') owned.add(rel.replace(/^\.?\//, ''));
    }
  }
}

const payload = [];
(function walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    const rel = path.relative(ROOT, full).split(path.sep).join('/');
    if (entry.isDirectory()) walk(full);
    else payload.push(rel);
  }
})(ROOT);

for (const file of payload) {
  if (!owned.has(file)) {
    fail(`孤儿载荷：${file}（不属于任何资源或组件面板，宿主会报 "Every payload file must belong to exactly one resource or component panel"）`);
  }
}
if (payload.length === owned.size) {
  pass(`载荷归属：${payload.length} 个文件全部有归属`);
}

// --- 4. panel 引用的外部资源必须存在 --------------------------------------
for (const p of component?.panels ?? []) {
  if (typeof p.entry !== 'string') continue;
  const entryPath = path.join(ROOT, 'panels', p.entry);
  if (!fs.existsSync(entryPath)) continue;
  const html = fs.readFileSync(entryPath, 'utf8');
  for (const m of html.matchAll(/fetch\(\s*['"]([^'"]+)['"]/g)) {
    const url = m[1];
    if (/^https?:/.test(url)) { warn(`${p.entry} 引用远程地址 ${url}（离线环境会失败）`); continue; }
    const resolved = path.resolve(path.dirname(entryPath), url);
    if (!fs.existsSync(resolved)) {
      fail(`${p.entry} fetch 了不存在的相对路径 ${url}（改用内联数据）`);
    }
  }
  if (/https?:\/\/[^\s'"]+\.(js|css|woff2?)/.test(html)) {
    warn(`${p.entry} 引用了外部 CDN 资源，离线环境会失败`);
  }
}

// --- 5. TAR 校验 ---------------------------------------------------------
const tarPath = process.argv[3];
if (tarPath && fs.existsSync(tarPath)) {
  const size = fs.statSync(tarPath).size;
  if (size > MAX_TAR_BYTES) fail(`TAR 超过 32 MiB：${size} 字节`);
  else pass(`TAR 大小：${size} 字节`);

  let listing = '';
  try {
    // Windows 版 tar 会把 `D:` 当远程主机名，且对反斜杠路径的 basename 处理
    // 不可靠。统一做法：先 chdir 到 TAR 所在目录，再用纯文件名调用。
    const absolute = path.resolve(tarPath);
    const tarDir = path.dirname(absolute);
    const tarName = path.basename(absolute);
    listing = execFileSync(TAR, ['-tvf', tarName], { encoding: 'utf8', cwd: tarDir });
  } catch (err) {
    fail(`无法读取 TAR：${err.message}`);
  }
  const lines = listing.split('\n').filter((l) => l.trim());
  const dirEntries = lines.filter((l) => l.startsWith('d'));
  if (dirEntries.length > 0) {
    fail(`TAR 含 ${dirEntries.length} 个目录条目（宿主报 "Empty tar directories are unsupported"，用 --no-recursion 只打文件）`);
  } else {
    pass(`TAR 无目录条目（纯文件）`);
  }
  // 行尾可能是 CRLF，且中文 locale 下日期包含多字节字符；只做经济判断：
  // 行里含有纯文件名 `plugin.json` 且前面不是路径分隔符。
  const hasRootPlugin = lines.some((l) => {
    const text = l.replace(/\r/g, '').trimEnd();
    return /(^|\s)plugin\.json$/.test(text);
  });
  if (!hasRootPlugin) fail('TAR 根目录缺少 plugin.json');
  else pass('TAR 根目录含 plugin.json');

  // 头部必须是 ustar。
  const head = Buffer.alloc(512);
  const fd = fs.openSync(tarPath, 'r');
  fs.readSync(fd, head, 0, 512, 0);
  fs.closeSync(fd);
  const magic = head.slice(257, 262).toString('ascii');
  if (!magic.startsWith('ustar')) fail(`TAR 头部不是 POSIX ustar（实际 "${magic}"）`);
  else pass('TAR 头部为 POSIX ustar');
}

// --- 6. 输出 -------------------------------------------------------------
if (warnings.length) {
  console.log('\n⚠ 警告');
  for (const w of warnings) console.log('  -', w);
}
if (errors.length) {
  console.log('\n✘ 错误（宿主会拒绝安装）');
  for (const e of errors) console.log('  -', e);
  console.log(`\n共 ${errors.length} 个错误，${warnings.length} 个警告。`);
  process.exit(1);
}
console.log('\n✔ 全部检查通过');
for (const p of ok) console.log('  -', p);
console.log(`\n共 ${ok.length} 项通过，${warnings.length} 个警告。`);
