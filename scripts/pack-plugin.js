#!/usr/bin/env node
// 一键打包 WorkrPi 插件：校验 → 生成 TAR → 输出安装指引。
//
// 用法：
//   node scripts/pack-plugin.js           打包并校验
//   node scripts/pack-plugin.js --watch   监听文件变化，自动重打包
//
// 为什么需要它：宿主的拒绝只显示在 GUI 上、一次一条。本地先把已知规则全跑一遍，
// 避免「装一次、报一错、改一处」的循环。

'use strict';

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const crypto = require('crypto');

// 显式指向 Windows 自带 tar：Git Bash 的 /usr/bin/tar 实际是 GNU ar，
// 会把 --format=ustar 当成 ar 选项并失败。
const TAR = process.platform === 'win32' ? 'C:/Windows/System32/tar.exe' : 'tar';

const ROOT = path.resolve(__dirname, '..');
const PLUGIN_DIR = path.join(ROOT, 'desktop-plugin');
const DIST = path.join(ROOT, 'dist');
const STAGE = path.join(process.env.USERPROFILE || ROOT, '.rpi', 'plugin-build');
/** 记录上一次打包的摘要与版本，用于判断是否需要升版本。 */
const VERSION_LEDGER = path.join(DIST, '.last-build.json');

const WATCH = process.argv.includes('--watch');

/** 打包器只收录「被声明过的」文件：plugin.json + 面板入口 + 原生资源。 */
function collectEntries() {
  const manifest = readJson(path.join(PLUGIN_DIR, 'plugin.json'));
  const files = ['plugin.json'];
  const component = path.join(PLUGIN_DIR, 'panels', 'component.json');
  if (fs.existsSync(component)) {
    files.push('panels/component.json');
    const spec = readJson(component);
    for (const panel of spec.panels || []) {
      if (typeof panel.entry === 'string') {
        files.push(path.posix.join('panels', panel.entry));
      }
    }
  }

  // 原生资源：清单里 resources[].source.targets 声明的每个路径。
  // 这些文件由 build 阶段的 prepareNative() 从 target/release 拷进来。
  for (const resource of manifest.resources || []) {
    const source = resource.source || {};
    if (source.type !== 'prebuilt') continue;
    for (const rel of Object.values(source.targets || {})) {
      files.push(rel);
    }
  }

  for (const file of files) {
    if (!fs.existsSync(path.join(PLUGIN_DIR, file))) {
      throw new Error(`清单声明的文件不存在: ${file}`);
    }
  }
  return { manifest, files: [...new Set(files)] };
}

/**
 * 把编译产物拷到清单声明的 native 路径。
 *
 * 清单里的路径形如 `resources/native/windows-x86_64/<dll>`，与官方
 * `rpi-plugins` 的约定一致（平台键用 `<os>-<arch>`，不是 Rust target triple）。
 */
