import SwiftUI

struct WorkTabView: View {
    @EnvironmentObject private var store: KeelAppStore
    @State private var showCreateTodoSheet = false

    private var pendingTodos: [MobileBotTodoSummary] {
        store.todos.filter(\.isPendingDecision)
    }

    private var activeTodos: [MobileBotTodoSummary] {
        store.todos.filter { !$0.isPendingDecision && !$0.isDone }
    }

    private var doneTodos: [MobileBotTodoSummary] {
        store.todos.filter(\.isDone)
    }

    private var visibleTodos: [MobileBotTodoSummary] {
        switch store.todoFilter {
        case .pending: return pendingTodos
        case .active: return activeTodos
        case .done: return doneTodos
        }
    }

    var body: some View {
        NavigationStack(path: $store.workPath) {
            ZStack {
                KeelPalette.grouped.ignoresSafeArea()

                VStack(spacing: 0) {
                    headerRow
                    segmentedControl

                    if !store.isConnectedOrPreview {
                        ScrollView {
                            KeelUnpairedEmptyCard(
                                title: "事项与子任务总控台",
                                subtitle: "配对后可在此单手完成 @chief 挂起的非阻塞拍板，并实时追踪后台子智能体执行步骤、追问纠偏或安全停止。",
                                onPairTap: {
                                    store.pendingPairUri = ""
                                    store.showQRScanner = true
                                },
                                onPreviewTap: {
                                    store.enterPreviewMode()
                                }
                            )
                        }
                    } else if store.workSegment == .todos {
                        todoFilterBar
                        todosScrollBody
                    } else {
                        subagentsScrollBody
                    }
                }
            }
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: SubagentRouteDestination.self) { route in
                SubagentDetailView(childThreadId: route.childThreadId, focusComposerOnAppear: route.focusComposer)
            }
            .sheet(isPresented: $showCreateTodoSheet) {
                CreateBotTodoSheet()
                    .environmentObject(store)
                    .presentationDetents([.medium])
                    .presentationDragIndicator(.visible)
            }
        }
    }

    // MARK: - Large Header & Native Segmented Control

    private var headerRow: some View {
        HStack(alignment: .center) {
            Text("事项")
                .font(.system(size: 28, weight: .bold))
                .tracking(-0.5)
                .foregroundStyle(KeelPalette.ink)

            Spacer()

            Button {
                if store.isConnectedOrPreview {
                    showCreateTodoSheet = true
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
            .accessibilityLabel("新建事项")
        }
        .padding(.horizontal, 18)
        .padding(.top, 8)
        .padding(.bottom, 8)
    }

    private var segmentedControl: some View {
        HStack(spacing: 2) {
            segmentButton(.todos) {
                HStack(spacing: 6) {
                    Text("事项")
                    if store.pendingDecisionCount > 0 {
                        Text("\(store.pendingDecisionCount)")
                            .font(.system(size: 11, weight: .bold))
                            .monospacedDigit()
                            .foregroundStyle(KeelPalette.sigAmberText)
                            .padding(.horizontal, 5.5)
                            .frame(minWidth: 17, minHeight: 17)
                            .background(Capsule().fill(KeelPalette.sigAmberTint))
                    }
                }
            }

            segmentButton(.subtasks) {
                HStack(spacing: 6) {
                    Text("子任务")
                    if store.runningSubagentCount > 0 {
                        HStack(spacing: 4) {
                            KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                            Text("\(store.runningSubagentCount)")
                                .font(.system(size: 11, weight: .bold))
                                .monospacedDigit()
                        }
                        .foregroundStyle(KeelPalette.sigBlueText)
                        .padding(.horizontal, 6)
                        .frame(height: 17)
                        .background(Capsule().fill(KeelPalette.sigBlueTint))
                    }
                }
            }
        }
        .padding(2.5)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(KeelPalette.recessed)
        )
        .padding(.horizontal, 16)
        .padding(.bottom, 9)
    }

    private func segmentButton<LabelContent: View>(
        _ segment: KeelWorkSegment,
        @ViewBuilder label: () -> LabelContent
    ) -> some View {
        let isActive = store.workSegment == segment
        return Button {
            withAnimation(.easeInOut(duration: 0.16)) {
                store.workSegment = segment
            }
        } label: {
            label()
                .font(.system(size: 13, weight: isActive ? .semibold : .medium))
                .foregroundStyle(isActive ? KeelPalette.ink : KeelPalette.ink2)
                .frame(maxWidth: .infinity)
                .frame(minHeight: 34)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(isActive ? KeelPalette.elevated : Color.clear)
                        .shadow(color: isActive ? Color.black.opacity(0.08) : .clear, radius: 2, x: 0, y: 1)
                )
        }
        .buttonStyle(.plain)
    }

    // MARK: - Segment 1: Todos + Pending Filter Pills

    private var todoFilterBar: some View {
        HStack(spacing: 6) {
            filterPill(.pending, count: max(pendingTodos.count, store.todoCounts.pending))
            filterPill(.active, count: max(activeTodos.count, store.todoCounts.active))
            filterPill(.done, count: max(doneTodos.count, store.todoCounts.done))
            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 9)
    }

    private func filterPill(_ filter: KeelTodoFilter, count: Int) -> some View {
        let isActive = store.todoFilter == filter
        return Button {
            withAnimation(.easeInOut(duration: 0.14)) {
                store.todoFilter = filter
            }
        } label: {
            Text("\(filter.title) \(count)")
                .font(.system(size: 11.5, weight: isActive ? .semibold : .medium))
                .monospacedDigit()
                .foregroundStyle(isActive ? KeelPalette.ctaInk : KeelPalette.ink2)
                .padding(.horizontal, 10)
                .frame(height: 27)
                .background(
                    Capsule(style: .continuous)
                        .fill(isActive ? KeelPalette.ctaBg : KeelPalette.elevated)
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(isActive ? Color.clear : KeelPalette.sep, lineWidth: 0.5)
                        )
                )
        }
        .buttonStyle(.plain)
    }

    private var todosScrollBody: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                if visibleTodos.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "checkmark.circle")
                            .font(.system(size: 28, weight: .light))
                            .foregroundStyle(KeelPalette.ink3)
                        Text("当前分组暂无事项")
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(KeelPalette.ink2)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 52)
                } else {
                    KeelInsetGroupCard {
                        ForEach(Array(visibleTodos.enumerated()), id: \.element.id) { idx, item in
                            if idx > 0 {
                                Divider()
                                    .overlay(KeelPalette.sep)
                                    .padding(.leading, 14)
                            }
                            Button {
                                store.openDecisionSheet(todoSeq: item.seq)
                            } label: {
                                TodoRowView(todo: item)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 20)
                }
            }
        }
        .refreshable {
            await store.refreshBotTodos(silent: false)
        }
    }

    // MARK: - Segment 2: Subagents

    private var subagentsScrollBody: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                if !store.runningSubagents.isEmpty {
                    KeelSectionHeaderRow("运行中 · \(store.runningSubagents.count)")

                    LazyVStack(spacing: 10) {
                        ForEach(store.runningSubagents) { task in
                            RunningSubagentCard(
                                task: task,
                                onOpenDetail: { focusComposer in
                                    store.workPath.append(
                                        SubagentRouteDestination(childThreadId: task.childThreadId, focusComposer: focusComposer)
                                    )
                                },
                                onStop: {
                                    await store.cancelSubagent(childThreadId: task.childThreadId)
                                }
                            )
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 6)
                }

                if !store.completedSubagents.isEmpty {
                    KeelSectionHeaderRow("近期完成")

                    LazyVStack(spacing: 10) {
                        ForEach(store.completedSubagents) { task in
                            CompletedSubagentCard(task: task) {
                                store.workPath.append(
                                    SubagentRouteDestination(childThreadId: task.childThreadId, focusComposer: false)
                                )
                            }
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 20)
                }

                if store.runningSubagents.isEmpty && store.completedSubagents.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "bolt.horizontal.circle")
                            .font(.system(size: 28, weight: .light))
                            .foregroundStyle(KeelPalette.ink3)
                        Text("暂无运行中或近期完成的子任务")
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(KeelPalette.ink2)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 52)
                }
            }
        }
        .refreshable {
            await store.refreshSubagents(silent: false)
        }
    }
}

