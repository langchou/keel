import PhotosUI
import SwiftUI
import UIKit

// MARK: - MainActor Pre-Parsed Stream Cache (Bounded LRU; Strictly Skips Firewall Threads per Spec 5.3.3)

@MainActor
final class KeelParsedStreamCache {
    static let shared = KeelParsedStreamCache()

    struct CachedEntry: Equatable {
        let text: String
        let userRefs: [UInt32]
        let userPlainText: String
        let assistantParagraphs: [ParsedParagraph]
    }

    private var cache: [String: CachedEntry] = [:]
    private var insertionOrder: [String] = []
    private let maxEntries = 256

    func parsed(for entry: MobileStreamEntry, isFirewall: Bool) -> CachedEntry {
        if isFirewall {
            return Self.compute(for: entry)
        }
        if let hit = cache[entry.id], hit.text == entry.item.text {
            return hit
        }
        let computed = Self.compute(for: entry)
        if cache[entry.id] == nil {
            insertionOrder.append(entry.id)
        }
        cache[entry.id] = computed
        while insertionOrder.count > maxEntries {
            let evicted = insertionOrder.removeFirst()
            cache.removeValue(forKey: evicted)
        }
        return computed
    }

    func clearAll() {
        cache.removeAll(keepingCapacity: false)
        insertionOrder.removeAll(keepingCapacity: false)
    }

    static func compute(for entry: MobileStreamEntry) -> CachedEntry {
        if entry.item.isUser {
            let segments = KeelInlineTextParser.parseUserText(entry.item.text)
            let refs = segments.compactMap { seg -> UInt32? in
                if case .imageRef(let idx) = seg { return idx }
                return nil
            }
            let plain = segments.compactMap { seg -> String? in
                if case .text(let s) = seg { return s }
                return nil
            }.joined().trimmingCharacters(in: .whitespacesAndNewlines)
            return CachedEntry(text: entry.item.text, userRefs: refs, userPlainText: plain, assistantParagraphs: [])
        } else {
            return CachedEntry(
                text: entry.item.text,
                userRefs: [],
                userPlainText: "",
                assistantParagraphs: Self.parseParagraphs(entry.item.text)
            )
        }
    }

    static func parseParagraphs(_ text: String) -> [ParsedParagraph] {
        text.components(separatedBy: "\n\n").map { paragraph in
            let segments = KeelInlineTextParser.parseAssistantText(paragraph)
            var display = ""
            var links: [(String, KeelDeepLinkTarget)] = []
            for seg in segments {
                switch seg {
                case .text(let s):
                    display += s
                case .deepLink(let label, _, let target):
                    display += label
                    links.append((label, target))
                case .imageRef(let idx):
                    display += "[图片 #\(idx)]"
                }
            }
            return ParsedParagraph(displayText: display, links: links)
        }
    }
}

struct ParsedParagraph: Equatable {
    let displayText: String
    let links: [(label: String, target: KeelDeepLinkTarget)]

    static func == (lhs: ParsedParagraph, rhs: ParsedParagraph) -> Bool {
        lhs.displayText == rhs.displayText
            && lhs.links.count == rhs.links.count
            && zip(lhs.links, rhs.links).allSatisfy { $0.label == $1.label && $0.target == $1.target }
    }
}

/// Non-`@Observable` reference box so updating auto-scroll throttle/pin flags never re-evaluates `ChatDetailView.body`.
private final class ChatAutoScrollState {
    var isPinned: Bool = true
    var lastScrollAt: TimeInterval = 0
}

// MARK: - Chat Detail View (Zero liveTurnStore Observation, Isolated Composer State)

struct ChatDetailView: View {
    @EnvironmentObject private var store: KeelAppStore

    let destination: ChatRouteDestination

    @State private var isLoadingMore: Bool = false
    @State private var autoScroll = ChatAutoScrollState()

    private var stream: LoadThreadStreamResult? {
        store.streamsByThread[destination.threadId]
    }

    private var isFirewallThread: Bool {
        destination.firewall || (stream?.firewall == true)
    }

    private var isFirewallLocked: Bool {
        if destination.firewallLocked { return true }
        if let s = stream, s.firewall && s.firewallMobilePolicy == "metadata_only" {
            return true
        }
        return false
    }

    private var pendingStripCount: Int {
        stream?.reminderStrip?.pendingDecisionCount ?? store.pendingDecisionCount
    }

