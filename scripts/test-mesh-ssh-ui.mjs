import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { formatHostPathTelemetry } from '../src/data/botTemplates.ts';
import {
  formatMeshNetworkChannelSummary,
  formatMeshNodePathTelemetry,
  formatMeshPathKindLabel,
  formatMeshTransportFallbackBadge,
  formatMeshTransportModeBadge,
  formatMeshTransportModeLabel,
} from '../src/lib/meshDisplay.ts';

function makeNode(overrides = {}) {
  return {
    nodeId: '0000000000000000000000000000000000000000000000000000000000000042',
    displayName: 'vps-demo',
    role: 'super_node',
    platform: 'linux',
    os: 'linux',
    arch: 'x86_64',
    online: true,
    pathKind: 'ssh_direct',
    rttMs: 294,
    scopes: ['read', 'interact', 'tunnel', 'repo_sync'],
    capabilities: ['super-node'],
    boundRepos: [],
    isSelf: false,
    isRevoked: false,
    lastSeenAt: '2026-12-17T06:01:20Z',
    transportMode: 'auto',
    sshTarget: 'root@203.0.113.42',
    sshPort: 22,
    remoteApiPort: 8790,
    hostKeyPolicy: 'accept_new',
    transportDiagCode: null,
    transportWarning: null,
    ...overrides,
  };
}

test('formatHostPathTelemetry renders all path kinds accurately with and without rtt', () => {
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'ssh_direct', rttMs: 294 })), 'SSH 直连 · 294ms');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'ssh_direct', rttMs: null })), 'SSH 直连');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'lan_direct', rttMs: 4 })), '局域网直连 · 4ms');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'wan_direct', rttMs: 42 })), 'P2P 直连 · 42ms');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'private_relay', rttMs: 88 })), '私有中继 · 88ms');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'public_relay', rttMs: 120 })), '加密中继 · 120ms');
  assert.equal(formatHostPathTelemetry(makeNode({ pathKind: 'local', rttMs: 0, isSelf: true })), '本机 · 0ms');
  assert.equal(formatHostPathTelemetry(makeNode({ online: false, pathKind: 'ssh_direct' })), '离线');
  assert.equal(formatHostPathTelemetry(makeNode({ online: true, pathKind: 'offline' })), '离线');
  assert.equal(formatHostPathTelemetry(makeNode({ isRevoked: true, pathKind: 'ssh_direct' })), '已移除');
});

test('formatMeshNodePathTelemetry distinguishes active channel and configured transportMode cleanly', () => {
  const vpsSsh = makeNode();
  const vpsInfo = formatMeshNodePathTelemetry(vpsSsh);
  assert.equal(vpsInfo.label, 'SSH 直连 294ms');
  assert.equal(vpsInfo.shortLabel, 'SSH 直连');
  assert.equal(vpsInfo.tone, 'ok');
  assert.equal(vpsInfo.category, 'ssh');
  assert.match(vpsInfo.title, /当前生效通道：SSH 直连 294ms/);
  assert.match(vpsInfo.title, /传输策略：自动 \(SSH 优先\)/);
  assert.match(vpsInfo.title, /SSH 目标：root@203\.0\.113\.42/);

  const p2pNode = makeNode({
    pathKind: 'wan_direct',
    rttMs: 65,
    transportMode: 'p2p',
    sshTarget: null,
  });
  const p2pInfo = formatMeshNodePathTelemetry(p2pNode);
  assert.equal(p2pInfo.label, 'P2P 直连 65ms');
  assert.equal(p2pInfo.category, 'p2p');
  assert.match(p2pInfo.title, /传输策略：仅 P2P/);

  const relayInfo = formatMeshPathKindLabel('private_relay', { online: true, rttMs: 90 });
  assert.equal(relayInfo.label, '私有中继 90ms');
  assert.equal(relayInfo.tone, 'accent');
  assert.equal(relayInfo.category, 'relay');

  const pubRelayInfo = formatMeshPathKindLabel('public_relay', { online: true, rttMs: 140 });
  assert.equal(pubRelayInfo.label, '加密中继 140ms');
  assert.equal(pubRelayInfo.tone, 'warn');
  assert.equal(pubRelayInfo.category, 'relay');
});

