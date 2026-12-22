#!/usr/bin/env node
/**
 * Keel Self-Bootstrap & Isolated Debug Runner (zero external dependencies).
 *
 * Launches a sandboxed Debug Target Keel instance alongside a running Host Keel with:
 * - Dynamic free localhost TCP port (auto-scanned from 5174+, never collides with Host 5173)
 * - Isolated KEEL_DATA_DIR (default ~/.keel-debug, seeds config.toml only, NEVER shares keel.db)
 * - Isolated CARGO_TARGET_DIR (src-tauri/target-self-debug, never blocks on Host cargo build lock)
 * - Distinct KEEL_INSTANCE_LABEL ("SELF-DEBUG :<port>") in window title & TitleBar pill
 */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const DEFAULT_HOST_PORT = 5173;
const DEFAULT_START_PORT = 5174;
const MAX_PORT_SCAN = 100;
const HOST = '127.0.0.1';

function printHelp() {
  console.log(`Usage: node scripts/keel-self-debug.mjs [options]

Options:
  --host               Launch stable self-hosting Host Keel (--no-watch, ~/.keel, target-host, port 5173+)
  --no-watch           Disable Tauri Rust file watcher (always enabled with --host)
  --dry-run            Print resolved JSON launch plan and exit 0
  --web-only           Launch Vite frontend dev server only (no Tauri desktop window)
  --port <N>           Use a specific localhost TCP port (default: 5173+ for --host, 5174+ for debug)
  --data-dir <dir>     Override KEEL_DATA_DIR (default: ~/.keel for --host, ~/.keel-debug for debug)
  --label <text>       Override KEEL_INSTANCE_LABEL (default: primary for --host, "SELF-DEBUG :<port>" for debug)
  -h, --help           Show this help message
`);
}

function expandTilde(inputPath) {
  if (!inputPath) return inputPath;
  if (inputPath === '~') return os.homedir();
  if (inputPath.startsWith('~/') || inputPath.startsWith('~\\')) {
    return path.join(os.homedir(), inputPath.slice(2));
  }
  return inputPath;
}

function parsePort(raw, flagName) {
  const port = Number.parseInt(String(raw), 10);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error(`Invalid ${flagName} value "${raw}": expected integer 1..65535`);
  }
  return port;
}

