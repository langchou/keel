#!/usr/bin/env node
/**
 * Control-Plane & Single-Writer Contract Static Gate (`#43` Phase 0 / Phase 1).
 *
 * Cross-checks:
 * 1. AC-0.3: Zero `ipc.saveThread(` calls in `src/` production code.
 * 2. HostShell boundary: `HOST_ONLY_COMMANDS` <= 26 pure desktop OS bridge commands,
 *    strictly excluding all Store / AcpRouter / McpHub / Workspace / BotTodos / Mesh commands
 *    and strictly disjoint from `ControlPlaneRpc`.
 * 3. AC-1.1: Cross-parses `src-tauri/src/control_plane/` (`CONTROL_PLANE_METHODS` +
 *    `dispatch_*.rs` match arms), `src-tauri/src/lib.rs` `generate_handler![]`,
 *    `src/lib/transport/hostCapabilities.ts`, and `src/lib/ipc.ts` to enforce:
 *    - `ControlPlaneRpc` covers >= 90% of non-host commands (and zero drift between registry & arms);
 *    - `HOST_ONLY_COMMANDS <= 26` with zero Store/AcpRouter boundary leakage;
 *    - Every non-host command invoked by `src/lib/ipc.ts` is registered in `ControlPlaneRpc`.
 * 4. `ThreadUiMetaPatch` DTO contract & `workspaceWriteFile` optional `expectedEtag` contract.
 * 5. Hygiene invariants (no decorative Emoji, no `kubai-icons`, no private paths/hosts).
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..');

const MAX_HOST_ONLY_COMMANDS = 26;

/**
 * Forward-compatible Phase 2 `keeld` supervisor commands permitted in frontend
 * before Phase 2 host-shell binary split merges into `src-tauri/src/lib.rs`.
 */
const FORWARD_COMPAT_BACKEND_COMMANDS = new Set([
  'host_daemon_status',
  'host_daemon_ensure',
  'host_daemon_drain_restart',
  'host_daemon_stop',
]);

/**
 * Domain prefixes / exact commands that strictly belong to the Control Plane (`Store`, `AcpRouter`,
 * `McpHub`, `Workspace`, `BotTodos`, `Security`, `Extensions`, `Mesh`, `Account`) and must NEVER
 * appear inside `HOST_ONLY_COMMANDS`.
 */
const FORBIDDEN_HOST_PREFIXES = [
  'bootstrap_',
  'list_threads',
  'create_thread',
  'save_thread',
  'patch_thread_',
  'delete_thread',
  'append_stream_',
  'load_thread_',
  'resolve_decision',
  'add_inline_note',
  'mark_notes_',
  'publish_artifact',
  'list_global_agents',
  'create_global_agent',
  'update_global_agent',
  'delete_global_agent',
  'query_memories',
  'upsert_memory',
  'delete_memory',
  'toggle_memory',
  'send_acp_',
  'start_acp_',
  'cancel_acp_',
  'close_acp_',
  'respond_acp_',
  'get_pending_approvals',
  'enqueue_thread_',
  'get_thread_queue_',
  'send_queued_',
  'send_all_queued_',
  'resume_thread_queue',
  'clear_thread_queue',
  'update_queued_',
  'manage_queued_',
  'move_queued_',
  'delete_queued_',
  'start_swarm_',
  'dispatch_swarm_',
  'post_swarm_',
  'steer_swarm_',
  'delegate_child_',
  'send_child_',
  'reply_delegated_',
  'cancel_delegated_',
  'handoff_thread',
  'list_child_threads',
  'git_',
  'worktree_',
  'checkpoint_',
  'workspace_',
  'pty_',
  'list_bot_todos',
  'get_bot_todo_',
  'create_bot_todo',
  'update_bot_todo',
  'add_bot_todo_',
  'delete_bot_todo',
  'wake_bot_todo',
  'mesh_',
  'p2p_',
  'remote_',
  'account_',
  'ext_',
  'security_',
  'forge_',
  'hooks_',
];