    private var runningStripCount: Int {
        stream?.reminderStrip?.runningSubagentCount ?? store.runningSubagentCount
    }

    private var primaryPendingSeq: Int? {
        stream?.reminderStrip?.primaryPendingTodoSeq
            ?? store.todos.first(where: \.isPendingDecision)?.seq
    }

    var body: some View {
        VStack(spacing: 0) {
            if pendingStripCount > 0 || runningStripCount > 0 {
                reminderStripButton
            }

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 16) {
                        if stream?.hasMore == true {
                            loadMoreButton
                        }

                        if isFirewallThread {
                            firewallNoticeCard
                        }

                        let items = stream?.items ?? []
                        ForEach(items) { entry in
                            EquatableView(content: StreamEntryRow(
                                entry: entry,
                                isFirewall: isFirewallThread,
                                onTapDeepLink: { target in
                                    store.applyDeepLinkTarget(target)
                                }
                            ))
                            .id(entry.id)
                        }

                        // Isolated per-thread @Observable consumer: subscribes ONLY to this thread's box,
                        // never re-rendering on background subagent tokens or global seq ticks.
                        LiveTurnObserverSection(
                            threadBox: store.liveTurnStore.box(for: destination.threadId),
                            seqBox: store.liveTurnStore.seqBox,
                            hasHistoryItems: !items.isEmpty,
                            isFirewallThread: isFirewallThread,
                            isBot: destination.isBot,
                            onStop: {
                                Task {
                                    await store.cancelThreadTurn(
                                        threadId: destination.threadId,
                                        routeToSuperNode: destination.isRemoteSuperNode
                                    )
                                }
                            },
                            onLiveTextGrow: {
                                guard autoScroll.isPinned else { return }
                                let now = Date().timeIntervalSinceReferenceDate
                                guard now - autoScroll.lastScrollAt >= 0.125 else { return }
                                autoScroll.lastScrollAt = now
                                proxy.scrollTo("bottom-anchor", anchor: .bottom)
                            }
                        )
                        .id("live-turn-anchor")

                        Color.clear
                            .frame(height: 1)
                            .id("bottom-anchor")
                            .onAppear {
                                autoScroll.isPinned = true
                            }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 14)
                }
                .background(KeelPalette.bg)
                .scrollDismissesKeyboard(.interactively)
                .simultaneousGesture(
                    DragGesture(minimumDistance: 12).onChanged { value in
                        if value.translation.height > 12 {
                            autoScroll.isPinned = false
                        }
                    }
                )
                .onChange(of: stream?.items.last?.id) { _, newTailId in
                    guard newTailId != nil else { return }
                    autoScroll.isPinned = true
                    withAnimation(.easeOut(duration: 0.2)) {
                        proxy.scrollTo("bottom-anchor", anchor: .bottom)
                    }
                }
            }

            // Isolated Composer child view so keystrokes never re-evaluate message list body
            ChatComposerBar(
                destination: destination,
                isFirewallLocked: isFirewallLocked,
                threadBox: store.liveTurnStore.box(for: destination.threadId),
                onDidSend: {
                    autoScroll.isPinned = true
                }
            )
        }
        .background(KeelPalette.bg)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(destination.title)
                        .font(.system(size: 14.5, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink)
                        .lineLimit(1)
                    Text(destination.subtitle)
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(KeelPalette.ink3)
                        .lineLimit(1)
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                let rttText = store.gatewayLatencyMs.map { "\($0)ms" } ?? (store.isStatusHealthy ? "在线" : "离线")
                KeelConnPill(text: rttText, isHealthy: store.isStatusHealthy, recessed: true)
            }
        }
        .task(id: destination.threadId) {
            store.activeVisibleThreadId = destination.threadId
            store.activeVisibleThreadIsFirewall = isFirewallThread
            await store.loadThreadStream(
                threadId: destination.threadId,
                routeToSuperNode: destination.isRemoteSuperNode,
                silent: false
            )
            if store.activeVisibleThreadId == destination.threadId {
                store.activeVisibleThreadIsFirewall = isFirewallThread
            }
        }
        .onDisappear {
            if store.activeVisibleThreadId == destination.threadId {
                store.activeVisibleThreadId = nil
                store.activeVisibleThreadIsFirewall = false
            }
        }
    }

    // MARK: - Top Reminder Strip

    private var reminderStripButton: some View {
        Button {
            if let seq = primaryPendingSeq {
                store.applyDeepLinkTarget(.todo(seq: seq))
            } else {
                store.selectedTab = .work
                store.workSegment = runningStripCount > 0 ? .subtasks : .todos
            }
        } label: {
            HStack(spacing: 10) {
                HStack(spacing: 9) {
                    if pendingStripCount > 0 {
                        HStack(spacing: 5) {
                            KeelPulseDot(color: KeelPalette.sigAmber, animated: false)
                            Text("\(pendingStripCount) 项待拍板")
                                .font(.system(size: 12.5, weight: .semibold))
                                .monospacedDigit()
                                .foregroundStyle(KeelPalette.sigAmberText)
                        }
                    }

                    if pendingStripCount > 0 && runningStripCount > 0 {
                        Text("·")
                            .foregroundStyle(KeelPalette.sepStrong)
                    }

                    if runningStripCount > 0 {
                        HStack(spacing: 5) {
                            KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                            Text("\(runningStripCount) 运行中")
                                .font(.system(size: 12.5, weight: .medium))
                                .monospacedDigit()
                                .foregroundStyle(KeelPalette.sigBlueText)
                        }
                    }
                }

                Spacer()

                Image(systemName: "chevron.right")
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink3)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: 38)
            .background(KeelPalette.grouped)
            .overlay(alignment: .bottom) {
                Divider().overlay(KeelPalette.sep)
            }
        }
        .buttonStyle(.plain)
    }

    // MARK: - Firewall & Load More Cards

    private var loadMoreButton: some View {
        HStack {
            Spacer()
            Button {
                guard !isLoadingMore, let oldest = stream?.oldestSeq else { return }
                isLoadingMore = true
                Task {
                    await store.loadThreadStream(
                        threadId: destination.threadId,
                        beforeSeq: oldest,
                        routeToSuperNode: destination.isRemoteSuperNode,
                        silent: false
                    )
                    isLoadingMore = false
                }
            } label: {
                if isLoadingMore {
                    ProgressView().controlSize(.small)
                } else {
                    Text("加载更早消息")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(KeelPalette.sigBlueText)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(Capsule().fill(KeelPalette.recessed))
                }
            }
            .buttonStyle(.plain)
            Spacer()
        }
    }

    private var firewallNoticeCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "checkmark.shield")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink)
                Text(isFirewallLocked ? "防火墙仓库 · 仅限宿主机本机查看" : "防火墙仓库 · 源码与路径已本机隔离")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink)
            }

            Text(
                isFirewallLocked
                    ? "当前仓库已启用 firewall: true 且策略为 metadata_only，历史正文与远程发指令已由宿主机硬拦截；请回到桌面工作站查看详情。"
                    : "当前仓库已启用 firewall: true，文件源码、Git Diff 与宿主机绝对路径已在工作站硬拦截；移动端流缓存仅驻留内存并在后台 60s 自动清除。"
            )
            .font(.system(size: 12.5))
            .lineSpacing(3)
            .foregroundStyle(KeelPalette.ink2)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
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