// MARK: - Todo Row View

private struct TodoRowView: View {
    let todo: MobileBotTodoSummary

    private var metaText: String {
        var parts: [String] = [todo.botHandle]
        if todo.runningSubtaskCount > 0 {
            parts.append("\(todo.runningSubtaskCount) 项子任务运行中")
        }
        if todo.isPendingDecision {
            parts.append("等待拍板")
        } else if todo.isDone {
            parts.append("已完成")
        } else if let repo = todo.repoName, !repo.isEmpty {
            parts.append(repo)
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .top, spacing: 8) {
                (
                    Text("#\(todo.seq) ")
                        .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                        .foregroundColor(KeelPalette.ink3)
                    + Text(todo.title)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(KeelPalette.ink)
                )
                .lineSpacing(2)
                .frame(maxWidth: .infinity, alignment: .leading)

                statusChip
            }

            HStack {
                Text(metaText)
                    .font(.system(size: 12))
                    .foregroundStyle(KeelPalette.ink3)
                    .lineLimit(1)
                Spacer()
                Image(systemName: "chevron.right")
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink3)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private var statusChip: some View {
        if todo.isPendingDecision {
            KeelStatusChip(text: "待拍板", tone: .amber, showDot: true)
        } else if todo.isDone {
            KeelStatusChip(text: "已完成", tone: .green, showDot: false)
        } else {
            KeelStatusChip(text: "进行中", tone: .blue, showDot: true)
        }
    }
}

// MARK: - Subagent Cards

private struct RunningSubagentCard: View {
    let task: MobileSubagentSummary
    let onOpenDetail: (Bool) -> Void
    let onStop: () async -> Void

