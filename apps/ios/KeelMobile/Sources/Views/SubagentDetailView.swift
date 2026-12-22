import SwiftUI

struct SubagentDetailView: View {
    @EnvironmentObject private var store: KeelAppStore

    let childThreadId: String
    let focusComposerOnAppear: Bool

    @State private var followUpDraft = ""
    @State private var pendingSteerOpId: String?
    @State private var lastSteerPayloadKey: String?
    @State private var isSending = false
    @State private var isStopping = false
    @FocusState private var isComposerFocused: Bool

    private var task: MobileSubagentSummary? {
        store.runningSubagents.first(where: { $0.childThreadId == childThreadId })
            ?? store.completedSubagents.first(where: { $0.childThreadId == childThreadId })
    }

    private var isStoppedOrDone: Bool {
        guard let t = task else { return true }
        return !t.isRunning
    }

    var body: some View {
        VStack(spacing: 0) {
            if let t = task {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            taskHeaderBlock(t)

                            if let pendingQ = t.pendingQuestion {
                                pendingQuestionBanner(pendingQ, childThreadId: t.childThreadId)
                            }

                            if !t.steps.isEmpty {
                                stepChecklistBlock(t.steps)
                            }

                            logStreamBlock(t)

                            SubagentLiveTurnSection(threadBox: store.liveTurnStore.box(for: childThreadId))

                            Color.clear
                                .frame(height: 1)
                                .id("subagent-bottom")
                        }
                    }
                    .background(KeelPalette.bg)
                    .scrollDismissesKeyboard(.interactively)
                    .onChange(of: t.recentLogs.count) { _, _ in
                        withAnimation(.easeOut(duration: 0.18)) {
                            proxy.scrollTo("subagent-bottom", anchor: .bottom)
                        }
                    }
                }