test('transportMode labels and badges cover auto / ssh / p2p without ambiguity', () => {
  assert.equal(formatMeshTransportModeLabel('auto', true), '自动 (SSH 优先)');
  assert.equal(formatMeshTransportModeLabel('auto', false), '自动');
  assert.equal(formatMeshTransportModeLabel('ssh', true), '仅 SSH');
  assert.equal(formatMeshTransportModeLabel('p2p', true), '仅 P2P');
  assert.equal(formatMeshTransportModeLabel(undefined, false), '仅 P2P');
  assert.equal(formatMeshTransportModeLabel(undefined, true), '仅 P2P');

  const autoWithSsh = formatMeshTransportModeBadge(makeNode({ transportMode: 'auto', sshTarget: 'root@203.0.113.42' }));
  assert.equal(autoWithSsh?.label, '自动 · SSH 优先');

  const strictSsh = formatMeshTransportModeBadge(makeNode({ transportMode: 'ssh', sshTarget: 'root@203.0.113.42' }));
  assert.equal(strictSsh?.label, '仅 SSH');

  const p2pWithSavedTarget = formatMeshTransportModeBadge(makeNode({ transportMode: 'p2p', sshTarget: 'root@203.0.113.42' }));
  assert.equal(p2pWithSavedTarget?.label, '仅 P2P');

  const pureP2p = formatMeshTransportModeBadge(makeNode({ transportMode: 'p2p', sshTarget: null }));
  assert.equal(pureP2p, null);

  const selfNode = formatMeshTransportModeBadge(makeNode({ isSelf: true }));
  assert.equal(selfNode, null);
});

test('formatMeshTransportFallbackBadge surfaces SSH_CONNECTING and error states and hides when ssh_direct is active', () => {
  // Active ssh_direct hides any stale diag badge
  assert.equal(
    formatMeshTransportFallbackBadge(makeNode({ pathKind: 'ssh_direct', online: true, transportDiagCode: 'SSH_CONNECTING' })),
    null,
  );

  // Startup / reconnect SSH handshake in auto mode while P2P is connected
  const connectingAuto = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'wan_direct', online: true, transportMode: 'auto', transportDiagCode: 'SSH_CONNECTING' }),
  );
  assert.equal(connectingAuto?.label, 'SSH 建连中');
  assert.equal(connectingAuto?.tone, 'accent');

  // Startup SSH handshake in strict ssh mode (offline until ready)
  const connectingStrict = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: false, transportMode: 'ssh', transportDiagCode: 'SSH_CONNECTING' }),
  );
  assert.equal(connectingStrict?.label, 'SSH 连接中…');
  assert.equal(connectingStrict?.tone, 'accent');

  // HostKey mismatch -> danger
  const hostKey = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'wan_direct', online: true, transportDiagCode: 'HOST_KEY_VERIFICATION_FAILED' }),
  );
  assert.equal(hostKey?.label, 'SSH 公钥变更已阻断');
  assert.equal(hostKey?.tone, 'danger');

  // Legacy keel-server -> fallback warn
  const upgrade = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'wan_direct', online: true, transportDiagCode: 'SERVER_UPGRADE_REQUIRED' }),
  );
  assert.equal(upgrade?.label, '旧版服务端 · 已回退 P2P');
  assert.equal(upgrade?.tone, 'warn');

  // Auto mode while offline (UDP/P2P blocked) MUST surface SSH failure diagnostics instead of null
  const autoOfflineNet = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: false, transportMode: 'auto', transportDiagCode: 'SSH_NETWORK_UNREACHABLE' }),
  );
  assert.equal(autoOfflineNet?.label, 'SSH 通道未连通');
  assert.equal(autoOfflineNet?.tone, 'warn');

  const autoOfflineForward = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: false, transportMode: 'auto', transportDiagCode: 'REMOTE_FORWARD_REJECTED' }),
  );
  assert.equal(autoOfflineForward?.label, 'SSH 端口转发被拒绝');
  assert.equal(autoOfflineForward?.tone, 'warn');

  const autoOfflineBinary = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: false, transportMode: 'auto', transportDiagCode: 'SSH_BINARY_NOT_FOUND' }),
  );
  assert.equal(autoOfflineBinary?.label, '本机未安装 OpenSSH');
  assert.equal(autoOfflineBinary?.tone, 'warn');

  const autoOfflineServer = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: false, transportMode: 'auto', transportDiagCode: 'KEEL_SERVER_NOT_FOUND' }),
  );
  assert.equal(autoOfflineServer?.label, '远端未安装 keel-server');
  assert.equal(autoOfflineServer?.tone, 'warn');

  // Contradictory { online: true, pathKind: 'offline' } must treat node as offline (not "已回退 P2P")
  const contradictoryOffline = formatMeshTransportFallbackBadge(
    makeNode({ pathKind: 'offline', online: true, transportMode: 'AUTO', transportDiagCode: 'SSH_NETWORK_UNREACHABLE' }),
  );
  assert.equal(contradictoryOffline?.label, 'SSH 通道未连通');
  assert.equal(contradictoryOffline?.tone, 'warn');
});