    @State private var isStopping = false

    var body: some View {
        VStack(spacing: 0) {
            Button {
                onOpenDetail(false)
            } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .top, spacing: 8) {
                        HStack(spacing: 7) {
                            KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                            Text(task.title)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink)
                                .lineLimit(2)
                        }
                        Spacer(minLength: 4)
                        Text(task.elapsed)
                            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(KeelPalette.sigBlueText)
                    }

                    HStack(spacing: 6) {
                        if !task.repoName.isEmpty { KeelMetaTag(text: task.repoName) }
                        if !task.branch.isEmpty { KeelMetaTag(text: task.branch) }
                        Text(task.ownerHandle)
                            .font(.system(size: 11.5))
                            .foregroundStyle(KeelPalette.ink3)
                    }

                    if !task.steps.isEmpty {
                        VStack(alignment: .leading, spacing: 5) {
                            ForEach(Array(task.steps.enumerated()), id: \.offset) { _, step in
                                HStack(alignment: .top, spacing: 7) {
                                    if step.done {
                                        Image(systemName: "checkmark.circle")
                                            .font(.system(size: 12.5, weight: .medium))
                                            .foregroundStyle(KeelPalette.sigGreenText)
                                            .frame(width: 14, height: 14)
                                            .padding(.top, 1.5)
                                    } else {
                                        KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                                            .frame(width: 14, height: 14)
                                            .padding(.top, 1.5)
                                    }

                                    Text(step.text)
                                        .font(.system(size: 12, weight: step.done ? .regular : .medium))
                                        .foregroundStyle(step.done ? KeelPalette.ink2 : KeelPalette.ink)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.top, 12)
                .padding(.bottom, 11)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Divider().overlay(KeelPalette.sep)

            HStack {
                Button {
                    onOpenDetail(false)
                } label: {
                    HStack(spacing: 4) {
                        Text("实时流详情")
                            .font(.system(size: 12.5, weight: .medium))
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .foregroundStyle(KeelPalette.ink2)
                    .frame(height: 44)
                }
                .buttonStyle(.plain)

                Spacer()

                HStack(spacing: 6) {
                    Button("追问") {
                        onOpenDetail(true)
                    }
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(KeelPalette.ink)
                    .padding(.horizontal, 11)
                    .frame(height: 30)
                    .background(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                    )
                    .buttonStyle(.plain)

                    Button(isStopping ? "停止中" : "停止") {
                        guard !isStopping else { return }
                        isStopping = true
                        Task {
                            await onStop()
                            isStopping = false
                        }
                    }
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(KeelPalette.sigRedText)
                    .padding(.horizontal, 11)
                    .frame(height: 30)
                    .background(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(KeelPalette.sigRedTint)
                    )
                    .buttonStyle(.plain)
                    .disabled(isStopping)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 10)
            .frame(height: 44)
        }
        .background(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(KeelPalette.elevated)
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                )
        )
    }
}

private struct CompletedSubagentCard: View {
    let task: MobileSubagentSummary
    let onTap: () -> Void

    private var wasStopped: Bool {
        task.status.lowercased() == "stopped" || task.status.lowercased() == "cancelled"
    }

    var body: some View {
        Button {
            onTap()
        } label: {
            VStack(alignment: .leading, spacing: 7) {
                HStack(alignment: .top, spacing: 8) {
                    HStack(spacing: 7) {
                        Image(systemName: wasStopped ? "stop.circle" : "checkmark.circle")
                            .font(.system(size: 13.5, weight: .medium))
                            .foregroundStyle(wasStopped ? KeelPalette.ink3 : KeelPalette.sigGreenText)
                        Text(task.title)
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(KeelPalette.ink)
                            .lineLimit(2)
                    }
                    Spacer(minLength: 4)
                    Text(wasStopped ? "已停止" : task.elapsed)
                        .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(KeelPalette.ink3)
                }

                HStack(spacing: 6) {
                    if !task.repoName.isEmpty { KeelMetaTag(text: task.repoName) }
                    if !task.branch.isEmpty { KeelMetaTag(text: task.branch) }
                    Text(task.ownerHandle)
                        .font(.system(size: 11.5))
                        .foregroundStyle(KeelPalette.ink3)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(KeelPalette.elevated)
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                    )
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Quick Create Bot Todo Sheet

private struct CreateBotTodoSheet: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    @State private var title = ""
    @State private var acceptanceCriteria = ""
    @State private var ownerHandle = "@chief"
    @State private var isSubmitting = false
    @State private var createError: String?

    private var candidateHandles: [String] {
        let handles = store.bots.map(\.handle)
        return handles.isEmpty ? ["@chief", "@dev-lead", "@prd", "@ops-hk"] : handles
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("事项标题") {
                    TextField("例如：排查网关 WSS 断线追帧边界", text: $title)
                }
                Section("归属专职 Bot") {
                    Picker("负责人", selection: $ownerHandle) {
                        ForEach(candidateHandles, id: \.self) { handle in
                            Text(handle).tag(handle)
                        }
                    }
                }
                Section("验收标准（可选）") {
                    TextField("完成后应满足的结果描述…", text: $acceptanceCriteria, axis: .vertical)
                        .lineLimit(3...5)
                }

                if let err = createError, !err.isEmpty {
                    Section {
                        Text(err)
                            .font(.footnote)
                            .foregroundStyle(KeelPalette.sigRedText)
                    }
                }
            }
            .navigationTitle("新建事项")
            .navigationBarTitleDisplayMode(.inline)
            .onAppear {
                if !candidateHandles.contains(ownerHandle), let first = candidateHandles.first {
                    ownerHandle = first
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("创建") {
                        isSubmitting = true
                        createError = nil
                        Task {
                            let ok = await store.createBotTodo(
                                title: title,
                                acceptanceCriteria: acceptanceCriteria,
                                botHandle: ownerHandle
                            )
                            isSubmitting = false
                            if ok {
                                dismiss()
                            } else {
                                createError = store.bannerError ?? "创建事项失败，请检查工作站连接状态"
                            }
                        }
                    }
                    .disabled(isSubmitting || title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
    }
}
