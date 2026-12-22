import SwiftUI

struct BotsTabView: View {
    @EnvironmentObject private var store: KeelAppStore

    private var workstationBots: [MobileBotChannel] {
        store.bots.filter { !$0.isRemoteSuperNode }
    }

    private var superNodeBots: [MobileBotChannel] {
        store.bots.filter(\.isRemoteSuperNode)
    }

    private var onlineCount: Int {
        if store.isPreviewMode { return store.bots.count }
        let wsCount = store.workstationOnline ? workstationBots.count : 0
        let snCount = store.gatewayOnline ? superNodeBots.count : 0
        return wsCount + snCount
    }

    var body: some View {
        NavigationStack(path: $store.botsPath) {
            ZStack {
                KeelPalette.grouped.ignoresSafeArea()

                ScrollView {
                    LazyVStack(spacing: 0) {
                        headerRow

                        if !store.isConnectedOrPreview {
                            KeelUnpairedEmptyCard(
                                title: "专职智能体频道",
                                subtitle: "配对后可直接与主力工作站及自托管 SuperNode 上的专职 Bot 进行 1-on-1 流式对话；主力机休眠时仍可直连云端常驻 Bot。",
                                onPairTap: {
                                    store.pendingPairUri = ""
                                    store.showQRScanner = true
                                },
                                onPreviewTap: {
                                    store.enterPreviewMode()
                                }
                            )
                        } else {
                            if !workstationBots.isEmpty {
                                botGroupSection(
                                    title: "主力宿主机 · \(store.displayWorkstationName)",
                                    bots: workstationBots,
                                    nodeOnline: store.isPreviewMode || store.workstationOnline
                                )
                            }

                            if !superNodeBots.isEmpty {
                                botGroupSection(
                                    title: "云端常驻节点 · \(store.displaySuperNodeName)",
                                    bots: superNodeBots,
                                    nodeOnline: store.isPreviewMode || store.gatewayOnline
                                )
                            }

                            if workstationBots.isEmpty && superNodeBots.isEmpty {
                                VStack(spacing: 8) {
                                    Image(systemName: "cpu")
                                        .font(.system(size: 28, weight: .light))
                                        .foregroundStyle(KeelPalette.ink3)
                                    Text("暂无可用专职 Bot")
                                        .font(.system(size: 14, weight: .medium))
                                        .foregroundStyle(KeelPalette.ink2)
                                }
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 52)
                            }
                        }

                        Spacer(minLength: 24)
                    }
                }
                .refreshable {
                    await store.probeMeshStatus(silent: true)
                    await store.refreshBots(silent: false)
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: ChatRouteDestination.self) { dest in
                ChatDetailView(destination: dest)
            }
        }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 8) {
            Text("Bot")
                .font(.system(size: 28, weight: .bold))
                .tracking(-0.5)
                .foregroundStyle(KeelPalette.ink)

            Spacer()

            KeelConnPill(
                text: "\(onlineCount) 在线 · \(store.runningSubagentCount) 运行中",
                isHealthy: onlineCount > 0
            )
        }
        .padding(.horizontal, 18)
        .padding(.top, 8)
        .padding(.bottom, 8)
    }

    private func botGroupSection(title: String, bots: [MobileBotChannel], nodeOnline: Bool) -> some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow(title) {
                if !nodeOnline {
                    KeelStatusChip(text: "离线", tone: .amber, showDot: true)
                }
            }

            KeelInsetGroupCard {
                ForEach(Array(bots.enumerated()), id: \.element.id) { idx, bot in
                    if idx > 0 {
                        Divider()
                            .overlay(KeelPalette.sep)
                            .padding(.leading, 58)
                    }
                    NavigationLink(value: routeForBot(bot)) {
                        BotChannelRowView(bot: bot, nodeOnline: nodeOnline)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    private func routeForBot(_ bot: MobileBotChannel) -> ChatRouteDestination {
        let hostName = bot.hostNodeName.isEmpty
            ? (bot.isRemoteSuperNode ? store.displaySuperNodeName : store.displayWorkstationName)
            : bot.hostNodeName
        return ChatRouteDestination(
            threadId: bot.threadId,
            title: bot.name,
            subtitle: "\(bot.handle) · \(hostName)",
            backLabel: "Bot",
            engine: bot.engine,
            agentHandle: bot.handle,
            isBot: true,
            isRemoteSuperNode: bot.isRemoteSuperNode,
            firewall: false,
            firewallLocked: false
        )
    }
}

private struct BotChannelRowView: View {
    let bot: MobileBotChannel
    let nodeOnline: Bool

    private var nodeTagText: String {
        if !bot.hostNodeName.isEmpty { return bot.hostNodeName }
        return bot.isRemoteSuperNode ? "supernode" : "workstation"
    }

    var body: some View {
        HStack(spacing: 11) {
            botAvatar

            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .center, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Text(bot.name)
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(KeelPalette.ink)
                            .lineLimit(1)

                        Text(bot.handle)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(KeelPalette.ink3)
                            .lineLimit(1)
                    }

                    Spacer(minLength: 4)

                    Text(nodeTagText)
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                        .foregroundStyle(bot.isRemoteSuperNode ? KeelPalette.sigGreenText : KeelPalette.ink3)
                        .padding(.horizontal, 5.5)
                        .padding(.vertical, 2)
                        .background(
                            RoundedRectangle(cornerRadius: 5, style: .continuous)
                                .fill(bot.isRemoteSuperNode ? KeelPalette.sigGreenTint : KeelPalette.grouped)
                                .overlay(
                                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                                        .strokeBorder(bot.isRemoteSuperNode ? Color.clear : KeelPalette.sep, lineWidth: 0.5)
                                )
                        )
                        .lineLimit(1)
                }

                HStack(spacing: 8) {
                    Text(bot.lastActivitySnippet.isEmpty ? "点击开始 1-on-1 对话" : bot.lastActivitySnippet)
                        .font(.system(size: 12))
                        .foregroundStyle(KeelPalette.ink2)
                        .lineLimit(1)

                    Spacer(minLength: 4)

                    if bot.pendingDecisionCount > 0 {
                        KeelStatusChip(text: "\(bot.pendingDecisionCount) 待拍板", tone: .amber, showDot: true)
                    } else if bot.runningSubagentCount > 0 {
                        KeelStatusChip(text: "\(bot.runningSubagentCount) 运行中", tone: .blue, showDot: true, pulseDot: true)
                    } else if bot.isRunning {
                        KeelStatusChip(text: "运行中", tone: .blue, showDot: true, pulseDot: true)
                    } else {
                        Text(KeelTimeFormat.relativeLabel(from: bot.updatedAt))
                            .font(.system(size: 11.5))
                            .monospacedDigit()
                            .foregroundStyle(KeelPalette.ink3)
                    }
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9.5)
        .frame(minHeight: 60)
        .contentShape(Rectangle())
    }

    private var botAvatar: some View {
        ZStack(alignment: .bottomTrailing) {
            ZStack {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(bot.isChief ? KeelPalette.ctaBg : KeelPalette.recessed)
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(bot.isChief ? Color.clear : KeelPalette.sep, lineWidth: 0.5)
                    )

                if bot.isChief {
                    KeelKMark(size: 14, lineWidth: 2.0)
                        .foregroundStyle(KeelPalette.ctaInk)
                } else {
                    Text(bot.badge)
                        .font(.system(size: 13, weight: .bold))
                        .foregroundStyle(KeelPalette.ink)
                }
            }
            .frame(width: 34, height: 34)

            Circle()
                .fill(nodeOnline ? KeelPalette.sigGreen : KeelPalette.ink3)
                .frame(width: 9, height: 9)
                .overlay(Circle().stroke(KeelPalette.elevated, lineWidth: 2))
                .offset(x: 2, y: 2)
        }
    }
}