// MARK: - Isolated Native Composer (Preserves Idempotency Key Across Weak-Network Retries)

private struct ChatComposerBar: View {
    @EnvironmentObject private var store: KeelAppStore

    let destination: ChatRouteDestination
    let isFirewallLocked: Bool
    let threadBox: ThreadLiveTurnBox
    let onDidSend: () -> Void

    @State private var draftText: String = ""
    @State private var pendingOperationId: String?
    @State private var lastSubmittedPayloadKey: String?
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    @State private var showCameraPicker: Bool = false
    @State private var isProcessingPhotos: Bool = false
    @State private var isSending: Bool = false

    private var imageDraft: KeelImageDraftState {
        store.imageDraft(for: destination.threadId)
    }

    private var canSend: Bool {
        !isFirewallLocked && !isSending && (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !imageDraft.isEmpty)
    }

    var body: some View {
        VStack(spacing: 7) {
            if !imageDraft.isEmpty || isProcessingPhotos {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(imageDraft.items) { item in
                            AtomicImageDraftChip(item: item) {
                                store.removeImageFromDraft(threadId: destination.threadId, itemId: item.id)
                            }
                        }
                        if isProcessingPhotos {
                            HStack(spacing: 5) {
                                ProgressView().controlSize(.mini)
                                Text("压缩图片…")
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(KeelPalette.ink3)
                            }
                            .padding(.horizontal, 8)
                            .frame(height: 28)
                            .background(RoundedRectangle(cornerRadius: 8).fill(KeelPalette.recessed))
                        }
                    }
                    .padding(.horizontal, 14)
                }
            }