function parseArgs(argv) {
  const opts = {
    host: false,
    noWatch: false,
    dryRun: false,
    webOnly: false,
    port: null,
    dataDir: null,
    label: null,
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--host') {
      opts.host = true;
      opts.noWatch = true;
    } else if (arg === '--no-watch') {
      opts.noWatch = true;
    } else if (arg === '--dry-run') {
      opts.dryRun = true;
    } else if (arg === '--web-only') {
      opts.webOnly = true;
    } else if (arg === '-h' || arg === '--help') {
      opts.help = true;
    } else if (arg === '--port') {
      if (i + 1 >= argv.length) throw new Error('Missing value for --port');
      opts.port = parsePort(argv[++i], '--port');
    } else if (arg.startsWith('--port=')) {
      opts.port = parsePort(arg.slice('--port='.length), '--port');
    } else if (arg === '--data-dir') {
      if (i + 1 >= argv.length) throw new Error('Missing value for --data-dir');
      opts.dataDir = argv[++i];
    } else if (arg.startsWith('--data-dir=')) {
      opts.dataDir = arg.slice('--data-dir='.length);
    } else if (arg === '--label') {
      if (i + 1 >= argv.length) throw new Error('Missing value for --label');
      opts.label = argv[++i];
    } else if (arg.startsWith('--label=')) {
      opts.label = arg.slice('--label='.length);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return opts;
}

function isPortFree(port, host = HOST) {
  return new Promise((resolve) => {
    const server = net.createServer();
    server.unref();
    server.once('error', () => {
      resolve(false);
    });
    server.once('listening', () => {
      server.close(() => resolve(true));
    });
    server.listen(port, host);
  });
}

async function resolvePort(requestedPort, startPort = DEFAULT_START_PORT) {
  if (requestedPort !== null) {
    const free = await isPortFree(requestedPort);
    if (!free) {
      throw new Error(`Requested port ${requestedPort} on ${HOST} is already in use`);
    }
    return requestedPort;
  }

  for (let offset = 0; offset < MAX_PORT_SCAN; offset += 1) {
    const candidate = startPort + offset;
    if (await isPortFree(candidate)) {
      return candidate;
    }
  }

  throw new Error(
    `Could not find a free TCP port on ${HOST} in range ${startPort}..${startPort + MAX_PORT_SCAN - 1}`,
  );
}

function prepareIsolatedDataDir(dataDir, hostConfigPath) {
  fs.mkdirSync(dataDir, { recursive: true });
  const targetConfigPath = path.join(dataDir, 'config.toml');
  let seededConfig = false;

  // On first boot, seed settings/ACP overrides ONLY — never share or copy keel.db.
  if (!fs.existsSync(targetConfigPath) && fs.existsSync(hostConfigPath)) {
    fs.copyFileSync(hostConfigPath, targetConfigPath);
    seededConfig = true;
  }

  return { targetConfigPath, seededConfig };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const scriptDir = path.dirname(fileURLToPath(import.meta.url));
  const repoRoot = path.resolve(scriptDir, '..');
  const startPort = opts.host ? DEFAULT_HOST_PORT : DEFAULT_START_PORT;
  const port = await resolvePort(opts.port, startPort);
  const devUrl = `http://${HOST}:${port}`;
  const hostDataDir = path.resolve(os.homedir(), '.keel');
  const dataDir = path.resolve(
    expandTilde(opts.dataDir || (opts.host ? hostDataDir : path.join(os.homedir(), '.keel-debug'))),
  );
  const cargoTargetDir = path.resolve(
    repoRoot,
    'src-tauri',
    opts.host ? 'target-host' : 'target-self-debug',
  );
  const instanceLabel =
    (opts.label && opts.label.trim()) || (opts.host ? null : `SELF-DEBUG :${port}`);

  const hostConfigPath = path.join(hostDataDir, 'config.toml');
  const targetConfigPath = path.join(dataDir, 'config.toml');
  const isIsolatedDataDir = dataDir !== hostDataDir;
  const willSeedConfig =
    isIsolatedDataDir && !fs.existsSync(targetConfigPath) && fs.existsSync(hostConfigPath);

  const viteArgs = ['exec', 'vite', '--host', HOST, '--port', String(port), '--strictPort'];
  const beforeDevCommand =
    process.platform === 'win32'
      ? `pnpm ${viteArgs.join(' ')}`
      : `KEEL_DEV_PORT=${port} pnpm ${viteArgs.join(' ')}`;

  const tauriConfigOverride = JSON.stringify({
    build: {
      devUrl,
      beforeDevCommand,
    },
  });

  const pnpmBin = process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm';
  const tauriDevArgs = ['exec', 'tauri', 'dev'];
  if (opts.noWatch) {
    tauriDevArgs.push('--no-watch');
  }
  tauriDevArgs.push('--config', tauriConfigOverride);

  const spawnArgs = opts.webOnly ? viteArgs : tauriDevArgs;

  const command = opts.webOnly
    ? `KEEL_DEV_PORT=${port} pnpm ${viteArgs.join(' ')}`
    : `pnpm exec tauri dev${opts.noWatch ? ' --no-watch' : ''} --config '${tauriConfigOverride}'`;

  const plan = {
    mode: opts.webOnly ? 'web-only' : opts.host ? 'tauri-host' : 'tauri-dev',
    noWatch: opts.noWatch,
    port,
    devUrl,
    dataDir,
    cargoTargetDir,
    instanceLabel,
    command,
    configSeedSource: willSeedConfig ? hostConfigPath : null,
  };

  if (opts.dryRun) {
    console.log(JSON.stringify(plan, null, 2));
    return;
  }

  const { seededConfig } = isIsolatedDataDir
    ? prepareIsolatedDataDir(dataDir, hostConfigPath)
    : (fs.mkdirSync(dataDir, { recursive: true }), { seededConfig: false });

  const tag = opts.host ? '[keel-self-host]' : '[keel-self-debug]';
  console.error(`${tag} mode:            ${plan.mode}${opts.noWatch ? ' (--no-watch)' : ''}`);
  console.error(`${tag} instance label:  ${instanceLabel ?? 'primary (host)'}`);
  console.error(`${tag} dev url:         ${devUrl}`);
  console.error(`${tag} data dir:        ${dataDir}${seededConfig ? ' (seeded config.toml from ~/.keel)' : ''}`);
  console.error(`${tag} cargo target:    ${cargoTargetDir}`);

  const childEnv = {
    ...process.env,
    KEEL_DEV_PORT: String(port),
    KEEL_DEV_URL: devUrl,
    KEEL_DATA_DIR: dataDir,
    CARGO_TARGET_DIR: cargoTargetDir,
  };
  if (instanceLabel) {
    childEnv.KEEL_INSTANCE_LABEL = instanceLabel;
  } else {
    delete childEnv.KEEL_INSTANCE_LABEL;
  }

  const child = spawn(pnpmBin, spawnArgs, {
    cwd: repoRoot,
    env: childEnv,
    stdio: 'inherit',
  });

  const forwardSignal = (signal) => {
    if (!child.killed) {
      child.kill(signal);
    }
  };

  process.on('SIGINT', () => forwardSignal('SIGINT'));
  process.on('SIGTERM', () => forwardSignal('SIGTERM'));

  child.on('error', (err) => {
    console.error(`[keel-self-debug] failed to spawn ${pnpmBin}: ${err.message}`);
    process.exit(1);
  });

  child.on('exit', (code, signal) => {
    if (signal) {
      process.kill(process.pid, signal);
      return;
    }
    process.exit(code ?? 0);
  });
}

main().catch((err) => {
  console.error(`[keel-self-debug] error: ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
});