test('formatMeshNetworkChannelSummary never shows P2P 加密直连 when remote nodes run on ssh_direct', () => {
  const self = makeNode({ nodeId: 'self', displayName: 'mac', isSelf: true, pathKind: 'local', rttMs: 0, sshTarget: null, transportMode: undefined });
  const vpsSsh = makeNode({ nodeId: 'vps-demo', displayName: 'vps-demo', pathKind: 'ssh_direct', rttMs: 294 });
  const peerP2p = makeNode({ nodeId: 'win', displayName: 'win', pathKind: 'wan_direct', rttMs: 32, sshTarget: null, transportMode: 'p2p' });
  const peerRelay = makeNode({ nodeId: 'rel', displayName: 'rel', pathKind: 'private_relay', rttMs: 85, sshTarget: null, transportMode: 'p2p' });

  assert.deepEqual(formatMeshNetworkChannelSummary([self, vpsSsh]), {
    label: 'SSH 隧道直连',
    tone: 'ok',
  });
  assert.deepEqual(formatMeshNetworkChannelSummary([self, vpsSsh, peerRelay]), {
    label: 'SSH / 加密中继',
    tone: 'ok',
  });
  assert.deepEqual(formatMeshNetworkChannelSummary([self, vpsSsh, peerP2p]), {
    label: 'SSH / P2P 双通道',
    tone: 'ok',
  });
  assert.deepEqual(formatMeshNetworkChannelSummary([self, peerP2p]), {
    label: 'P2P 加密直连',
    tone: 'ok',
  });
  assert.deepEqual(formatMeshNetworkChannelSummary([self, peerRelay]), {
    label: '加密中继',
    tone: 'accent',
  });
  assert.deepEqual(formatMeshNetworkChannelSummary([self]), {
    label: 'SSH / P2P 双通道',
    tone: 'ok',
  });
});