            HStack(alignment: .bottom, spacing: 4) {
                PhotosPicker(
                    selection: $selectedPhotoItems,
                    maxSelectionCount: max(1, KeelImageDraftState.maxImages - imageDraft.items.count),
                    matching: .images
                ) {
                    Image(systemName: "photo")
                        .font(.system(size: 18, weight: .regular))
                        .foregroundStyle(imageDraft.canAddMore && !isFirewallLocked ? KeelPalette.ink2 : KeelPalette.ink3.opacity(0.45))
                        .frame(width: 36, height: 40)
                }
                .disabled(!imageDraft.canAddMore || isFirewallLocked)
                .accessibilityLabel("从相册选择图片")

                Button {
                    if UIImagePickerController.isSourceTypeAvailable(.camera) {
                        showCameraPicker = true
                    } else {
                        store.bannerInfo = "当前环境无可用摄像头，请点击左侧图标从相册选图"
                    }
                } label: {
                    Image(systemName: "camera")
                        .font(.system(size: 18, weight: .regular))
                        .foregroundStyle(imageDraft.canAddMore && !isFirewallLocked ? KeelPalette.ink2 : KeelPalette.ink3.opacity(0.45))
                        .frame(width: 36, height: 40)
                }
                .buttonStyle(.plain)
                .disabled(!imageDraft.canAddMore || isFirewallLocked)
                .accessibilityLabel("拍照附加图片")

                HStack(alignment: .bottom, spacing: 6) {
                    TextField(
                        isFirewallLocked
                            ? "防火墙策略已锁定仅限本机"
                            : "向 \(destination.agentHandle ?? destination.title) 发送指令…",
                        text: $draftText,
                        axis: .vertical
                    )
                    .font(.system(size: 14.5))
                    .foregroundStyle(KeelPalette.ink)
                    .lineLimit(1...5)
                    .disabled(isFirewallLocked)
                    .padding(.vertical, 9)
                    .padding(.leading, 13)
                    .onChange(of: draftText) { _, newValue in
                        // Preserve pendingOperationId across programmatic clear/rollback while in-flight
                        // or when the restored payload still matches the failed attempt.
                        guard !isSending else { return }
                        let trimmed = newValue.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !trimmed.isEmpty || !imageDraft.isEmpty else { return }
                        let currentKey = payloadKey(text: newValue, items: imageDraft.items)
                        if currentKey != lastSubmittedPayloadKey {
                            pendingOperationId = nil
                            lastSubmittedPayloadKey = nil
                        }
                    }

                    ComposerTrailingActionButton(
                        threadBox: threadBox,
                        hasDraftContent: !draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !imageDraft.isEmpty,
                        canSend: canSend,
                        onSend: sendMessage,
                        onStop: {
                            Task {
                                await store.cancelThreadTurn(
                                    threadId: destination.threadId,
                                    routeToSuperNode: destination.isRemoteSuperNode
                                )
                            }
                        }
                    )
                }
                .background(
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .fill(KeelPalette.grouped)
                        .overlay(
                            RoundedRectangle(cornerRadius: 20, style: .continuous)
                                .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                        )
                )
            }
            .padding(.horizontal, 12)
        }
        .padding(.top, 8)
        .padding(.bottom, 10)
        .background(.ultraThinMaterial)
        .overlay(alignment: .top) {
            Divider().overlay(KeelPalette.sep)
        }
        .onChange(of: selectedPhotoItems) { _, newItems in
            guard !newItems.isEmpty else { return }
            let picked = newItems
            selectedPhotoItems = []
            Task {
                await importPickedPhotos(picked)
            }
        }
        .fullScreenCover(isPresented: $showCameraPicker) {
            CameraCapturePicker { capturedImage in
                Task {
                    await importCameraImage(capturedImage)
                }
            }
            .ignoresSafeArea()
        }
    }

    private func payloadKey(text: String, items: [KeelImageDraftItem]) -> String {
        let imgIds = items.map(\.id).joined(separator: ",")
        return "\(text.trimmingCharacters(in: .whitespacesAndNewlines))|\(imgIds)"
    }

    private func sendMessage() {
        guard canSend else { return }
        let textToSend = draftText
        let currentKey = payloadKey(text: textToSend, items: imageDraft.items)
        let opId: String
        if let existingOp = pendingOperationId, lastSubmittedPayloadKey == currentKey {
            opId = existingOp
        } else {
            opId = UUID().uuidString.lowercased()
            pendingOperationId = opId
            lastSubmittedPayloadKey = currentKey
        }

        isSending = true
        draftText = ""
        onDidSend()

        Task {
            let ok = await store.sendPrompt(destination: destination, rawText: textToSend, reusedOperationId: opId)
            if ok {
                pendingOperationId = nil
                lastSubmittedPayloadKey = nil
            } else {
                // Restore draft text while isSending is still true so pendingOperationId stays intact for retry
                if draftText.isEmpty {
                    draftText = textToSend
                }
            }
            isSending = false
        }
    }

    private func importPickedPhotos(_ items: [PhotosPickerItem]) async {
        isProcessingPhotos = true
        defer { isProcessingPhotos = false }
        for (idx, item) in items.enumerated() {
            guard store.imageDraft(for: destination.threadId).canAddMore else { break }
            do {
                if let rawData = try await item.loadTransferable(type: Data.self) {
                    let processed = try await KeelImageProcessor.prepareForUpload(
                        rawImageData: rawData,
                        preferredName: "IMG_\(idx + 1).jpg"
                    )
                    store.addImageToDraft(threadId: destination.threadId, processed: processed)
                }
            } catch {
                store.bannerError = "处理所选图片失败：\(error.localizedDescription)"
            }
        }
    }

    private func importCameraImage(_ image: UIImage) async {
        isProcessingPhotos = true
        defer { isProcessingPhotos = false }
        do {
            let processed = try await KeelImageProcessor.prepareForUpload(uiImage: image, preferredName: "CAM.jpg")
            store.addImageToDraft(threadId: destination.threadId, processed: processed)
        } catch {
            store.bannerError = "处理拍摄照片失败：\(error.localizedDescription)"
        }
    }
}

