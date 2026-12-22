import SwiftUI

struct SettingsTabView: View {
    @EnvironmentObject private var store: KeelAppStore

    @State private var showBarkConfigSheet = false
    @State private var showApnsInfoAlert = false
    @State private var showSideStoreSheet = false
    @State private var showAboutSheet = false

    private var appVersionText: String {
        let shortVer = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.4.25"
        let buildVer = Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "25"
        return "v\(shortVer) (\(buildVer))"
    }

    var body: some View {
        NavigationStack {
            ZStack {
                KeelPalette.grouped.ignoresSafeArea()

                ScrollView {
                    LazyVStack(spacing: 0) {
                        headerRow

                        connectSection
                        pushSection
                        sideloadAndFirewallSection
                        appearanceAndAboutSection

                        Spacer(minLength: 24)
                    }
                }
                .refreshable {
                    await store.probeMeshStatus(silent: true)
                    await store.refreshInnerTopology(silent: true)
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(isPresented: $store.showConnectDetail) {
                ConnectDetailView()
            }
            .sheet(isPresented: $showBarkConfigSheet) {
                BarkConfigSheet()
                    .environmentObject(store)
                    .presentationDetents([.medium])
                    .presentationDragIndicator(.visible)
            }
            .sheet(isPresented: $showSideStoreSheet) {
                SideStoreResignGuideSheet()
                    .environmentObject(store)
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
            }
            .sheet(isPresented: $showAboutSheet) {
                AboutAndSourceSheet(appVersionText: appVersionText)
                    .environmentObject(store)
                    .presentationDetents([.medium])
                    .presentationDragIndicator(.visible)
            }
            .alert("原生 APNs 推送（预留）", isPresented: $showApnsInfoAlert) {
                Button("知道了", role: .cancel) {}
            } message: {
                Text(store.apnsPlaceholder.detailNotice)
            }
        }
    }

    private var headerRow: some View {
        HStack {
            Text("设置")
                .font(.system(size: 28, weight: .bold))
                .tracking(-0.5)
                .foregroundStyle(KeelPalette.ink)
            Spacer()
        }
        .padding(.horizontal, 18)
        .padding(.top, 8)
        .padding(.bottom, 6)
    }

    // MARK: - Group 1: Keel Connect

    private var connectSection: some View {
        let latencyText = store.gatewayLatencyMs.map { "\($0)ms" } ?? "--"
        let summarySub = store.isConnectedOrPreview
            ? "\(store.onlineNodeCount) 节点在线 · HTTPS/WSS \(latencyText)"
            : "尚未配对 · 点击扫码或粘贴链接"

        return VStack(spacing: 0) {
            KeelSectionHeaderRow("连接与节点 · Keel Connect")

            KeelInsetGroupCard {
                Button {
                    store.showConnectDetail = true
                } label: {
                    SettingsRowContent(
                        icon: "dot.radiowaves.left.and.right",
                        tone: store.isStatusHealthy ? .green : .amber,
                        title: "节点状态汇总",
                        subtitle: summarySub,
                        monoSubtitle: store.isConnectedOrPreview
                    ) {
                        HStack(spacing: 5) {
                            HStack(spacing: 4.5) {
                                KeelPulseDot(color: store.isStatusHealthy ? KeelPalette.sigGreen : KeelPalette.sigAmber)
                                Text(store.isConnectedOrPreview ? (store.isStatusHealthy ? "正常" : "离线") : "未配对")
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(store.isStatusHealthy ? KeelPalette.sigGreenText : KeelPalette.sigAmberText)
                            }
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                Button {
                    store.showConnectDetail = true
                } label: {
                    SettingsRowContent(
                        icon: "laptopcomputer",
                        tone: .neutral,
                        title: store.displayWorkstationName,
                        subtitle: store.workstationOnline ? "主力宿主机 · 经网关反向桥接在线" : "主力宿主机 · 当前离线（休眠或未桥接）"
                    ) {
                        HStack(spacing: 5) {
                            Text(store.workstationOnline ? "在线" : "离线")
                                .font(.system(size: 12, weight: .medium))
                                .foregroundStyle(store.workstationOnline ? KeelPalette.sigGreenText : KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                Button {
                    store.showConnectDetail = true
                } label: {
                    SettingsRowContent(
                        icon: "server.rack",
                        tone: .neutral,
                        title: store.displaySuperNodeName,
                        subtitle: "HTTPS → WSS · \(latencyText)",
                        monoSubtitle: true
                    ) {
                        HStack(spacing: 5) {
                            Text("测速 / 配对")
                                .font(.system(size: 12))
                                .foregroundStyle(KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    // MARK: - Group 2: Lock-Screen Dual Push Channels

    private var pushSection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("锁屏推送与通知")

            KeelInsetGroupCard {
                HStack(spacing: 11) {
                    Button {
                        showBarkConfigSheet = true
                    } label: {
                        HStack(spacing: 11) {
                            KeelSettingsIconBox(systemName: "bell", tone: .blue)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(store.barkPushProvider.displayName)
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(KeelPalette.ink)
                                Text(store.barkEndpointUrl.isEmpty ? store.barkPushProvider.subtitle : "已配置自托管地址 · 点击编辑或测试")
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(KeelPalette.ink2)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 4)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)

                    Toggle("", isOn: $store.barkEnabled)
                        .labelsHidden()
                        .tint(KeelPalette.sigSwitchOn)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .frame(minHeight: 52)

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                Button {
                    showApnsInfoAlert = true
                } label: {
                    SettingsRowContent(
                        icon: "icloud",
                        tone: .neutral,
                        title: store.apnsPlaceholder.displayName,
                        subtitle: store.apnsPlaceholder.subtitle
                    ) {
                        HStack(spacing: 5) {
                            Text("预留")
                                .font(.system(size: 12))
                                .foregroundStyle(KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    // MARK: - Group 3: Sideload & Firewall Security

    private var sideloadAndFirewallSection: some View {
        let resign = store.sideStoreStatus
        return VStack(spacing: 0) {
            KeelSectionHeaderRow("侧载与防火墙安全")

            KeelInsetGroupCard {
                Button {
                    showSideStoreSheet = true
                } label: {
                    SettingsRowContent(
                        icon: "doc.badge.clock",
                        tone: .amber,
                        title: "SideStore 7 天循环自签",
                        subtitle: "剩余 \(resign.daysRemaining) 天 · Wi-Fi 下自动续签"
                    ) {
                        HStack(spacing: 5) {
                            Text(resign.expiryMonthDay)
                                .font(.system(size: 12))
                                .monospacedDigit()
                                .foregroundStyle(resign.isExpiringSoon ? KeelPalette.sigAmberText : KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                Button {
                    store.showConnectDetail = true
                } label: {
                    SettingsRowContent(
                        icon: "checkmark.shield",
                        tone: .neutral,
                        title: "公司防火墙仓库策略",
                        subtitle: "firewall: true 源码仅限本机，硬禁 Exec"
                    ) {
                        HStack(spacing: 5) {
                            Text(store.firewallPolicyDisplayLabel)
                                .font(.system(size: 12))
                                .foregroundStyle(KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    // MARK: - Group 4: Appearance & About

    private var appearanceAndAboutSection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("外观与关于")

            KeelInsetGroupCard {
                Menu {
                    ForEach(KeelAppearanceMode.allCases) { mode in
                        Button {
                            store.appearanceMode = mode
                        } label: {
                            if store.appearanceMode == mode {
                                Label(mode.label, systemImage: "checkmark")
                            } else {
                                Text(mode.label)
                            }
                        }
                    }
                } label: {
                    SettingsRowContent(
                        icon: "circle.lefthalf.filled",
                        tone: .neutral,
                        title: "外观模式",
                        subtitle: nil
                    ) {
                        HStack(spacing: 5) {
                            Text(store.appearanceMode.label)
                                .font(.system(size: 12))
                                .foregroundStyle(KeelPalette.ink3)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink3)
                        }
                    }
                }
                .buttonStyle(.plain)

                Divider().overlay(KeelPalette.sep).padding(.leading, 56)

                Button {
                    showAboutSheet = true
                } label: {
                    SettingsRowContent(
                        icon: "info.circle",
                        tone: .neutral,
                        title: "版本与更新源",
                        subtitle: "\(appVersionText) · SideStore 私有源",
                        monoSubtitle: true
                    ) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(KeelPalette.ink3)
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 12)
        }
    }
}

// MARK: - Reusable Settings Row Layout

private struct SettingsRowContent<Trailing: View>: View {
    let icon: String
    let tone: KeelSettingsIconTone
    let title: String
    let subtitle: String?
    var monoSubtitle: Bool = false
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack(spacing: 11) {
            KeelSettingsIconBox(systemName: icon, tone: tone)

            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(KeelPalette.ink)
                    .lineLimit(1)

                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(monoSubtitle ? .system(size: 11.5, design: .monospaced) : .system(size: 11.5))
                        .foregroundStyle(KeelPalette.ink2)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            trailing
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .frame(minHeight: 52)
        .contentShape(Rectangle())
    }
}

// MARK: - Bark Configuration Sheet

private struct BarkConfigSheet: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    @State private var endpointInput = ""
    @State private var isTesting = false
    @State private var inlineFeedback: String?
    @State private var inlineFeedbackIsError = false

    var body: some View {
        NavigationStack {
            Form {
                Section("自托管 Bark 推送地址") {
                    TextField("https://bark.example.com/<device-key>", text: $endpointInput)
                        .font(.footnote.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled(true)
                        .keyboardType(.URL)
                }

                if let feedback = inlineFeedback, !feedback.isEmpty {
                    Section {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: inlineFeedbackIsError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundStyle(inlineFeedbackIsError ? KeelPalette.sigRedText : KeelPalette.sigGreenText)
                                .padding(.top, 1.5)
                            Text(feedback)
                                .font(.footnote)
                                .foregroundStyle(inlineFeedbackIsError ? KeelPalette.sigRedText : KeelPalette.sigGreenText)
                        }
                    }
                }

                Section {
                    Button {
                        store.updateBarkEndpoint(endpointInput)
                        inlineFeedbackIsError = (store.bannerError != nil)
                        inlineFeedback = store.bannerError ?? store.bannerInfo
                    } label: {
                        Text("保存至 Keychain")
                    }

                    Button {
                        isTesting = true
                        inlineFeedback = nil
                        Task {
                            do {
                                try await SelfHostedBarkPushProvider.sendBlindTestPush(
                                    to: endpointInput,
                                    hostLabel: store.displayWorkstationName
                                )
                                let okMsg = "盲推测试已发送，点击锁屏通知可验证 keel:// 深链"
                                inlineFeedbackIsError = false
                                inlineFeedback = okMsg
                                store.bannerInfo = okMsg
                            } catch {
                                inlineFeedbackIsError = true
                                inlineFeedback = error.localizedDescription
                                store.bannerError = error.localizedDescription
                            }
                            isTesting = false
                        }
                    } label: {
                        HStack {
                            Text("发送脱敏盲推测试")
                            Spacer()
                            if isTesting { ProgressView().controlSize(.small) }
                        }
                    }
                    .disabled(isTesting || endpointInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                } footer: {
                    Text("盲推报文绝不含源码、提示词或题干内容，仅携带脱敏主机名与 keel://todo/<seq> 深链，地址保存在本机 Keychain 中。")
                }
            }
            .navigationTitle("自托管 Bark 盲推")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") { dismiss() }
                }
            }
            .onAppear {
                endpointInput = store.barkEndpointUrl
            }
        }
    }
}

// MARK: - SideStore 7-Day Resign Tracker & Loon Guide Sheet

private struct SideStoreResignGuideSheet: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section("7 天签名倒计时") {
                    LabeledContent("预计到期日期", value: store.sideStoreStatus.expiryMonthDay)
                    LabeledContent("剩余可用天数", value: "\(store.sideStoreStatus.daysRemaining) 天")
                    Button("刚刚已完成 SideStore 续签（重置 7 天）") {
                        store.recordSideStoreResignedNow()
                    }
                }

                Section("Loon 共存免电脑自动续签步骤") {
                    Text("1. 快捷指令使用系统「设定 VPN」先关闭 Loon 按需连接并断开 Loon。")
                    Text("2. 连接 LocalDevVPN 或 WireGuard (SideStore 环回隧道)。")
                    Text("3. 调用 SideStore 原生动作「Refresh All Apps」（关闭运行时显示）。")
                    Text("4. 断开环回隧道并重新连接 Loon，另设 5 分钟后兜底恢复自动化。")
                }
                .font(.footnote)
                .foregroundStyle(KeelPalette.ink2)

                Section("侧载合规基线") {
                    LabeledContent("内嵌动态框架", value: "0 (.framework / .dylib)")
                    LabeledContent("扩展数量 (.appex)", value: "0（仅占 1 免费 App ID）")
                    LabeledContent("Keychain 保留策略", value: "免 AccessGroup，重签零丢失")
                }
                .font(.footnote)
            }
            .navigationTitle("SideStore 循环自签")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
        }
    }
}

// MARK: - About, Bundle Diagnostics & Source URL Sheet

private struct AboutAndSourceSheet: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    let appVersionText: String

    /// Dynamically reads Bundle ID at runtime (never hardcoded, SideStore appends `.TEAMID`).
    private var runtimeBundleId: String {
        Bundle.main.bundleIdentifier ?? "unknown"
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("客户端信息") {
                    LabeledContent("版本", value: appVersionText)
                    LabeledContent("运行时 Bundle ID", value: runtimeBundleId)
                    LabeledContent("加密套件", value: "Ed25519 + X25519 + ChaChaPoly")
                    if let nodeId = store.identity?.mobileNodeId {
                        LabeledContent("本机 NodeId", value: "\(nodeId.prefix(10))…\(nodeId.suffix(6))")
                    }
                }

                Section("SideStore 自托管更新源") {
                    TextField("https://releases.example.com/keel-ios/source.json", text: $store.sideStoreSourceUrl)
                        .font(.footnote.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled(true)
                        .keyboardType(.URL)

                    if let subscribeUrl = Self.sideStoreSubscribeURL(for: store.sideStoreSourceUrl) {
                        Link("在 SideStore 中订阅此更新源", destination: subscribeUrl)
                    }
                }

                Section("离线演示预览") {
                    if store.isPreviewMode {
                        Button("退出离线交互预览", role: .destructive) {
                            store.disconnectAndUnpair()
                            dismiss()
                        }
                    } else if store.pairedProfile == nil {
                        Button("载入离线交互预览模式") {
                            store.enterPreviewMode()
                            dismiss()
                        }
                    }
                }
            }
            .navigationTitle("版本与更新源")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
        }
    }

    private static let strictQueryValueAllowed: CharacterSet = {
        var allowed = CharacterSet.urlQueryAllowed
        allowed.remove(charactersIn: "&=+#")
        return allowed
    }()

    private static func sideStoreSubscribeURL(for raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let encoded = trimmed.addingPercentEncoding(withAllowedCharacters: strictQueryValueAllowed)
        else { return nil }
        return URL(string: "sidestore://source?url=\(encoded)")
    }
}