test('Keel Connect SSH transport, live event sync & pure-SSH enrollment frontend invariants', () => {
  const ipcSrc = fs.readFileSync('src/lib/ipc.ts', 'utf8');
  const localOnlyStart = ipcSrc.indexOf('const LOCAL_ONLY_COMMANDS = new Set([');
  assert.ok(localOnlyStart >= 0, 'LOCAL_ONLY_COMMANDS must exist in src/lib/ipc.ts');
  const localOnlyBlock = ipcSrc.slice(localOnlyStart, ipcSrc.indexOf(']);', localOnlyStart));
  for (const cmd of [
    'mesh_configure_node_transport',
    'mesh_probe_node_transport',
    'mesh_enroll_server_via_ssh',
    'mesh_prebind_server_ssh',
  ]) {
    assert.ok(
      localOnlyBlock.includes(`'${cmd}'`),
      `LOCAL_ONLY_COMMANDS must include ${cmd}`,
    );
  }
  const localEventsStart = ipcSrc.indexOf('const LOCAL_ONLY_EVENTS = new Set([');
  assert.ok(localEventsStart >= 0, 'LOCAL_ONLY_EVENTS must exist in src/lib/ipc.ts');
  const localEventsBlock = ipcSrc.slice(localEventsStart, ipcSrc.indexOf(']);', localEventsStart));
  assert.ok(
    localEventsBlock.includes("'mesh:status_updated'"),
    'LOCAL_ONLY_EVENTS must include mesh:status_updated for real-time SSH/P2P UI updates',
  );

  const meshDisplaySrc = fs.readFileSync('src/lib/meshDisplay.ts', 'utf8');
  assert.ok(
    meshDisplaySrc.includes("case 'ssh_direct':"),
    'meshDisplay.ts must explicitly handle ssh_direct',
  );
  assert.ok(
    meshDisplaySrc.includes("code === 'HOST_KEY_VERIFICATION_FAILED'") &&
      meshDisplaySrc.includes("tone: 'danger'"),
    'meshDisplay.ts must highlight HOST_KEY_VERIFICATION_FAILED with danger tone',
  );

  const meshViewSrc = fs.readFileSync('src/components/MeshView.tsx', 'utf8');
  assert.equal(
    meshViewSrc.includes('<span className="tag ok">P2P 加密直连</span>'),
    false,
    'MeshView header card must not hardcode P2P 加密直连 when nodes use SSH',
  );
  assert.ok(
    meshViewSrc.includes('networkChannelBadge.label'),
    'MeshView header card must render dynamic networkChannelBadge',
  );
  assert.ok(
    meshViewSrc.includes('modeBadge.label'),
    'MeshView node row must distinguish configured transportMode cleanly',
  );
  assert.ok(
    meshViewSrc.includes('className="mesh-ssh-live-strip"'),
    'MeshView SSH drawer must display current effective channel vs configured policy',
  );
  assert.ok(
    meshViewSrc.includes("hostKeyPolicy: node.hostKeyPolicy === 'strict' ? 'strict' : 'accept_new'"),
    'MeshView must default HostKey policy to accept_new (Owner Decision #1)',
  );
  assert.ok(
    meshViewSrc.includes("transportMode: 'auto'"),
    'MeshView pure-SSH enrollment must default transportMode to auto (Owner Decision #2)',
  );
  assert.ok(
    meshViewSrc.includes('纯 SSH 入网（免 UDP）'),
    'MeshView must expose Phase-1 pure-SSH zero-UDP enrollment trigger (Owner Decision #3)',
  );
  assert.ok(
    meshViewSrc.includes('className="mesh-node-ssh-panel"') &&
      meshViewSrc.includes('<CollapseRegion open={isSshOpen}>'),
    'MeshView must disclose per-node SSH controls via inline CollapseRegion',
  );

  const meshSettingsSrc = fs.readFileSync('src/components/settings/MeshSettingsSection.tsx', 'utf8');
  assert.ok(
    meshSettingsSrc.includes("subscribeEvent('mesh:status_updated'"),
    'MeshSettingsSection must subscribe to mesh:status_updated in standalone mode',
  );
  assert.ok(
    meshSettingsSrc.includes('formatMeshNodePathTelemetry') &&
      meshSettingsSrc.includes("pathInfo.category !== 'offline'") &&
      meshSettingsSrc.includes('relayDirtyRef'),
    'MeshSettingsSection must use unified meshDisplay formatter, derive online state from pathInfo, and guard relayDraft',
  );

  const meshCss = fs.readFileSync('src/styles/mesh.css', 'utf8');
  const meshCssWithoutComments = meshCss.replace(/\/\*[\s\S]*?\*\//g, '');
  assert.equal(
    meshCssWithoutComments.includes('!important'),
    false,
    'src/styles/mesh.css must not contain !important rules',
  );
  assert.ok(
    meshCss.includes('.mesh-rtt-pill.danger'),
    'src/styles/mesh.css must define .mesh-rtt-pill.danger token style',
  );

  const appSrc = fs.readFileSync('src/App.tsx', 'utf8');
  assert.ok(
    appSrc.includes("subscribeEvent('mesh:status_updated'"),
    'App.tsx must subscribe to mesh:status_updated so startup SSH Ready transitions immediately update UI',
  );
  assert.ok(
    appSrc.includes('meshChannelSummary={meshChannelSummary}'),
    'App.tsx must pass live meshChannelSummary to TitleBar',
  );
  assert.ok(
    appSrc.includes('commitMeshStatus = useCallback((status: MeshStatusSnapshot, seq: number)') &&
      appSrc.includes('onRefreshMeshStatus={refreshMeshStatusQuiet}'),
    'App.tsx must enforce monotonic seq on commitMeshStatus and share meshStatus with SettingsView',
  );
  for (const prop of [
    'onConfigureNodeTransport={handleConfigureNodeTransport}',
    'onProbeNodeTransport={handleProbeNodeTransport}',
    'onEnrollServerViaSsh={handleEnrollServerViaSsh}',
    'onPrebindServerSsh={handlePrebindServerSsh}',
  ]) {
    assert.ok(appSrc.includes(prop), `App.tsx must wire ${prop} to MeshView`);
  }
});