// MARK: - Isolated Fine-Grained @Observable Subviews for Streaming & Trailing Button

private struct ComposerTrailingActionButton: View {
    let threadBox: ThreadLiveTurnBox
    let hasDraftContent: Bool
    let canSend: Bool
    let onSend: () -> Void
    let onStop: () -> Void

    var body: some View {
        // Observes ONLY `threadBox.isActive` (changes on turn start/stop, never on 60Hz token chunks)
        if threadBox.isActive && !hasDraftContent {
            Button(action: onStop) {
                Image(systemName: "stop.fill")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(KeelPalette.ctaInk)
                    .frame(width: 32, height: 32)
                    .background(Circle().fill(KeelPalette.sigRed))
            }
            .buttonStyle(.plain)
            .padding(4)
            .accessibilityLabel("停止生成")
        } else {
            Button(action: onSend) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 14, weight: .bold))
                    .foregroundStyle(KeelPalette.ctaInk)
                    .frame(width: 32, height: 32)
                    .background(Circle().fill(canSend ? KeelPalette.ctaBg : KeelPalette.ink3.opacity(0.35)))
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .padding(4)
            .accessibilityLabel("发送")
        }
    }
}

private struct LiveTurnObserverSection: View {
    let threadBox: ThreadLiveTurnBox
    let seqBox: KeelSeqCursorBox
    let hasHistoryItems: Bool
    let isFirewallThread: Bool
    let isBot: Bool
    let onStop: () -> Void
    let onLiveTextGrow: () -> Void

    var body: some View {
        if let live = threadBox.snapshot {
            LiveTurnStreamView(
                liveTurn: live,
                seqBox: seqBox,
                onStop: onStop
            )
            .onChange(of: live.text.count) { _, _ in
                onLiveTextGrow()
            }
        } else if !hasHistoryItems && !isFirewallThread {
            VStack(spacing: 8) {
                Image(systemName: isBot ? "cpu" : "bubble.left.and.bubble.right")
                    .font(.system(size: 26, weight: .light))
                    .foregroundStyle(KeelPalette.ink3)
                Text("发送指令即可开始端到端加密对话")
                    .font(.system(size: 13.5))
                    .foregroundStyle(KeelPalette.ink2)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 48)
        }
    }
}

// MARK: - Zero-Jank Atomic Non-Editable [图片 #N] Draft Chip (Cached 60px Thumbnail Off Main Thread)

private struct AtomicImageDraftChip: View {
    let item: KeelImageDraftItem
    let onRemove: () -> Void

    @State private var decodedThumbnail: UIImage?