                followUpComposer(t)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: "bolt.slash")
                        .font(.system(size: 26, weight: .light))
                        .foregroundStyle(KeelPalette.ink3)
                    Text("未找到该子任务记录")
                        .font(.system(size: 14))
                        .foregroundStyle(KeelPalette.ink2)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(KeelPalette.bg)
            }
        }
        .background(KeelPalette.bg)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbar {
            ToolbarItem(placement: .principal) {
                if let t = task {
                    Text("\(t.repoName.isEmpty ? "子任务" : t.repoName) · \(t.elapsed)")
                        .font(.system(size: 13.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(KeelPalette.ink)
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                if let t = task {
                    if !isStoppedOrDone {
                        Button(isStopping ? "停止中" : "停止") {
                            guard !isStopping else { return }
                            isStopping = true
                            Task {
                                await store.cancelSubagent(childThreadId: t.childThreadId)
                                isStopping = false
                            }
                        }
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(KeelPalette.sigRedText)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(RoundedRectangle(cornerRadius: 8).fill(KeelPalette.sigRedTint))
                        .buttonStyle(.plain)
                        .disabled(isStopping)
                    } else {
                        Text("已结束")
                            .font(.system(size: 12))
                            .foregroundStyle(KeelPalette.ink3)
                    }
                }
            }
        }
        .task(id: childThreadId) {
            store.activeVisibleThreadId = childThreadId
            store.activeVisibleThreadIsFirewall = task?.firewall ?? false
            if focusComposerOnAppear && !isStoppedOrDone {
                try? await Task.sleep(nanoseconds: 250_000_000)
                if !Task.isCancelled {
                    isComposerFocused = true
                }
            }
            if !store.isPreviewMode {
                await store.refreshSubagents(silent: true)
                await store.fetchLiveTurnSnapshot(threadId: childThreadId, routeToSuperNode: false)
                if store.activeVisibleThreadId == childThreadId {
                    store.activeVisibleThreadIsFirewall = task?.firewall ?? false
                }
            }
        }
        .onDisappear {
            if store.activeVisibleThreadId == childThreadId {
                store.activeVisibleThreadId = nil
                store.activeVisibleThreadIsFirewall = false
            }
        }
    }

    private func taskHeaderBlock(_ t: MobileSubagentSummary) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(t.title)
                .font(.system(size: 15.5, weight: .semibold))
                .foregroundStyle(KeelPalette.ink)

            HStack(spacing: 6) {
                if !t.repoName.isEmpty { KeelMetaTag(text: t.repoName) }
                if !t.branch.isEmpty { KeelMetaTag(text: t.branch) }
                Text(t.ownerHandle)
                    .font(.system(size: 11.5))
                    .foregroundStyle(KeelPalette.ink3)
                if t.firewall {
                    KeelFirewallMicroPill()
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 13)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) {
            Divider().overlay(KeelPalette.sep)
        }
    }

    private func pendingQuestionBanner(_ q: MobileSubagentPendingQuestion, childThreadId: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            KeelStatusChip(text: "子任务等待你的回复", tone: .amber, showDot: true)
            Text(q.question)
                .font(.system(size: 13.5, weight: .medium))
                .foregroundStyle(KeelPalette.ink)
            if !q.options.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(Array(q.options.enumerated()), id: \.offset) { _, option in
                            Button {
                                sendSteerText(option, childThreadId: childThreadId, questionId: q.questionId)
                            } label: {
                                Text(option)
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(KeelPalette.ink)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(
                                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                                            .fill(KeelPalette.elevated)
                                            .overlay(
                                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                                    .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                                            )
                                    )
                            }
                            .buttonStyle(.plain)
                            .disabled(isSending)
                        }
                    }
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(KeelPalette.sigAmberTint)
        .overlay(alignment: .bottom) {
            Divider().overlay(KeelPalette.sep)
        }
    }

    private func stepChecklistBlock(_ steps: [MobileSubagentStep]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                HStack(alignment: .top, spacing: 7) {
                    if step.done {
                        Image(systemName: "checkmark.circle")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(KeelPalette.sigGreenText)
                            .frame(width: 15, height: 15)
                            .padding(.top, 1.5)
                    } else {
                        KeelPulseDot(color: KeelPalette.sigBlue, animated: !isStoppedOrDone)
                            .frame(width: 15, height: 15)
                            .padding(.top, 1.5)
                    }

                    Text(step.text)
                        .font(.system(size: 12.5, weight: step.done ? .regular : .medium))
                        .foregroundStyle(step.done ? KeelPalette.ink2 : KeelPalette.ink)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 11)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(KeelPalette.grouped.opacity(0.6))
        .overlay(alignment: .bottom) {
            Divider().overlay(KeelPalette.sep)
        }
    }

    private func logStreamBlock(_ t: MobileSubagentSummary) -> some View {
        LazyVStack(alignment: .leading, spacing: 12) {
            if t.recentLogs.isEmpty {
                Text(t.firewall ? "防火墙子任务日志已在离开后台后清理" : "暂无实时日志事件")
                    .font(.system(size: 13))
                    .foregroundStyle(KeelPalette.ink3)
                    .padding(.vertical, 16)
            } else {
                ForEach(Array(t.recentLogs.enumerated()), id: \.offset) { idx, entry in
                    HStack(alignment: .top, spacing: 10) {
                        Text(entry.ts)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(KeelPalette.ink3)
                            .frame(width: 42, alignment: .leading)
                            .padding(.top, 2)

                        let suffix = (!isStoppedOrDone && idx == t.recentLogs.count - 1) ? " ▍" : ""
                        Text(entry.text + suffix)
                            .font(.system(size: 13.5))
                            .lineSpacing(3)
                            .foregroundStyle(entry.muted ? KeelPalette.ink2 : KeelPalette.ink)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
    }

    private func followUpComposer(_ t: MobileSubagentSummary) -> some View {
        let canSend = !followUpDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !isSending
        return HStack(spacing: 6) {
            TextField(
                t.pendingQuestion != nil ? "回复子任务提问…" : "向该子任务追加指示…",
                text: $followUpDraft,
                axis: .vertical
            )
            .font(.system(size: 14.5))
            .foregroundStyle(KeelPalette.ink)
            .lineLimit(1...4)
            .focused($isComposerFocused)
            .padding(.vertical, 9)
            .padding(.leading, 13)
            .onChange(of: followUpDraft) { _, newValue in
                guard !isSending else { return }
                let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty else { return }
                if trimmed != lastSteerPayloadKey {
                    pendingSteerOpId = nil
                    lastSteerPayloadKey = nil
                }
            }

            Button {
                sendSteerText(followUpDraft, childThreadId: t.childThreadId, questionId: t.pendingQuestion?.questionId)
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 14, weight: .bold))
                    .foregroundStyle(KeelPalette.ctaInk)
                    .frame(width: 32, height: 32)
                    .background(Circle().fill(canSend ? KeelPalette.ctaBg : KeelPalette.ink3.opacity(0.35)))
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .padding(4)
            .accessibilityLabel("发送追问")
        }
        .background(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .fill(KeelPalette.grouped)
                .overlay(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                )
        )
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .padding(.bottom, 10)
        .background(.ultraThinMaterial)
        .overlay(alignment: .top) {
            Divider().overlay(KeelPalette.sep)
        }
    }

    private func sendSteerText(_ raw: String, childThreadId: String, questionId: String?) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isSending else { return }
        let opId: String
        if let existing = pendingSteerOpId, lastSteerPayloadKey == trimmed {
            opId = existing
        } else {
            opId = UUID().uuidString.lowercased()
            pendingSteerOpId = opId
            lastSteerPayloadKey = trimmed
        }
        isSending = true
        followUpDraft = ""
        Task {
            let ok = await store.steerSubagent(
                childThreadId: childThreadId,
                text: trimmed,
                questionId: questionId,
                clientOperationId: opId
            )
            if ok {
                pendingSteerOpId = nil
                lastSteerPayloadKey = nil
            } else if followUpDraft.isEmpty {
                followUpDraft = trimmed
            }
            isSending = false
        }
    }
}

private struct SubagentLiveTurnSection: View {
    let threadBox: ThreadLiveTurnBox

    var body: some View {
        if let live = threadBox.snapshot {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                    Text(live.activeToolName.map { "正在执行 \($0)…" } ?? (live.focusText ?? "子任务实时输出中"))
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(KeelPalette.sigBlueText)
                }

                if !live.text.isEmpty {
                    Text(live.text + " ▍")
                        .font(.system(size: 13.5))
                        .lineSpacing(3)
                        .foregroundStyle(KeelPalette.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(KeelPalette.grouped.opacity(0.45))
            .overlay(alignment: .top) {
                Divider().overlay(KeelPalette.sep)
            }
        }
    }
}
