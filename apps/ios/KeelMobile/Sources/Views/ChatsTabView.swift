import SwiftUI

struct ChatsTabView: View {
    @EnvironmentObject private var store: KeelAppStore

    @State private var searchText = ""
    @State private var showCreateThreadSheet = false

    private var filteredProjects: [MobileProjectGroup] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return store.projectGroups }
        return store.projectGroups.compactMap { group in
            if group.repoName.lowercased().contains(query) {
                return group
            }
            let matchingThreads = group.threads.filter {
                $0.title.lowercased().contains(query)
                    || $0.snippet.lowercased().contains(query)
                    || ($0.branch?.lowercased().contains(query) ?? false)
            }
            guard !matchingThreads.isEmpty else { return nil }
            var copy = group
            copy.threads = matchingThreads
            return copy
        }
    }

    private var filteredFreeSpace: [MobileThreadSummary] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return store.freeSpaceThreads }
        return store.freeSpaceThreads.filter {
            $0.title.lowercased().contains(query) || $0.snippet.lowercased().contains(query)
        }
    }

    var body: some View {
        NavigationStack(path: $store.chatsPath) {
            ZStack {
                KeelPalette.grouped.ignoresSafeArea()

                ScrollView {
                    LazyVStack(spacing: 0) {
                        headerRow
                        searchBarRow

                        if !store.isConnectedOrPreview {
                            KeelUnpairedEmptyCard(
                                title: "连接自托管 Keel 工作站",
                                subtitle: "扫描桌面端生成的一次性配对二维码，即可经端到端加密通道随时收发指令、审批拍板与查看子任务进度。",
                                onPairTap: {
                                    store.pendingPairUri = ""
                                    store.showQRScanner = true
                                },
                                onPreviewTap: {
                                    store.enterPreviewMode()
                                }
                            )
                        } else if filteredProjects.isEmpty && filteredFreeSpace.isEmpty {
                            emptySearchState
                        } else {
                            ForEach(filteredProjects) { group in
                                projectSection(group)
                            }

                            if !filteredFreeSpace.isEmpty {
                                freeSpaceSection
                            }
                        }

                        Spacer(minLength: 24)
                    }
                }
                .refreshable {
                    await store.refreshWorkspaceThreads(silent: false)
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: ChatRouteDestination.self) { dest in
                ChatDetailView(destination: dest)
            }
            .sheet(isPresented: $showCreateThreadSheet) {
                CreateWorkspaceThreadSheet { createdRoute in
                    store.chatsPath.append(createdRoute)
                }
                .environmentObject(store)
                .presentationDetents([.medium])
                .presentationDragIndicator(.visible)
            }
        }
    }

    // MARK: - Large Header & Search Bar

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 8) {
            Text("对话")
                .font(.system(size: 28, weight: .bold))
                .tracking(-0.5)
                .foregroundStyle(KeelPalette.ink)

            Spacer()

            Button {
                store.selectedTab = .settings
                store.showConnectDetail = true
            } label: {
                KeelConnPill(text: store.statusPillText, isHealthy: store.isStatusHealthy)
            }
            .buttonStyle(.plain)

            Button {
                if store.isConnectedOrPreview {
                    showCreateThreadSheet = true
                } else {
                    store.showQRScanner = true
                }
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(KeelPalette.ink)
                    .frame(width: 40, height: 40)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("新建对话")
        }
        .padding(.horizontal, 18)
        .padding(.top, 8)
        .padding(.bottom, 8)
    }

    private var searchBarRow: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(KeelPalette.ink3)

            TextField("搜索项目对话或自由空间…", text: $searchText)
                .font(.system(size: 14))
                .foregroundStyle(KeelPalette.ink)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled(true)

            if !searchText.isEmpty {
                Button {
                    searchText = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(KeelPalette.ink3)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("清空搜索")
            }
        }
        .padding(.horizontal, 11)
        .frame(height: 36)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(KeelPalette.recessed)
        )
        .padding(.horizontal, 16)
        .padding(.bottom, 6)
    }

    // MARK: - Project & Free Space Sections

    private func projectSection(_ group: MobileProjectGroup) -> some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("项目 · \(group.repoName)", systemImage: "folder") {
                if group.firewall {
                    KeelFirewallMicroPill()
                }
            }

            KeelInsetGroupCard {
                if group.threads.isEmpty {
                    HStack {
                        Text("暂无对话")
                            .font(.system(size: 13))
                            .foregroundStyle(KeelPalette.ink3)
                        Spacer()
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                } else {
                    ForEach(Array(group.threads.enumerated()), id: \.element.id) { idx, thread in
                        if idx > 0 {
                            Divider()
                                .overlay(KeelPalette.sep)
                                .padding(.leading, 14)
                        }
                        NavigationLink(value: routeForProjectThread(group: group, thread: thread)) {
                            ConversationRowView(thread: thread)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    private var freeSpaceSection: some View {
        VStack(spacing: 0) {
            KeelSectionHeaderRow("自由空间", systemImage: "sparkle")

            KeelInsetGroupCard {
                ForEach(Array(filteredFreeSpace.enumerated()), id: \.element.id) { idx, thread in
                    if idx > 0 {
                        Divider()
                            .overlay(KeelPalette.sep)
                            .padding(.leading, 14)
                    }
                    NavigationLink(value: routeForFreeSpaceThread(thread: thread)) {
                        ConversationRowView(thread: thread)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 6)
        }
    }

    private var emptySearchState: some View {
        VStack(spacing: 8) {
            Image(systemName: "bubble.left.and.bubble.right")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(KeelPalette.ink3)
            Text(searchText.isEmpty ? "暂无会话" : "未找到匹配的对话")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(KeelPalette.ink2)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 52)
    }

    private func routeForProjectThread(group: MobileProjectGroup, thread: MobileThreadSummary) -> ChatRouteDestination {
        let isFirewall = group.firewall || thread.firewall
        let sub = isFirewall
            ? "\(group.repoName) · 防火墙隔离"
            : "\(group.repoName) · \(thread.branch ?? "main")"
        return ChatRouteDestination(
            threadId: thread.id,
            title: thread.title,
            subtitle: sub,
            backLabel: "对话",
            engine: thread.engine,
            agentHandle: nil,
            isBot: false,
            isRemoteSuperNode: false,
            firewall: isFirewall,
            firewallLocked: thread.firewallLocked || (isFirewall && group.firewallMobilePolicy == "metadata_only")
        )
    }

    private func routeForFreeSpaceThread(thread: MobileThreadSummary) -> ChatRouteDestination {
        ChatRouteDestination(
            threadId: thread.id,
            title: thread.title,
            subtitle: "自由空间 · 无仓库绑定",
            backLabel: "对话",
            engine: thread.engine,
            agentHandle: nil,
            isBot: false,
            isRemoteSuperNode: false,
            firewall: false,
            firewallLocked: false
        )
    }
}

// MARK: - Conversation List Row

private struct ConversationRowView: View {
    let thread: MobileThreadSummary

    var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 4.5) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(thread.title)
                        .font(.system(size: 14.5, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink)
                        .lineLimit(1)

                    Spacer(minLength: 4)

                    Text(KeelTimeFormat.relativeLabel(from: thread.updatedAt))
                        .font(.system(size: 11.5))
                        .monospacedDigit()
                        .foregroundStyle(KeelPalette.ink3)
                }

                HStack(spacing: 8) {
                    Text(thread.snippet.isEmpty ? "点击查看会话详情" : thread.snippet)
                        .font(.system(size: 12.5))
                        .foregroundStyle(KeelPalette.ink2)
                        .lineLimit(1)

                    Spacer(minLength: 4)

                    statusBadge
                }

                if let branch = thread.branch, !branch.isEmpty {
                    HStack(spacing: 6) {
                        KeelMetaTag(text: branch)
                        if thread.firewallLocked {
                            KeelMetaTag(text: "仅限本机")
                        }
                    }
                    .padding(.top, 1)
                }
            }

            Image(systemName: "chevron.right")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(KeelPalette.ink3)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 11)
        .frame(minHeight: 54)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private var statusBadge: some View {
        if thread.runningSubagentCount > 0 {
            KeelStatusChip(text: "\(thread.runningSubagentCount) 运行中", tone: .blue, showDot: true, pulseDot: true)
        } else if thread.isRunning {
            KeelStatusChip(text: "运行中", tone: .blue, showDot: true, pulseDot: true)
        } else if thread.pendingDecisionCount > 0 || thread.status.lowercased() == "waiting" || thread.status.lowercased() == "decision" {
            KeelStatusChip(text: "待拍板", tone: .amber, showDot: true, pulseDot: false)
        }
    }
}

// MARK: - Create Thread Sheet

private struct CreateWorkspaceThreadSheet: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    let onCreated: (ChatRouteDestination) -> Void

    @State private var selectedRepoId: String = ""
    @State private var title: String = ""
    @State private var engine: KeelEngineId = .agy
    @State private var isCreating = false
    @State private var createError: String?

    private var availableRepos: [MobileProjectGroup] {
        store.projectGroups.filter { !($0.firewall && $0.firewallMobilePolicy == "metadata_only") }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("归属空间") {
                    Picker("空间", selection: $selectedRepoId) {
                        Text("自由空间（无仓库绑定）").tag("")
                        ForEach(availableRepos) { repo in
                            Text("项目 · \(repo.repoName)").tag(repo.repoId)
                        }
                    }
                }

                Section("会话标题与引擎") {
                    TextField("输入会话主题（可选）", text: $title)
                    Picker("执行引擎", selection: $engine) {
                        ForEach(KeelEngineId.allCases) { eng in
                            Text("\(eng.displayName) (\(eng.rawValue))").tag(eng)
                        }
                    }
                }

                if let err = createError, !err.isEmpty {
                    Section {
                        Text(err)
                            .font(.footnote)
                            .foregroundStyle(KeelPalette.sigRedText)
                    }
                }
            }
            .navigationTitle("新建对话")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("创建") {
                        isCreating = true
                        createError = nil
                        Task {
                            let repoParam: String? = selectedRepoId.isEmpty ? nil : selectedRepoId
                            let created = await store.createWorkspaceThread(repoId: repoParam, title: title, engine: engine)
                            isCreating = false
                            if let created {
                                dismiss()
                                onCreated(created)
                            } else {
                                createError = store.bannerError ?? "新建对话失败，请检查工作站连接状态"
                            }
                        }
                    }
                    .disabled(isCreating)
                }
            }
        }
    }
}