    var body: some View {
        HStack(spacing: 6) {
            if let decodedThumbnail {
                Image(uiImage: decodedThumbnail)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 20, height: 20)
                    .clipShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
            } else {
                ZStack {
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(KeelPalette.ink3.opacity(0.22))
                    Image(systemName: "photo")
                        .font(.system(size: 9.5, weight: .medium))
                        .foregroundStyle(KeelPalette.ink2)
                }
                .frame(width: 20, height: 20)
            }

            Text(item.chipLabel)
                .font(.system(size: 12, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(KeelPalette.ink)

            Button {
                onRemove()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(KeelPalette.ink3)
                    .frame(width: 18, height: 18)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("移除 \(item.chipLabel)")
        }
        .padding(.leading, 4)
        .padding(.trailing, 6)
        .frame(height: 28)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(KeelPalette.recessed)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                )
        )
        .task(id: item.id) {
            guard decodedThumbnail == nil else { return }
            let thumbSource = item.thumbnailData
            let img: UIImage? = await Task.detached(priority: .utility) {
                guard let thumbSource else { return nil }
                return UIImage(data: thumbSource)
            }.value
            decodedThumbnail = img
        }
    }
}

// MARK: - Equatable Historical Stream Row (Backed by KeelParsedStreamCache; Skips Cache for Firewall Threads)

private struct StreamEntryRow: View, Equatable {
    let entry: MobileStreamEntry
    let isFirewall: Bool
    let onTapDeepLink: (KeelDeepLinkTarget) -> Void

    @State private var thoughtExpanded = false

    static func == (lhs: StreamEntryRow, rhs: StreamEntryRow) -> Bool {
        lhs.entry == rhs.entry && lhs.isFirewall == rhs.isFirewall
    }

    var body: some View {
        if entry.item.isUser {
            let parsed = KeelParsedStreamCache.shared.parsed(for: entry, isFirewall: isFirewall)
            userBubbleView(parsed: parsed)
        } else if entry.item.isStructuredCard {
            structuredCardView(entry.item)
        } else {
            let parsed = KeelParsedStreamCache.shared.parsed(for: entry, isFirewall: isFirewall)
            assistantTurnView(parsed: parsed)
        }
    }