const FORBIDDEN_HOST_EXACT = new Set([
  'get_settings',
  'update_settings',
  'list_repos',
  'add_repo',
  'remove_repo',
  'set_repo_firewall',
  'init_local_project',
  'probe_engines',
  'probe_engines_async',
  'get_mcp_hub_info',
  'summarize_thread_title',
  'get_acp_live_turn_snapshot',
  'get_acp_config_options',
  'set_acp_config_option',
  'list_acp_sessions',
  'list_shared_bots',
  'upsert_shared_bot',
  'delete_shared_bot',
  'run_shared_bot',
  'bot_scheduler_status',
  'list_bot_runs',
  'execute_shared_bot_live',
]);

function stripJsComments(source) {
  let out = '';
  let i = 0;
  let inSingle = false;
  let inDouble = false;
  let inTemplate = false;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (!inSingle && !inDouble && !inTemplate) {
      if (ch === '/' && next === '/') {
        i += 2;
        while (i < source.length && source[i] !== '\n') i += 1;
        continue;
      }
      if (ch === '/' && next === '*') {
        i += 2;
        while (i < source.length && !(source[i] === '*' && source[i + 1] === '/')) {
          if (source[i] === '\n') out += '\n';
          i += 1;
        }
        i += 2;
        continue;
      }
      if (ch === "'") inSingle = true;
      else if (ch === '"') inDouble = true;
      else if (ch === '`') inTemplate = true;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === '\\') {
      out += ch + (next ?? '');
      i += 2;
      continue;
    }
    if (ch === '\n' && (inSingle || inDouble)) {
      inSingle = false;
      inDouble = false;
    } else if (inSingle && ch === "'") {
      inSingle = false;
    } else if (inDouble && ch === '"') {
      inDouble = false;
    } else if (inTemplate && ch === '`') {
      inTemplate = false;
    }
    out += ch;
    i += 1;
  }
  return out;
}

function collectSourceFiles(dir, acc = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (
        entry.name === 'node_modules' ||
        entry.name === '__tests__' ||
        entry.name === '__mocks__' ||
        entry.name === 'dist'
      ) {
        continue;
      }
      collectSourceFiles(full, acc);
    } else if (
      /\.(ts|tsx|js|mjs)$/.test(entry.name) &&
      !/\.(test|spec)\.(ts|tsx|js|mjs)$/.test(entry.name)
    ) {
      acc.push(full);
    }
  }
  return acc;
}

function parseHostOnlyCommands(hostCapSrc) {
  const startMarker = 'export const HOST_ONLY_COMMAND_LIST = [';
  const startIdx = hostCapSrc.indexOf(startMarker);
  if (startIdx < 0) {
    throw new Error('Missing HOST_ONLY_COMMAND_LIST in src/lib/transport/hostCapabilities.ts');
  }
  const endIdx = hostCapSrc.indexOf('] as const;', startIdx);
  if (endIdx < 0) {
    throw new Error('Unterminated HOST_ONLY_COMMAND_LIST in src/lib/transport/hostCapabilities.ts');
  }
  const block = stripJsComments(hostCapSrc.slice(startIdx + startMarker.length, endIdx));
  return [...block.matchAll(/'([a-z0-9_]+)'/g)].map((m) => m[1]);
}