function prepareNative(manifest) {
  const built = path.join(ROOT, 'target', 'release', 'jianjie_rpi_agent_team.dll');
  const resources = manifest.resources || [];
  if (resources.length === 0) return;

  if (!fs.existsSync(built)) {
    throw new Error(`原生扩展未编译：${built}\n先执行 cargo build --release`);
  }

  for (const resource of resources) {
    const source = resource.source || {};
    if (source.type !== 'prebuilt') continue;
    for (const rel of Object.values(source.targets || {})) {
      const dest = path.join(PLUGIN_DIR, rel);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(built, dest);
    }
  }
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

/** 把 SemVer 的 patch 位加一：0.6.0 → 0.6.1。 */
function bumpPatch(version) {
  const parts = version.split('.').map((n) => Number.parseInt(n, 10));
  if (parts.length !== 3 || parts.some((n) => !Number.isInteger(n))) {
    throw new Error(`版本号不是 x.y.z 格式: ${version}`);
  }
  return `${parts[0]}.${parts[1]}.${parts[2] + 1}`;
}

/** 计算归档摘要，用于判断内容是否真的变了。 */
function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function writeVersion(version) {
  for (const file of [
    path.join(PLUGIN_DIR, 'plugin.json'),
    path.join(PLUGIN_DIR, 'panels', 'component.json'),
  ]) {
    if (!fs.existsSync(file)) continue;
    const json = readJson(file);
    json.version = version;
    // 内嵌的原生资源带独立版本。宿主的全局注册表以 name + version 加内容摘要
    // 作为身份：DLL 变了但 version 不变时会被判为
    // `Global Extension ... is missing, modified, or has different provenance`（HTTP 409），
    // 因此资源版本必须跟着插件版本一起走。
    for (const resource of json.resources || []) {
      if (typeof resource.version === 'string') {
        resource.version = version;
      }
    }
    fs.writeFileSync(file, `${JSON.stringify(json, null, 2)}\n`);
  }
}

function stamp() {
  return new Date().toTimeString().slice(0, 8);
}

function build() {
  // 先把编译产物放到清单声明的 native 路径，再收集文件。
  const manifestBefore = readJson(path.join(PLUGIN_DIR, 'plugin.json'));
  prepareNative(manifestBefore);

  const { manifest, files } = collectEntries();
  let version = manifest.version;
  let out = path.join(DIST, `${manifest.id}-${version}.tar`);

  fs.mkdirSync(DIST, { recursive: true });
  fs.mkdirSync(STAGE, { recursive: true });

  // 先打一份到临时位置，比对内容后再决定是否升版本。
  const probe = path.join(DIST, `.probe-${manifest.id}.tar`);
  const pack = (target) => {
    // 只打普通文件：宿主拒绝空目录条目。
    // Windows 的 tar 会把 `D:` 当远程主机名，因此全用相对路径并在 ROOT 下执行。
    const relTarget = path.relative(ROOT, target).split(path.sep).join('/');
    const relPlugin = path.relative(ROOT, PLUGIN_DIR).split(path.sep).join('/');
    execFileSync(
      TAR,
      ['--format=ustar', '--no-recursion', '-cf', relTarget, '-C', relPlugin, ...files],
      { stdio: 'inherit', cwd: ROOT },
    );
  };

  pack(probe);
  const probeDigest = sha256(probe);
  const ledger = fs.existsSync(VERSION_LEDGER) ? readJson(VERSION_LEDGER) : null;

  // 内容与上次不同就升 patch 位，否则沿用当前版本（字节一致，可重复安装）。
  if (ledger && ledger.digest !== probeDigest) {
    version = bumpPatch(manifest.version);
    writeVersion(version);
    out = path.join(DIST, `${manifest.id}-${version}.tar`);
    console.log(`内容有变化，版本号 ${manifest.version} → ${version}`);
  }
  fs.rmSync(probe, { force: true });

  // 旧版本归档清掉，避免装错。
  for (const name of fs.readdirSync(DIST)) {
    if ((name.endsWith('.tar') || name.startsWith('.probe')) && name !== path.basename(out)) {
      fs.rmSync(path.join(DIST, name), { force: true });
    }
  }
  for (const name of fs.readdirSync(STAGE)) {
    if (name.endsWith('.tar') && name !== path.basename(out)) {
      fs.rmSync(path.join(STAGE, name), { force: true });
    }
  }

  pack(out);
  const digest = sha256(out);
  fs.writeFileSync(VERSION_LEDGER, `${JSON.stringify({ version, digest }, null, 2)}\n`);

  // 校验器（不存在就跳过，不阻塞打包）。
  const checker = path.join(__dirname, 'check-plugin.js');
  let ok = true;
  if (fs.existsSync(checker)) {
    try {
      execFileSync(process.execPath, [checker, PLUGIN_DIR, out], { stdio: 'inherit' });
    } catch {
      ok = false;
    }
  }

  // 复制到 rpi 当前项目下，供 resources.install 使用相对路径。
  const staged = path.join(STAGE, path.basename(out));
  fs.copyFileSync(out, staged);

  const size = (fs.statSync(out).size / 1024).toFixed(1);
  console.log(`\n[${stamp()}] ${ok ? '✔' : '✘'} ${path.basename(out)}  ${size} KB`);
  console.log('\n安装方式（三选一）：');
  console.log('  1. WorkrPi 界面：设置 → 集成 → 资源目录 → 已安装 → 插件 → 导入 TAR');
  console.log(`     选择 ${out}`);
  console.log('  2. 对话中让助手调用桌面工具：');
  console.log(`     {"action":"resources.install","arguments":{"kind":"plugin",`);
  console.log(`       "name":"${manifest.id}","source":"plugin-build/${path.basename(out)}"}}`);
  console.log('  3. 若已安装 rpi-work CLI：');
  console.log(`     rpi-work install ${out}`);
  return out;
}

function main() {
  try {
    build();
  } catch (error) {
    console.error(`✘ 打包失败：${error.message}`);
    process.exitCode = 1;
    return;
  }
  if (!WATCH) return;

  console.log('\n监听 desktop-plugin/ 变化，按 Ctrl+C 退出…');
  let timer = null;
  const trigger = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      try {
        build();
      } catch (error) {
        console.error(`✘ 打包失败：${error.message}`);
      }
    }, 300);
  };
  for (const dir of [PLUGIN_DIR, path.join(PLUGIN_DIR, 'panels')]) {
    if (!fs.existsSync(dir)) continue;
    fs.watch(dir, { recursive: false }, trigger);
  }
}

main();
