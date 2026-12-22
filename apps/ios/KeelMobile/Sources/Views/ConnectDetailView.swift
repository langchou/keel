import SwiftUI

struct ConnectDetailView: View {
    @EnvironmentObject private var store: KeelAppStore
    @State private var showUnpairConfirm = false

    private var latencyText: String {
        store.gatewayLatencyMs.map { "\($0)ms" } ?? "--"
    }

    var body: some View {
        ZStack {
            KeelPalette.grouped.ignoresSafeArea()

            ScrollView {
                LazyVStack(spacing: 0) {
                    onlineNodesSection
                    pairingSection
                    dataBoundarySection
                    Spacer(minLength: 28)
                }
                .padding(.top, 8)
            }
        }
        .navigationTitle("连接与节点")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    Task {
                        await store.probeMeshStatus(silent: false)
                        await store.refreshInnerTopology(silent: true)
                    }
                } label: {
                    if store.isProbingLatency {
                        ProgressView().controlSize(.small)
                    } else {
                        Text("测速")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(KeelPalette.ink)
                            .padding(.horizontal, 11)
                            .frame(height: 30)
                            .background(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                            )
                    }
                }
                .buttonStyle(.plain)
                .disabled(store.isProbingLatency || !store.isConnectedOrPreview)
            }
        }
        .confirmationDialog("确认断开当前配对？", isPresented: $showUnpairConfirm, titleVisibility: .visible) {
            Button("断开并清除本地缓存", role: .destructive) {
                store.disconnectAndUnpair()
            }
            Button("取消", role: .cancel) {}
        } message: {
            Text("断开后将从 Keychain 删除当前 CertBundle 凭证并清空全部防火墙内存缓存，可随时扫码重新配对。")
        }
    }

    // MARK: - Section 1: Online Nodes

    private var onlineNodesSection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("在线节点")

            KeelInsetGroupCard {
                nodeRow(
                    icon: "laptopcomputer",
                    tone: store.workstationOnline ? .green : .amber,
                    title: store.displayWorkstationName,
                    subtitle: store.workstationOnline ? "主力宿主机 · 经反向桥接在线" : "主力宿主机 · 离线（休眠或桥接中断）",
                    monoSubtitle: false,
                    statusText: store.workstationOnline ? "在线" : "离线",
                    isHealthy: store.workstationOnline
                )

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                nodeRow(
                    icon: "server.rack",
                    tone: store.gatewayOnline ? .green : .amber,
                    title: store.displaySuperNodeName,
                    subtitle: "HTTPS → WSS 直连 · \(latencyText)",
                    monoSubtitle: true,
                    statusText: store.gatewayOnline ? "已直连" : "未连接",
                    isHealthy: store.gatewayOnline
                )

                if let profile = store.pairedProfile {
                    Divider().overlay(KeelPalette.sep).padding(.leading, 56)
                    ConnectSeqCursorRow(seqBox: store.liveTurnStore.seqBox, sasCode: profile.sasCode)
                }

                if let topo = store.innerTopology, !topo.nodes.isEmpty {
                    ForEach(topo.nodes) { node in
                        Divider().overlay(KeelPalette.sep).padding(.leading, 56)
                        nodeRow(
                            icon: node.role.lowercased() == "mobile" ? "iphone" : "network",
                            tone: node.online ? .green : .neutral,
                            title: node.displayName,
                            subtitle: "\(node.role) · \(node.platform)" + (node.rttMs.map { " · \($0)ms" } ?? ""),
                            monoSubtitle: true,
                            statusText: node.online ? "在线" : "离线",
                            isHealthy: node.online
                        )
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    private func nodeRow(
        icon: String,
        tone: KeelSettingsIconTone,
        title: String,
        subtitle: String,
        monoSubtitle: Bool,
        statusText: String,
        isHealthy: Bool
    ) -> some View {
        HStack(spacing: 11) {
            KeelSettingsIconBox(systemName: icon, tone: tone)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(KeelPalette.ink)
                Text(subtitle)
                    .font(monoSubtitle ? .system(size: 11.5, design: .monospaced) : .system(size: 11.5))
                    .foregroundStyle(KeelPalette.ink2)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            HStack(spacing: 4.5) {
                KeelPulseDot(color: isHealthy ? KeelPalette.sigGreen : KeelPalette.sigAmber)
                Text(statusText)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(isHealthy ? KeelPalette.sigGreenText : KeelPalette.sigAmberText)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(minHeight: 54)
    }

    // MARK: - Section 2: Device Pairing

    private var pairingSection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("设备配对")

            KeelInsetGroupCard {
                Button {
                    store.pendingPairUri = ""
                    store.showQRScanner = true
                } label: {
                    HStack(spacing: 11) {
                        KeelSettingsIconBox(systemName: "qrcode.viewfinder", tone: .neutral)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(store.pairedProfile == nil ? "扫码或粘贴链接配对" : "扫码重新配对")
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(KeelPalette.ink)
                            Text("NodeRole::Mobile · X25519 E2EE")
                                .font(.system(size: 11.5, design: .monospaced))
                                .foregroundStyle(KeelPalette.ink2)
                        }
                        Spacer()
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(KeelPalette.ink3)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .frame(minHeight: 54)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if store.pairedProfile != nil {
                    Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                    Button {
                        showUnpairConfirm = true
                    } label: {
                        HStack(spacing: 11) {
                            KeelSettingsIconBox(systemName: "link.badge.plus", tone: .neutral)
                            Text("断开当前工作站配对")
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(KeelPalette.sigRedText)
                            Spacer()
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .frame(minHeight: 50)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    // MARK: - Section 3: Data Boundary & Firewall

    private var dataBoundarySection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("数据边界")

            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 9) {
                    KeelSettingsIconBox(systemName: "checkmark.shield", tone: .neutral)
                    Text("公司防火墙仓库 · 仅限本机")
                        .font(.system(size: 13.5, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink)
                }

                Text("标记为 firewall: true 的受保护仓库源码、文件树与 Git Diff 在宿主机硬拦截；自托管 SuperNode 仅盲转 ChaCha20-Poly1305 密文帧，零明文落盘。")
                    .font(.system(size: 12.5))
                    .lineSpacing(3)
                    .foregroundStyle(KeelPalette.ink2)

                Divider().overlay(KeelPalette.sep)

                HStack {
                    Text("移动策略 · 受保护仓库")
                    Spacer()
                    Text("\(store.firewallPolicyDisplayLabel) · \(store.innerTopology?.firewallRepoCount ?? store.projectGroups.filter(\.firewall).count) 个")
                }
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(KeelPalette.ink3)

                HStack {
                    Text("硬禁权限")
                    Spacer()
                    Text("Exec · DesktopControl · MeshAdmin")
                }
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(KeelPalette.ink3)
            }
            .padding(14)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(KeelPalette.elevated)
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                    )
            )
            .padding(.horizontal, 16)
        }
    }
}

/// Isolated leaf @Observable view so 60Hz `lastAppliedSeq` ticks never re-render ConnectDetailView's root body.
private struct ConnectSeqCursorRow: View {
    let seqBox: KeelSeqCursorBox
    let sasCode: String

    var body: some View {
        HStack(spacing: 11) {
            KeelSettingsIconBox(systemName: "arrow.triangle.2.circlepath", tone: .blue)
            VStack(alignment: .leading, spacing: 2) {
                Text("实时事件游标 (since_seq)")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(KeelPalette.ink)
                Text("seq #\(seqBox.lastAppliedSeq) · 核对码 \(sasCode)")
                    .font(.system(size: 11.5, design: .monospaced))
                    .foregroundStyle(KeelPalette.ink2)
            }
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }
}