function parseIpcInvokedCommands(ipcSrc, hostCapSrc) {
  const strippedIpc = stripJsComments(ipcSrc);
  const commands = new Set();
  for (const match of strippedIpc.matchAll(/\binvoke(?:<[^()]+>)?\(\s*'([a-z0-9_]+)'/g)) {
    commands.add(match[1]);
  }
  for (const match of strippedIpc.matchAll(/\.invokeHost(?:<[^()]+>)?\(\s*'([a-z0-9_]+)'/g)) {
    commands.add(match[1]);
  }
  const strippedHost = stripJsComments(hostCapSrc);
  for (const match of strippedHost.matchAll(/\binvokeNative(?:<[^()]+>)?\(\s*'([a-z0-9_]+)'/g)) {
    commands.add(match[1]);
  }
  return commands;
}

function parseTauriGenerateHandler(libRsSrc) {
  const marker = 'tauri::generate_handler![';
  const startIdx = libRsSrc.indexOf(marker);
  if (startIdx < 0) {
    throw new Error('Missing tauri::generate_handler![] in src-tauri/src/lib.rs');
  }
  const endIdx = libRsSrc.indexOf('])', startIdx);
  if (endIdx < 0) {
    throw new Error('Unterminated tauri::generate_handler![] in src-tauri/src/lib.rs');
  }
  const rawBlock = libRsSrc.slice(startIdx + marker.length, endIdx);
  const noLineComments = rawBlock.replace(/\/\/[^\n]*/g, '');
  const commands = new Set();
  for (const rawEntry of noLineComments.split(',')) {
    const cleaned = rawEntry.trim();
    if (!cleaned) continue;
    const parts = cleaned.split('::');
    const name = parts[parts.length - 1].trim();
    if (/^[a-z][a-z0-9_]*$/.test(name)) {
      commands.add(name);
    }
  }
  return commands;
}

function parseControlPlaneRegistry(dispatcherSrc) {
  const marker = 'pub const CONTROL_PLANE_METHODS: &[&str] = &[';
  const startIdx = dispatcherSrc.indexOf(marker);
  if (startIdx < 0) {
    throw new Error('Missing CONTROL_PLANE_METHODS in src-tauri/src/control_plane/dispatcher.rs');
  }
  const endIdx = dispatcherSrc.indexOf('];', startIdx);
  if (endIdx < 0) {
    throw new Error('Unterminated CONTROL_PLANE_METHODS in src-tauri/src/control_plane/dispatcher.rs');
  }
  const block = dispatcherSrc
    .slice(startIdx + marker.length, endIdx)
    .replace(/\/\/[^\n]*/g, '');
  return [...block.matchAll(/"([a-z0-9_]+)"/g)].map((m) => m[1]);
}

function extractBraceBlock(src, openBraceIdx) {
  let depth = 0;
  let inString = false;
  let escape = false;
  for (let i = openBraceIdx; i < src.length; i += 1) {
    const ch = src[i];
    if (inString) {
      if (escape) {
        escape = false;
      } else if (ch === '\\') {
        escape = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '/' && src[i + 1] === '/') {
      while (i < src.length && src[i] !== '\n') i += 1;
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    if (ch === '{') depth += 1;
    else if (ch === '}') {
      depth -= 1;
      if (depth === 0) return src.slice(openBraceIdx + 1, i);
    }
  }
  return '';
}

function parseControlPlaneDispatchArms(controlPlaneDir, dispatcherSrc) {
  const arms = new Set();
  const unwiredModules = [];
  for (const entry of fs.readdirSync(controlPlaneDir, { withFileTypes: true })) {
    if (!entry.isFile() || !/^dispatch_[a-z0-9_]+\.rs$/.test(entry.name)) continue;
    const modName = entry.name.replace(/\.rs$/, '');
    if (!dispatcherSrc.includes(`${modName}::try_dispatch`)) {
      unwiredModules.push(modName);
    }
    const src = fs.readFileSync(path.join(controlPlaneDir, entry.name), 'utf8');
    const matchIdx = src.indexOf('match method {');
    if (matchIdx < 0) continue;
    const openBrace = src.indexOf('{', matchIdx);
    const body = extractBraceBlock(src, openBrace);
    // Scan ONLY top-level (depth === 0) arm patterns inside `match method { ... }`
    // so nested inner `match` expressions can never register fake RPC arms, while
    // multi-line OR patterns (`"a"\n | "b" =>`) are captured accurately.
    let depth = 0;
    let inString = false;
    let escape = false;
    let pendingPattern = '';
    for (let i = 0; i < body.length; i += 1) {
      const ch = body[i];
      if (inString) {
        if (depth === 0) pendingPattern += ch;
        if (escape) escape = false;
        else if (ch === '\\') escape = true;
        else if (ch === '"') inString = false;
        continue;
      }
      if (ch === '/' && body[i + 1] === '/') {
        while (i < body.length && body[i] !== '\n') i += 1;
        continue;
      }
      if (ch === '"') {
        inString = true;
        if (depth === 0) pendingPattern += ch;
        continue;
      }
      if (ch === '{' || ch === '(' || ch === '[') {
        depth += 1;
        continue;
      }
      if (ch === '}' || ch === ')' || ch === ']') {
        depth = Math.max(0, depth - 1);
        if (depth === 0) pendingPattern = '';
        continue;
      }
      if (depth === 0) {
        if (ch === '=' && body[i + 1] === '>') {
          for (const m of pendingPattern.matchAll(/"([a-z][a-z0-9_]*)"/g)) {
            arms.add(m[1]);
          }
          pendingPattern = '';
          i += 1;
          // Skip arm expression until `,` or `{...}` block closes at depth 0
          let exprDepth = 0;
          let exprInStr = false;
          let exprEsc = false;
          for (let j = i + 1; j < body.length; j += 1) {
            const c = body[j];
            if (exprInStr) {
              if (exprEsc) exprEsc = false;
              else if (c === '\\') exprEsc = true;
              else if (c === '"') exprInStr = false;
              continue;
            }
            if (c === '/' && body[j + 1] === '/') {
              while (j < body.length && body[j] !== '\n') j += 1;
              continue;
            }
            if (c === '"') {
              exprInStr = true;
              continue;
            }
            if (c === '{' || c === '(' || c === '[') exprDepth += 1;
            else if (c === '}' || c === ')' || c === ']') {
              if (exprDepth > 0) exprDepth -= 1;
              if (c === '}' && exprDepth === 0) {
                i = j;
                break;
              }
            } else if (c === ',' && exprDepth === 0) {
              i = j;
              break;
            }
          }
        } else {
          pendingPattern += ch;
        }
      }
    }
  }
  return { arms, unwiredModules };
}

function auditHostOnlyCommandBodies(srcTauriSrcDir, hostCmdSet) {
  const violations = [];
  const rustFiles = [];
  function walk(dir) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.isFile() && entry.name.endsWith('.rs')) rustFiles.push(full);
    }
  }
  walk(srcTauriSrcDir);

  const cmdDeclRe = /#\[tauri::command\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-z0-9_]+)\s*\(/g;
  for (const filePath of rustFiles) {
    const src = fs.readFileSync(filePath, 'utf8');
    let match;
    while ((match = cmdDeclRe.exec(src)) !== null) {
      const fnName = match[1];
      if (!hostCmdSet.has(fnName)) continue;
      const openBrace = src.indexOf('{', match.index + match[0].length);
      if (openBrace < 0) continue;
      const body = extractBraceBlock(src, openBrace);
      const stripped = body.replace(/\/\/[^\n]*/g, '');
      if (/\bstate\s*\.\s*(?:kernel\s*\.\s*)?(?:store|acp)\b|\bStoreApi\b/.test(stripped)) {
        violations.push(`${path.relative(REPO_ROOT, filePath)}::${fnName}`);
      }
    }
  }
  return violations;
}

function parseReadOnlyRpcConfig(tsSrc, rustSrc) {
  const extractJsArray = (src, name) => {
    const m = src.match(new RegExp(`const\\s+${name}\\s*=\\s*\\[([\\s\\S]*?)\\];`));
    return m ? [...m[1].matchAll(/'([a-z0-9_]+)'/g)].map((x) => x[1]) : [];
  };
  const extractJsSet = (src, name) => {
    const m = src.match(new RegExp(`const\\s+${name}\\s*=\\s*new\\s+Set<string>\\(\\[([\\s\\S]*?)\\]\\);`));
    return m ? [...m[1].matchAll(/'([a-z0-9_]+)'/g)].map((x) => x[1]) : [];
  };
  const extractRustSlice = (src, name) => {
    const m = src.match(new RegExp(`const\\s+${name}:\\s*&\\[&str\\]\\s*=\\s*&\\[([\\s\\S]*?)\\];`));
    return m ? [...m[1].matchAll(/"([a-z0-9_]+)"/g)].map((x) => x[1]) : [];
  };
  return {
    tsPrefixes: new Set(extractJsArray(tsSrc, 'READ_ONLY_RPC_PREFIXES')),
    tsExact: new Set(extractJsSet(tsSrc, 'READ_ONLY_RPC_EXACT')),
    rustPrefixes: new Set(extractRustSlice(rustSrc, 'READ_ONLY_RPC_PREFIXES')),
    rustExact: new Set(extractRustSlice(rustSrc, 'READ_ONLY_RPC_EXACT')),
  };
}

export function runContractCheck(repoRoot = REPO_ROOT) {
  const errors = [];
  const warnings = [];

  const srcDir = path.join(repoRoot, 'src');
  const ipcPath = path.join(repoRoot, 'src/lib/ipc.ts');
  const typesIpcPath = path.join(repoRoot, 'src/types/ipc.ts');
  const hostCapPath = path.join(repoRoot, 'src/lib/transport/hostCapabilities.ts');
  const libRsPath = path.join(repoRoot, 'src-tauri/src/lib.rs');
  const controlPlaneDir = path.join(repoRoot, 'src-tauri/src/control_plane');
  const dispatcherPath = path.join(controlPlaneDir, 'dispatcher.rs');

  const ipcSrc = fs.readFileSync(ipcPath, 'utf8');
  const typesIpcSrc = fs.readFileSync(typesIpcPath, 'utf8');
  const hostCapSrc = fs.readFileSync(hostCapPath, 'utf8');
  const libRsSrc = fs.readFileSync(libRsPath, 'utf8');

  // 1. AC-0.3: Zero production `ipc.saveThread(` or `.saveThread(` calls under `src/`
  const saveThreadHits = [];
  for (const filePath of collectSourceFiles(srcDir)) {
    const rel = path.relative(repoRoot, filePath);
    const content = fs.readFileSync(filePath, 'utf8');
    const stripped = stripJsComments(content);
    const lines = stripped.split('\n');
    for (let idx = 0; idx < lines.length; idx += 1) {
      if (/\bipc\.saveThread\s*\(|\.\s*saveThread\s*\(/.test(lines[idx])) {
        saveThreadHits.push(`${rel}:${idx + 1}: ${lines[idx].trim()}`);
      }
    }
  }
  if (saveThreadHits.length > 0) {
    errors.push(
      `AC-0.3 violation: found ${saveThreadHits.length} production saveThread() call(s):\n  - ${saveThreadHits.join('\n  - ')}`,
    );
  }

  // 2. HOST_ONLY_COMMANDS count <= 26, zero duplicates, zero Store/AcpRouter domain leakage
  const hostCmdList = parseHostOnlyCommands(hostCapSrc);
  const hostCmdSet = new Set(hostCmdList);
  if (hostCmdList.length === 0) {
    errors.push('HOST_ONLY_COMMAND_LIST must not be empty');
  }
  if (hostCmdList.length !== hostCmdSet.size) {
    errors.push('HOST_ONLY_COMMAND_LIST contains duplicate command entries');
  }
  if (hostCmdSet.size > MAX_HOST_ONLY_COMMANDS) {
    errors.push(
      `HOST_ONLY_COMMANDS exceeds ceiling: ${hostCmdSet.size} > ${MAX_HOST_ONLY_COMMANDS}`,
    );
  }
  for (const cmd of hostCmdSet) {
    const isForbiddenExact = FORBIDDEN_HOST_EXACT.has(cmd);
    const isForbiddenPrefix = FORBIDDEN_HOST_PREFIXES.some((p) => cmd.startsWith(p));
    if (isForbiddenExact || isForbiddenPrefix) {
      errors.push(
        `Boundary violation: control-plane command "${cmd}" must NOT be in HOST_ONLY_COMMANDS`,
      );
    }
  }

  // 3. Cross-scan src/lib/ipc.ts vs src-tauri/src/lib.rs generate_handler![]
  const ipcCommands = parseIpcInvokedCommands(ipcSrc, hostCapSrc);
  const rustHandlers = parseTauriGenerateHandler(libRsSrc);

  const missingInRust = [];
  const forwardCompatPending = [];
  for (const cmd of ipcCommands) {
    if (!rustHandlers.has(cmd)) {
      if (FORWARD_COMPAT_BACKEND_COMMANDS.has(cmd)) {
        forwardCompatPending.push(cmd);
      } else {
        missingInRust.push(cmd);
      }
    }
  }
  if (missingInRust.length > 0) {
    errors.push(
      `Commands invoked by frontend but absent from src-tauri/src/lib.rs generate_handler![]: ${missingInRust.sort().join(', ')}`,
    );
  }

  const phantomHostCommands = [];
  for (const cmd of hostCmdSet) {
    if (!rustHandlers.has(cmd) && !FORWARD_COMPAT_BACKEND_COMMANDS.has(cmd)) {
      phantomHostCommands.push(cmd);
    }
  }
  if (phantomHostCommands.length > 0) {
    errors.push(
      `HOST_ONLY_COMMANDS contains unregistered desktop commands: ${phantomHostCommands.sort().join(', ')}`,
    );
  }

  if (forwardCompatPending.length > 0) {
    warnings.push(
      `Forward-compat Phase 2 supervisor commands pending binary split: ${forwardCompatPending.sort().join(', ')}`,
    );
  }

  // 4. AC-1.1: Cross-check `src-tauri/src/control_plane/` registry & dispatch arms
  let controlPlaneRegisteredCount = 0;
  let nonHostHandlersCount = 0;
  let nonHostCoveredCount = 0;
  let nonHostCoveragePct = 0;
  let allHandlersCoveragePct = 0;

  if (!fs.existsSync(dispatcherPath)) {
    errors.push('AC-1.1 violation: missing src-tauri/src/control_plane/dispatcher.rs');
  } else {
    const dispatcherSrc = fs.readFileSync(dispatcherPath, 'utf8');
    const cpList = parseControlPlaneRegistry(dispatcherSrc);
    const cpSet = new Set(cpList);
    controlPlaneRegisteredCount = cpSet.size;

    if (cpList.length !== cpSet.size) {
      errors.push('CONTROL_PLANE_METHODS contains duplicate entries');
    }

    const { arms: dispatchArms, unwiredModules } = parseControlPlaneDispatchArms(
      controlPlaneDir,
      dispatcherSrc,
    );
    if (unwiredModules.length > 0) {
      errors.push(
        `Unwired dispatch module(s) missing from ControlPlaneRpc::route_to_domain: ${unwiredModules.sort().join(', ')}`,
      );
    }
    const declaredWithoutArm = [...cpSet].filter((m) => !dispatchArms.has(m));
    const armWithoutDeclaration = [...dispatchArms].filter((m) => !cpSet.has(m));
    if (declaredWithoutArm.length > 0) {
      errors.push(
        `CONTROL_PLANE_METHODS missing dispatch arm(s): ${declaredWithoutArm.sort().join(', ')}`,
      );
    }
    if (armWithoutDeclaration.length > 0) {
      errors.push(
        `dispatch_*.rs arm(s) missing from CONTROL_PLANE_METHODS: ${armWithoutDeclaration.sort().join(', ')}`,
      );
    }

    // AC-1.1 static body audit: HOST_ONLY_COMMANDS Rust handlers must NOT directly access state.store or state.acp
    const hostBodyViolations = auditHostOnlyCommandBodies(
      path.join(repoRoot, 'src-tauri/src'),
      hostCmdSet,
    );
    if (hostBodyViolations.length > 0) {
      errors.push(
        `AC-1.1 violation: HOST_ONLY_COMMANDS handler(s) directly access state.store/state.acp: ${hostBodyViolations.sort().join(', ')}`,
      );
    }

    // Cross-check TS/Rust `isWriteRpcMethod` read-only list parity
    const daemonTransportPath = path.join(repoRoot, 'src/lib/transport/daemonHttpWsTransport.ts');
    const idempotencyRsPath = path.join(controlPlaneDir, 'idempotency.rs');
    if (fs.existsSync(daemonTransportPath) && fs.existsSync(idempotencyRsPath)) {
      const { tsPrefixes, tsExact, rustPrefixes, rustExact } = parseReadOnlyRpcConfig(
        fs.readFileSync(daemonTransportPath, 'utf8'),
        fs.readFileSync(idempotencyRsPath, 'utf8'),
      );
      const tsAll = new Set([...tsPrefixes, ...tsExact]);
      const rustAll = new Set([...rustPrefixes, ...rustExact]);
      const onlyTs = [...tsAll].filter((k) => !rustAll.has(k));
      const onlyRust = [...rustAll].filter((k) => !tsAll.has(k));
      if (onlyTs.length > 0 || onlyRust.length > 0) {
        errors.push(
          `isWriteRpcMethod parity drift between TS and Rust (onlyTs=${onlyTs.join(',') || 'none'}, onlyRust=${onlyRust.join(',') || 'none'})`,
        );
      }
    }

    const hostOverlap = [...hostCmdSet].filter((c) => cpSet.has(c));
    if (hostOverlap.length > 0) {
      errors.push(
        `Boundary violation: HOST_ONLY_COMMANDS must NOT be registered in ControlPlaneRpc: ${hostOverlap.sort().join(', ')}`,
      );
    }

    const nonHostHandlers = [...rustHandlers].filter((c) => !hostCmdSet.has(c));
    nonHostHandlersCount = nonHostHandlers.length;
    const uncoveredNonHost = nonHostHandlers.filter((c) => !cpSet.has(c));
    nonHostCoveredCount = nonHostHandlersCount - uncoveredNonHost.length;
    nonHostCoveragePct =
      nonHostHandlersCount > 0
        ? Number(((nonHostCoveredCount / nonHostHandlersCount) * 100).toFixed(1))
        : 0;
    allHandlersCoveragePct =
      rustHandlers.size > 0
        ? Number(((nonHostCoveredCount / rustHandlers.size) * 100).toFixed(1))
        : 0;

    if (nonHostCoveragePct < 90) {
      errors.push(
        `AC-1.1 violation: ControlPlaneRpc covers only ${nonHostCoveragePct}% (${nonHostCoveredCount}/${nonHostHandlersCount}) of non-host commands (required >= 90%); missing: ${uncoveredNonHost.sort().join(', ')}`,
      );
    }
    if (allHandlersCoveragePct < 90) {
      errors.push(
        `AC-1.1 violation: ControlPlaneRpc covers only ${allHandlersCoveragePct}% (${nonHostCoveredCount}/${rustHandlers.size}) of total commands (required >= 90%)`,
      );
    }

    const missingIpcInCp = [...ipcCommands].filter(
      (c) => !hostCmdSet.has(c) && !FORWARD_COMPAT_BACKEND_COMMANDS.has(c) && !cpSet.has(c),
    );
    if (missingIpcInCp.length > 0) {
      errors.push(
        `Non-host IPC commands from src/lib/ipc.ts missing in ControlPlaneRpc: ${missingIpcInCp.sort().join(', ')}`,
      );
    }
  }

  // 5. ThreadUiMetaPatch DTO & workspaceWriteFile ETag contract
  const patchIfaceMatch = typesIpcSrc.match(
    /export interface ThreadUiMetaPatch\s*\{([\s\S]*?)\n\}/,
  );
  if (!patchIfaceMatch) {
    errors.push('Missing `export interface ThreadUiMetaPatch` in src/types/ipc.ts');
  } else {
    const patchBody = stripJsComments(patchIfaceMatch[1]);
    for (const field of [
      'selectedWorkerId',
      'activeFileIdx',
      'ambient',
      'prNumber',
      'prUrl',
      'testsLabel',
    ]) {
      if (!new RegExp(`\\b${field}\\s*\\?:`).test(patchBody)) {
        errors.push(`ThreadUiMetaPatch missing required optional camelCase field "${field}"`);
      }
    }
    for (const forbidden of ['stream', 'files', 'ptyLogs', 'workers', 'notes', 'artifacts']) {
      if (new RegExp(`\\b${forbidden}\\s*\\??:`).test(patchBody)) {
        errors.push(`ThreadUiMetaPatch must NOT include bulk array/map field "${forbidden}"`);
      }
    }
  }

  if (!ipcSrc.includes("invoke<void>('patch_thread_ui_meta'")) {
    errors.push('src/lib/ipc.ts must route patchThreadUiMeta to patch_thread_ui_meta');
  }
  if (!/async workspaceWriteFile\([\s\S]*?expectedEtag\?:/.test(ipcSrc)) {
    errors.push('src/lib/ipc.ts workspaceWriteFile must accept optional expectedEtag parameter');
  }

  // 6. Hygiene gate on transport, hydration & control_plane modules
  const emojiRe = /\p{Emoji_Presentation}|\p{Extended_Pictographic}\uFE0F/u;
  const privatePathRe = /\/Users\/[A-Za-z0-9._-]+\//;
  const privateHost = ['gitea', 'ss' + 'my', 'net'].join('.');
  const hygieneFiles = [
    'src/lib/streamHydration.ts',
    'src/lib/transport/types.ts',
    'src/lib/transport/hostCapabilities.ts',
    'src/lib/transport/tauriInProcessTransport.ts',
    'src/lib/transport/daemonHttpWsTransport.ts',
    'src/lib/transport/index.ts',
  ];
  if (fs.existsSync(controlPlaneDir)) {
    for (const entry of fs.readdirSync(controlPlaneDir, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith('.rs')) {
        hygieneFiles.push(`src-tauri/src/control_plane/${entry.name}`);
      }
    }
  }
  for (const rel of hygieneFiles) {
    const full = path.join(repoRoot, rel);
    if (!fs.existsSync(full)) {
      errors.push(`Missing required contract module file: ${rel}`);
      continue;
    }
    const content = fs.readFileSync(full, 'utf8');
    if (emojiRe.test(content)) {
      errors.push(`Decorative Emoji detected in ${rel}`);
    }
    if (content.includes('kubai-icons')) {
      errors.push(`Forbidden kubai-icons reference detected in ${rel}`);
    }
    if (privatePathRe.test(content) || content.includes(privateHost)) {
      errors.push(`Hardcoded private path or host detected in ${rel}`);
    }
  }

  const rustHostInLibCount = [...rustHandlers].filter((c) => hostCmdSet.has(c)).length;

  return {
    ok: errors.length === 0,
    errors,
    warnings,
    stats: {
      saveThreadProductionCalls: saveThreadHits.length,
      hostOnlyCommands: hostCmdSet.size,
      maxHostOnlyCommands: MAX_HOST_ONLY_COMMANDS,
      ipcInvokedCommands: ipcCommands.size,
      rustRegisteredHandlers: rustHandlers.size,
      rustHostCommands: rustHostInLibCount,
      rustControlPlaneCommands: nonHostHandlersCount,
      controlPlaneRegisteredMethods: controlPlaneRegisteredCount,
      nonHostCoveredCount,
      nonHostCoveragePct,
      controlPlaneCoveragePct: allHandlersCoveragePct,
      patchThreadUiMetaInRust: rustHandlers.has('patch_thread_ui_meta'),
    },
  };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const report = runContractCheck(REPO_ROOT);
  const s = report.stats;
  console.log(
    `[control-plane-contract] saveThread=${s.saveThreadProductionCalls} | hostOnly=${s.hostOnlyCommands}/${s.maxHostOnlyCommands} | ipcCmds=${s.ipcInvokedCommands} | rustHandlers=${s.rustRegisteredHandlers} | controlPlaneRpc=${s.controlPlaneRegisteredMethods} (nonHost=${s.nonHostCoveredCount}/${s.rustControlPlaneCommands} ${s.nonHostCoveragePct}%, overall=${s.controlPlaneCoveragePct}%)`,
  );
  for (const warn of report.warnings) {
    console.log(`[control-plane-contract] note: ${warn}`);
  }
  if (!report.ok) {
    for (const err of report.errors) {
      console.error(`[control-plane-contract] FAIL: ${err}`);
    }
    process.exit(1);
  }
  console.log('[control-plane-contract] PASS');
}