    @ViewBuilder
    private func structuredCardView(_ item: MobileStreamItem) -> some View {
        switch item.type.lowercased() {
        case "delegation_card":
            let title = item.slug ?? item.role ?? "委派子任务"
            let statusText = item.status ?? "running"
            let bodyText = item.question ?? item.summary ?? ""
            let cardContent = VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "bolt.horizontal.circle")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(KeelPalette.sigBlueText)
                    Text(title)
                        .font(.system(size: 13.5, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    KeelStatusChip(
                        text: statusText == "done" ? "已完成" : (statusText == "waiting_reply" ? "待回复" : statusText),
                        tone: statusText == "done" ? .green : (statusText == "waiting_reply" ? .amber : .blue),
                        showDot: true
                    )
                }
                if !bodyText.isEmpty {
                    Text(bodyText)
                        .font(.system(size: 12.5))
                        .foregroundStyle(KeelPalette.ink2)
                        .lineLimit(3)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(KeelPalette.elevated)
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(KeelPalette.sep, lineWidth: 0.5))
            )

            if let childId = item.childThreadId, !childId.isEmpty {
                Button {
                    onTapDeepLink(.thread(id: childId))
                } label: {
                    cardContent
                }
                .buttonStyle(.plain)
            } else {
                cardContent
            }

        case "plan_proposal":
            compactEventCard(
                icon: "doc.text",
                badge: "实施计划",
                title: item.title ?? "方案建议",
                subtitle: item.summary ?? item.text
            )

        case "auto_summary":
            let meta = [item.duration, item.stepCount.map { "\($0) 步" }].compactMap { $0 }.joined(separator: " · ")
            compactEventCard(
                icon: "list.bullet.rectangle",
                badge: meta.isEmpty ? "自动摘要" : meta,
                title: item.headline ?? "阶段执行摘要",
                subtitle: item.text
            )

        case "product_decision":
            compactEventCard(
                icon: "checkmark.seal",
                badge: item.resolved != nil ? "已拍板" : "待决策",
                title: item.title ?? "决策项",
                subtitle: item.resolved ?? item.summary ?? ""
            )

        case "deliverable":
            let meta = [
                item.filesCount.map { "\($0) 个文件" },
                item.testsSummary?.isEmpty == false ? item.testsSummary : nil,
            ].compactMap { $0 }.joined(separator: " · ")
            compactEventCard(
                icon: "shippingbox",
                badge: meta.isEmpty ? "交付物" : meta,
                title: item.text.isEmpty ? "阶段交付完成" : item.text,
                subtitle: ""
            )

        default:
            EmptyView()
        }
    }

    private func compactEventCard(icon: String, badge: String, title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Image(systemName: icon)
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink2)
                Text(title)
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink)
                    .lineLimit(2)
                Spacer(minLength: 4)
                if !badge.isEmpty {
                    KeelMetaTag(text: badge)
                }
            }
            if !subtitle.isEmpty {
                Text(subtitle)
                    .font(.system(size: 12.5))
                    .foregroundStyle(KeelPalette.ink2)
                    .lineSpacing(2.5)
                    .lineLimit(4)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(KeelPalette.grouped)
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(KeelPalette.sep, lineWidth: 0.5))
        )
    }

    private func userBubbleView(parsed: KeelParsedStreamCache.CachedEntry) -> some View {
        VStack(alignment: .trailing, spacing: 4) {
            VStack(alignment: .leading, spacing: 6) {
                if !parsed.userRefs.isEmpty {
                    HStack(spacing: 5) {
                        ForEach(Array(parsed.userRefs.enumerated()), id: \.offset) { _, idx in
                            HStack(spacing: 4) {
                                Image(systemName: "photo")
                                    .font(.system(size: 10.5, weight: .medium))
                                Text("图片 #\(idx)")
                                    .font(.system(size: 11.5, weight: .semibold))
                                    .monospacedDigit()
                            }
                            .foregroundStyle(KeelPalette.ink)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(KeelPalette.elevated)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                                            .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                                    )
                            )
                        }
                    }
                }

                if !parsed.userPlainText.isEmpty {
                    Text(parsed.userPlainText)
                        .font(.system(size: 14.5))
                        .lineSpacing(3)
                        .foregroundStyle(KeelPalette.ink)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(
                UnevenRoundedRectangle(
                    topLeadingRadius: 18,
                    bottomLeadingRadius: 18,
                    bottomTrailingRadius: 5,
                    topTrailingRadius: 18,
                    style: .continuous
                )
                .fill(KeelPalette.bubbleUser)
            )
            .frame(maxWidth: 310, alignment: .trailing)

            if !entry.item.time.isEmpty {
                Text(entry.item.time)
                    .font(.system(size: 10.5))
                    .monospacedDigit()
                    .foregroundStyle(KeelPalette.ink3)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private func assistantTurnView(parsed: KeelParsedStreamCache.CachedEntry) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            if let thought = entry.item.thought, !thought.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ThoughtDisclosureView(
                    thought: thought,
                    durationLabel: thoughtDurationLabel,
                    isExpanded: $thoughtExpanded
                )
            }

            ParsedParagraphListView(
                paragraphs: parsed.assistantParagraphs,
                isStreaming: false,
                onTapDeepLink: onTapDeepLink
            )

            HStack(spacing: 8) {
                if let author = entry.item.author, !author.isEmpty {
                    Text(author)
                        .font(.system(size: 11, design: .monospaced))
                } else if let eng = entry.item.engine, !eng.isEmpty {
                    Text(eng)
                        .font(.system(size: 11, design: .monospaced))
                }
                if !entry.item.time.isEmpty {
                    Text(entry.item.time)
                        .font(.system(size: 11))
                        .monospacedDigit()
                }
            }
            .foregroundStyle(KeelPalette.ink3)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var thoughtDurationLabel: String {
        if let sec = entry.item.thoughtSec, sec > 0 {
            return String(format: "已思考 %.1fs", sec)
        }
        return "已思考"
    }
}

// MARK: - Live Streaming Turn View (Zero O(N²) Regex, Zero Per-Token Allocation, Leaf Seq Observer)

private struct LiveSeqNumberBadge: View {
    let seqBox: KeelSeqCursorBox

    var body: some View {
        if seqBox.lastAppliedSeq > 0 {
            Text("seq #\(seqBox.lastAppliedSeq)")
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(KeelPalette.ink3)
        }
    }
}

private struct LiveTurnStreamView: View {
    let liveTurn: AcpLiveTurnSnapshot
    let seqBox: KeelSeqCursorBox
    let onStop: () -> Void

    @State private var thoughtExpanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            if liveTurn.thought.contains(where: { !$0.isWhitespace }) {
                ThoughtDisclosureView(
                    thought: liveTurn.thought,
                    durationLabel: liveTurn.phase == "thinking" ? "思考中…" : "已思考",
                    isExpanded: $thoughtExpanded
                )
            }

            if !liveTurn.text.isEmpty {
                // Plain streaming Text avoids O(N²) regex parsing at 30-60Hz; finalized turns parse deep links once via cache.
                Text(liveTurn.text + " ▍")
                    .font(.system(size: 15))
                    .lineSpacing(4)
                    .foregroundStyle(KeelPalette.ink)
            } else {
                HStack(spacing: 6) {
                    KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                    Text(liveTurn.activeToolName.map { "正在执行 \($0)…" } ?? (liveTurn.focusText ?? "正在生成回复…"))
                        .font(.system(size: 14))
                        .foregroundStyle(KeelPalette.ink2)
                }
            }

            HStack(spacing: 8) {
                HStack(spacing: 5) {
                    KeelPulseDot(color: KeelPalette.sigBlue, animated: true)
                    Text("流式生成中")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(KeelPalette.sigBlueText)
                }

                LiveSeqNumberBadge(seqBox: seqBox)

                Spacer()

                Button("停止") {
                    onStop()
                }
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(KeelPalette.sigRedText)
                .padding(.horizontal, 9)
                .padding(.vertical, 4)
                .background(Capsule().fill(KeelPalette.sigRedTint))
                .buttonStyle(.plain)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct ThoughtDisclosureView: View {
    let thought: String
    let durationLabel: String
    @Binding var isExpanded: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Button {
                withAnimation(.easeInOut(duration: 0.18)) {
                    isExpanded.toggle()
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10.5, weight: .semibold))
                        .rotationEffect(.degrees(isExpanded ? 90 : 0))
                    Text(durationLabel)
                        .font(.system(size: 12.5, weight: .medium))
                        .monospacedDigit()
                }
                .foregroundStyle(KeelPalette.ink3)
                .frame(minHeight: 28)
            }
            .buttonStyle(.plain)

            if isExpanded {
                Text(thought)
                    .font(.system(size: 12.5))
                    .lineSpacing(3)
                    .foregroundStyle(KeelPalette.ink2)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 9)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(KeelPalette.grouped)
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                            )
                    )
            }
        }
    }
}

