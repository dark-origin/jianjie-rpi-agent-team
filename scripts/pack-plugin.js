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

// 显式指向 Windows 自带 tar：Git Bash 的 /usr/bin/tar 实际是 GNU ar，
// 会把 --format=ustar 当成 ar 选项并失败。
const TAR = process.platform === 'win32' ? 'C:/Windows/System32/tar.exe' : 'tar';

const ROOT = path.resolve(__dirname, '..');
const PLUGIN_DIR = path.join(ROOT, 'desktop-plugin');
const DIST = path.join(ROOT, 'dist');
const STAGE = path.join(process.env.USERPROFILE || ROOT, '.rpi', 'plugin-build');

const WATCH = process.argv.includes('--watch');

/** 打包器只收录「被声明过的」文件：plugin.json + 面板入口。 */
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
  for (const file of files) {
    if (!fs.existsSync(path.join(PLUGIN_DIR, file))) {
      throw new Error(`清单声明的文件不存在: ${file}`);
    }
  }
  return { manifest, files: [...new Set(files)] };
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function stamp() {
  return new Date().toTimeString().slice(0, 8);
}

function build() {
  const { manifest, files } = collectEntries();
  const version = manifest.version;
  const out = path.join(DIST, `${manifest.id}-${version}.tar`);

  fs.mkdirSync(DIST, { recursive: true });
  fs.mkdirSync(STAGE, { recursive: true });

  // 旧版本归档清掉，避免装错。
  for (const name of fs.readdirSync(DIST)) {
    if (name.endsWith('.tar') && name !== path.basename(out)) {
      fs.rmSync(path.join(DIST, name), { force: true });
    }
  }
  for (const name of fs.readdirSync(STAGE)) {
    if (name.endsWith('.tar') && name !== path.basename(out)) {
      fs.rmSync(path.join(STAGE, name), { force: true });
    }
  }

  // 只打普通文件：宿主拒绝空目录条目。
  // Windows 的 tar 会把 `D:` 当远程主机名，因此全部用相对路径并在 ROOT 下执行。
  const relOut = path.relative(ROOT, out).split(path.sep).join('/');
  const relPlugin = path.relative(ROOT, PLUGIN_DIR).split(path.sep).join('/');
  const args = ['--format=ustar', '--no-recursion', '-cf', relOut, '-C', relPlugin, ...files];
  execFileSync(TAR, args, { stdio: 'inherit', cwd: ROOT });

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