private struct ParsedParagraphListView: View {
    let paragraphs: [ParsedParagraph]
    let isStreaming: Bool
    let onTapDeepLink: (KeelDeepLinkTarget) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(paragraphs.enumerated()), id: \.offset) { pIdx, paragraph in
                let display = (isStreaming && pIdx == paragraphs.count - 1)
                    ? (paragraph.displayText + " ▍")
                    : paragraph.displayText

                Text(display)
                    .font(.system(size: 15))
                    .lineSpacing(4)
                    .foregroundStyle(KeelPalette.ink)
                    .textSelection(.enabled)

                if !paragraph.links.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(Array(paragraph.links.enumerated()), id: \.offset) { _, link in
                                Button {
                                    onTapDeepLink(link.target)
                                } label: {
                                    HStack(spacing: 5) {
                                        Image(systemName: "link")
                                            .font(.system(size: 11, weight: .semibold))
                                        Text(link.label)
                                            .font(.system(size: 13, weight: .semibold))
                                            .lineLimit(1)
                                    }
                                    .foregroundStyle(KeelPalette.sigAmberText)
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 4)
                                    .background(
                                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                                            .fill(KeelPalette.sigAmberTint)
                                            .overlay(
                                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                                    .strokeBorder(KeelPalette.sigAmberRing, lineWidth: 0.5)
                                            )
                                    )
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
            }
        }
    }
}

// MARK: - Native UIImagePickerController Camera Wrapper

private struct CameraCapturePicker: UIViewControllerRepresentable {
    @Environment(\.dismiss) private var dismiss
    let onCapture: (UIImage) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ uiViewController: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UINavigationControllerDelegate, UIImagePickerControllerDelegate {
        let parent: CameraCapturePicker

        init(parent: CameraCapturePicker) {
            self.parent = parent
        }

        func imagePickerController(
            _ picker: UIImagePickerController,
            didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
        ) {
            if let image = info[.originalImage] as? UIImage {
                parent.onCapture(image)
            }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            parent.dismiss()
        }
    }
}
