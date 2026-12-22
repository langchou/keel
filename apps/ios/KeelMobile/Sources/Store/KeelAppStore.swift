import Foundation
import Observation
import SwiftUI
import UIKit

// MARK: - Fine-Grained Per-Thread Observable Live Turn Store (Zero Cross-Thread / Full-Tree Re-renders)

@MainActor
@Observable
final class ThreadLiveTurnBox {
    var snapshot: AcpLiveTurnSnapshot?
    /// Mutated ONLY on nil <-> non-nil transitions so ComposerTrailingActionButton never re-renders at 60Hz.
    var isActive: Bool = false
}

@MainActor
@Observable
final class KeelSeqCursorBox {
    /// Isolated inside a dedicated @Observable leaf box so 60Hz seq ticks never re-render parent views.
    var lastAppliedSeq: UInt64 = 0
}

@MainActor
final class KeelLiveTurnStore {
    let seqBox = KeelSeqCursorBox()
    var protectedThreadId: String?
    private var boxes: [String: ThreadLiveTurnBox] = [:]
    private let maxCachedBoxes = 64

    var lastAppliedSeq: UInt64 {
        get { seqBox.lastAppliedSeq }
        set {
            if seqBox.lastAppliedSeq != newValue {
                seqBox.lastAppliedSeq = newValue
            }
        }
    }

    func box(for threadId: String) -> ThreadLiveTurnBox {
        if let existing = boxes[threadId] {
            return existing
        }
        pruneInactiveBoxesIfNeeded()
        let fresh = ThreadLiveTurnBox()
        boxes[threadId] = fresh
        return fresh
    }

    func turn(for threadId: String) -> AcpLiveTurnSnapshot? {
        boxes[threadId]?.snapshot
    }

    func setTurn(_ snapshot: AcpLiveTurnSnapshot?, for threadId: String) {
        let target = box(for: threadId)
        target.snapshot = snapshot
        let activeNow = (snapshot != nil)
        if target.isActive != activeNow {
            target.isActive = activeNow
        }
    }

    func clearAll() {
        for box in boxes.values {
            box.snapshot = nil
            if box.isActive { box.isActive = false }
        }
        boxes.removeAll(keepingCapacity: false)
        seqBox.lastAppliedSeq = 0
    }

    func removeThreads(_ ids: Set<String>) {
        for id in ids {
            if let box = boxes[id] {
                box.snapshot = nil
                if box.isActive { box.isActive = false }
            }
            boxes.removeValue(forKey: id)
        }
    }

    private func pruneInactiveBoxesIfNeeded() {
        guard boxes.count >= maxCachedBoxes else { return }
        for (key, box) in boxes where !box.isActive && key != protectedThreadId {
            boxes.removeValue(forKey: key)
            if boxes.count < maxCachedBoxes / 2 { break }
        }
    }
}

// MARK: - Background Serial Disk Persistence Actor (Off Main Thread)

private actor KeelDiskPersistenceActor {
    func writeProtectedJSON<T: Encodable & Sendable>(_ value: T, to url: URL) {
        do {
            let data = try JSONEncoder().encode(value)
            try data.write(to: url, options: [.atomic, .completeFileProtection])
        } catch {
            // Non-fatal local cache write failure
        }
    }

    func removeFile(at url: URL) {
        try? FileManager.default.removeItem(at: url)
    }
}

// MARK: - Presentation & Thread-Safe Seq Box

struct DecisionSheetPresentation: Identifiable, Equatable {
    let id: String
    let todoSeq: Int
    var titleHint: String
    var detail: BotTodoDetailResult?
    var isLoading: Bool
    var isSubmitting: Bool
    var errorMessage: String?

    init(todoSeq: Int, titleHint: String = "", detail: BotTodoDetailResult? = nil, isLoading: Bool = true) {
        self.id = "todo-\(todoSeq)"
        self.todoSeq = todoSeq
        self.titleHint = titleHint
        self.detail = detail
        self.isLoading = isLoading
        self.isSubmitting = false
        self.errorMessage = nil
    }
}

private final class LockedSeqBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64

    init(_ initial: UInt64 = 0) {
        self.value = initial
    }

    func get() -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return value
    }

    func advance(to newSeq: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard newSeq > value else { return false }
        value = newSeq
        return true
    }

    func set(_ newSeq: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        value = newSeq
    }
}

// MARK: - Main Application Store

@MainActor
final class KeelAppStore: ObservableObject {
    // MARK: Fine-Grained Streaming Store (iOS 17 @Observable)
    let liveTurnStore = KeelLiveTurnStore()

    // MARK: Navigation State
    @Published var selectedTab: KeelRootTab = .chats
    @Published var workSegment: KeelWorkSegment = .todos
    @Published var todoFilter: KeelTodoFilter = .pending
    @Published var chatsPath: [ChatRouteDestination] = []
    @Published var botsPath: [ChatRouteDestination] = []
    @Published var workPath: [SubagentRouteDestination] = []
    @Published var showConnectDetail: Bool = false
    @Published var showQRScanner: Bool = false
    @Published var pendingPairUri: String = ""
    @Published var activeDecisionSheet: DecisionSheetPresentation?
    @Published var isPrivacyShieldActive: Bool = false

    // MARK: Toast & Loading State
    @Published var bannerInfo: String?
    @Published var bannerError: String?
    @Published var isRefreshing: Bool = false
    @Published var isPairing: Bool = false
    @Published var isProbingLatency: Bool = false

    // MARK: Identity & Connection State
    @Published var identity: KeelDeviceIdentity?
    @Published var pairedProfile: PairedMeshProfile?
    @Published var isPreviewMode: Bool = false
    @Published var edgeMeshStatus: MobileMeshStatusResponse?
    @Published var innerTopology: MobileMeshTopology?
    @Published var gatewayOnline: Bool = false
    @Published var workstationOnline: Bool = false
    @Published var gatewayLatencyMs: Int?

    // MARK: Tab 1 (Conversations)
    @Published var projectGroups: [MobileProjectGroup] = []
    @Published var freeSpaceThreads: [MobileThreadSummary] = []

    // MARK: Tab 2 (Bots)
    @Published var bots: [MobileBotChannel] = []

    // MARK: Active Chat Streams (Firewall threads are NEVER persisted to disk)
    @Published var streamsByThread: [String: LoadThreadStreamResult] = [:]
    @Published var imageDraftsByThread: [String: KeelImageDraftState] = [:]
    @Published var activeVisibleThreadId: String? {
        didSet {
            liveTurnStore.protectedThreadId = activeVisibleThreadId
        }
    }
    @Published var activeVisibleThreadIsFirewall: Bool = false

    // MARK: Tab 3 (Todos & Subagents)
    @Published var todos: [MobileBotTodoSummary] = []
    @Published var todoCounts: MobileTodoCounts = MobileTodoCounts(pending: 0, active: 0, done: 0)
    @Published var todoDetailsCache: [Int: BotTodoDetailResult] = [:]
    @Published var runningSubagents: [MobileSubagentSummary] = []
    @Published var completedSubagents: [MobileSubagentSummary] = []

    // MARK: Tab 4 (Settings — Push, SideStore, Appearance)
    @Published var appearanceMode: KeelAppearanceMode = .system {
        didSet { if !isHydratingSettings { schedulePersistSettings() } }
    }
    @Published var barkEnabled: Bool = true {
        didSet { if !isHydratingSettings { schedulePersistSettings() } }
    }
    @Published var barkEndpointUrl: String = ""
    @Published var sideStoreLastSignedAt: Date = Date().addingTimeInterval(-2 * 86_400) {
        didSet { if !isHydratingSettings { schedulePersistSettings() } }
    }
    @Published var sideStoreSourceUrl: String = "" {
        didSet { if !isHydratingSettings { schedulePersistSettings() } }
    }

    let barkPushProvider = SelfHostedBarkPushProvider()
    let apnsPlaceholder = NativeApnsPushProviderPlaceholder()

    // MARK: Private Infrastructure
    private let keychain = KeelKeychainVault()
    private let gateway = KeelGatewayClient()
    private let diskActor = KeelDiskPersistenceActor()
    private let workstationSeqBox = LockedSeqBox(0)
    private let superNodeSeqBox = LockedSeqBox(0)
    private var workstationSeqEpoch: UInt64 = 0
    private var superNodeSeqEpoch: UInt64 = 0
    private var workstationStreamController: MobileEventStreamController?
    private var superNodeStreamController: MobileEventStreamController?
    private var workstationSignalTask: Task<Void, Never>?
    private var superNodeSignalTask: Task<Void, Never>?
    private var superNodeStreamConnected = false

    private var firewallThreadIds: Set<String> = []
    private var firewallTodoSeqs: Set<Int> = []
    private var hasHydratedLiveWorkspaceMetadata = false
    private var hasHydratedLiveTodos = false
    private var streamLruOrder: [String] = []
    private var todoDetailLruOrder: [Int] = []
    private let maxCachedStreams = 16
    private let maxCachedTodoDetails = 32
    private var backgroundEnteredAt: Date?
    private var backgroundPurgeTask: Task<Void, Never>?
    private var backgroundTaskId: UIBackgroundTaskIdentifier = .invalid

    private var isHydratingSettings = false
    private var settingsSaveTask: Task<Void, Never>?
    private var cacheSaveTask: Task<Void, Never>?
    private var seqSaveTask: Task<Void, Never>?
    private var previewReplyTasks: [UUID: Task<Void, Never>] = [:]
    private var debouncedRefreshTasks: [String: (token: UUID, task: Task<Void, Never>)] = [:]
    private var remotePollTasks: [String: (token: UUID, task: Task<Void, Never>)] = [:]

    private let storageDir: URL
    private let settingsFile: URL
    private let nonFirewallCacheFile: URL
    private let seqStateFile: URL

    // MARK: Computed Badges & Summaries

    var isConnectedOrPreview: Bool {
        pairedProfile != nil || isPreviewMode
    }

    var pendingDecisionCount: Int {
        let computed = todos.filter(\.isPendingDecision).count
        return max(computed, todoCounts.pending)
    }

    var runningSubagentCount: Int {
        runningSubagents.count
    }

    var sideStoreStatus: SideStoreResignStatus {
        SideStoreResignStatus.compute(lastSignedAt: sideStoreLastSignedAt)
    }

    var onlineNodeCount: Int {
        if isPreviewMode { return 2 }
        if let topo = innerTopology, topo.onlineCount > 0 { return topo.onlineCount }
        var count = gatewayOnline ? 1 : 0
        if workstationOnline && pairedProfile?.isDirectSuperNode != true {
            count += 1
        }
        return count
    }

    var displaySuperNodeName: String {
        if let name = edgeMeshStatus?.superNode.displayName, !name.isEmpty { return name }
        if let name = pairedProfile?.superNodeName, !name.isEmpty { return name }
        return isPreviewMode ? "vps-supernode" : "SuperNode"
    }

    var displayWorkstationName: String {
        if let ws = edgeMeshStatus?.workstations.first?.displayName, !ws.isEmpty { return ws }
        if let name = pairedProfile?.workstationName, !name.isEmpty { return name }
        return isPreviewMode ? "Workstation-Mac" : "桌面工作站"
    }

    var firewallPolicyDisplayLabel: String {
        if let policy = innerTopology?.firewallMobilePolicy {
            return policy == "metadata_only" ? "严格锁死" : "E2EE 脱敏"
        }
        return "仅限本机"
    }

    var statusPillText: String {
        if isPreviewMode {
            let ms = gatewayLatencyMs ?? 294
            return "预览 · \(ms)ms"
        }
        guard pairedProfile != nil else { return "未配对" }
        if !gatewayOnline { return "重连中" }
        let tag = displaySuperNodeName.uppercased().hasPrefix("HK") ? "HK" : String(displaySuperNodeName.prefix(6))
        if let ms = gatewayLatencyMs {
            return workstationOnline ? "\(tag) · \(ms)ms" : "\(tag) · 主力离线"
        }
        return workstationOnline ? "\(tag) · 在线" : "\(tag) · 主力离线"
    }

    var isStatusHealthy: Bool {
        if isPreviewMode { return true }
        return pairedProfile != nil && gatewayOnline && workstationOnline
    }

    // MARK: Initialization & Teardown

    init() {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let dir = base.appendingPathComponent("KeelMobile", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        self.storageDir = dir
        self.settingsFile = dir.appendingPathComponent("settings_v2.json")
        self.nonFirewallCacheFile = dir.appendingPathComponent("non_firewall_cache_v2.json")
        self.seqStateFile = dir.appendingPathComponent("seq_cursor_v2.json")

        loadSettings()
        self.barkEndpointUrl = keychain.loadBarkEndpoint()
        bootstrapIdentityAndProfile()
    }

    deinit {
        workstationSignalTask?.cancel()
        superNodeSignalTask?.cancel()
        workstationStreamController?.stop()
        superNodeStreamController?.stop()
        backgroundPurgeTask?.cancel()
        settingsSaveTask?.cancel()
        cacheSaveTask?.cancel()
        seqSaveTask?.cancel()
        for t in previewReplyTasks.values { t.cancel() }
        for entry in debouncedRefreshTasks.values { entry.task.cancel() }
        for entry in remotePollTasks.values { entry.task.cancel() }
    }

    private func bootstrapIdentityAndProfile() {
        do {
            self.identity = try keychain.loadOrCreateIdentity()
        } catch {
            self.bannerError = "初始化设备加密身份失败：\(error.localizedDescription)"
        }

        do {
            if let saved = try keychain.loadPairedProfile(as: PairedMeshProfile.self) {
                self.pairedProfile = saved
                loadNonFirewallCache(for: saved.meshId)
                loadSeqCursor(for: saved.meshId)
                Task {
                    await startSessionAndHydrate()
                }
            }
        } catch {
            self.bannerError = "读取 Keychain 配对凭证失败，可尝试重新扫码配对"
        }
    }

    // MARK: - Off-Main-Thread Debounced Persistence (Settings + Non-Firewall Cache + Seq Cursor)

    private struct PersistedSettings: Codable, Sendable {
        var appearanceMode: KeelAppearanceMode
        var barkEnabled: Bool
        var sideStoreLastSignedAt: Date
        var sideStoreSourceUrl: String
    }

    private struct PersistedSeqCursor: Codable, Sendable {
        var meshId: String
        var workstationSeq: UInt64
        var superNodeSeq: UInt64
    }

    private struct NonFirewallDiskCache: Codable, Sendable {
        var meshId: String
        var lastAppliedSeq: UInt64
        var projectGroups: [MobileProjectGroup]
        var freeSpaceThreads: [MobileThreadSummary]
        var bots: [MobileBotChannel]
        var todos: [MobileBotTodoSummary]
    }

    private func loadSettings() {
        isHydratingSettings = true
        defer { isHydratingSettings = false }

        guard let data = try? Data(contentsOf: settingsFile),
              let decoded = try? JSONDecoder().decode(PersistedSettings.self, from: data)
        else { return }
        appearanceMode = decoded.appearanceMode
        barkEnabled = decoded.barkEnabled
        sideStoreLastSignedAt = decoded.sideStoreLastSignedAt
        sideStoreSourceUrl = decoded.sideStoreSourceUrl
    }

    private func schedulePersistSettings() {
        let snapshot = PersistedSettings(
            appearanceMode: appearanceMode,
            barkEnabled: barkEnabled,
            sideStoreLastSignedAt: sideStoreLastSignedAt,
            sideStoreSourceUrl: sideStoreSourceUrl
        )
        let targetUrl = settingsFile
        settingsSaveTask?.cancel()
        settingsSaveTask = Task { [diskActor] in
            try? await Task.sleep(nanoseconds: 250_000_000)
            guard !Task.isCancelled else { return }
            await diskActor.writeProtectedJSON(snapshot, to: targetUrl)
        }
    }

    private func loadSeqCursor(for meshId: String) {
        guard let data = try? Data(contentsOf: seqStateFile),
              let cursor = try? JSONDecoder().decode(PersistedSeqCursor.self, from: data),
              cursor.meshId == meshId
        else { return }
        // `seq_cursor_v2.json` is the authoritative persisted cursor (including downward resets after restart).
        liveTurnStore.lastAppliedSeq = cursor.workstationSeq
        workstationSeqBox.set(cursor.workstationSeq)
        superNodeSeqBox.set(cursor.superNodeSeq)
    }

    private func schedulePersistSeqCursor(immediate: Bool = false) {
        guard let profile = pairedProfile, !isPreviewMode else { return }
        let targetUrl = seqStateFile
        if immediate {
            seqSaveTask?.cancel()
            seqSaveTask = nil
            let cursor = PersistedSeqCursor(
                meshId: profile.meshId,
                workstationSeq: workstationSeqBox.get(),
                superNodeSeq: superNodeSeqBox.get()
            )
            Task { [diskActor] in
                await diskActor.writeProtectedJSON(cursor, to: targetUrl)
            }
            return
        }
        // Coalesce 30-60Hz streaming events into at most one pending timer (zero per-token Task churn).
        guard seqSaveTask == nil else { return }
        let meshId = profile.meshId
        seqSaveTask = Task { [weak self, diskActor] in
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            guard !Task.isCancelled, let self else { return }
            self.seqSaveTask = nil
            guard self.pairedProfile?.meshId == meshId, !self.isPreviewMode else { return }
            let latest = PersistedSeqCursor(
                meshId: meshId,
                workstationSeq: self.workstationSeqBox.get(),
                superNodeSeq: self.superNodeSeqBox.get()
            )
            await diskActor.writeProtectedJSON(latest, to: targetUrl)
        }
    }

    func updateBarkEndpoint(_ urlString: String) {
        let trimmed = urlString.trimmingCharacters(in: .whitespacesAndNewlines)
        barkEndpointUrl = trimmed
        bannerError = nil
        do {
            try keychain.saveBarkEndpoint(trimmed)
            bannerInfo = trimmed.isEmpty ? "已清除自托管 Bark 地址" : "已安全保存自托管 Bark 地址至 Keychain"
        } catch {
            bannerError = "保存 Bark 地址失败：\(error.localizedDescription)"
        }
    }

    func recordSideStoreResignedNow() {
        sideStoreLastSignedAt = Date()
        bannerInfo = "已更新 SideStore 7 天续签计时"
    }

    private func loadNonFirewallCache(for meshId: String) {
        guard let data = try? Data(contentsOf: nonFirewallCacheFile),
              let cache = try? JSONDecoder().decode(NonFirewallDiskCache.self, from: data),
              cache.meshId == meshId
        else { return }

        self.liveTurnStore.lastAppliedSeq = cache.lastAppliedSeq
        self.workstationSeqBox.set(cache.lastAppliedSeq)
        self.projectGroups = cache.projectGroups.filter { !$0.firewall }
        self.freeSpaceThreads = cache.freeSpaceThreads.filter { !$0.firewall }
        self.bots = cache.bots
        self.todos = cache.todos.filter { !$0.firewall }
    }

    private func schedulePersistNonFirewallCache() {
        guard let profile = pairedProfile, !isPreviewMode else { return }
        // Spec 5.3.3: Strictly exclude all firewall == true repos, threads, streams, and todos.
        let safeProjects = projectGroups.compactMap { group -> MobileProjectGroup? in
            guard !group.firewall else { return nil }
            var copy = group
            copy.threads = group.threads.filter { !$0.firewall }
            return copy
        }
        let safeFree = freeSpaceThreads.filter { !$0.firewall }
        let safeTodos = todos.filter { !$0.firewall }

        let cache = NonFirewallDiskCache(
            meshId: profile.meshId,
            lastAppliedSeq: workstationSeqBox.get(),
            projectGroups: safeProjects,
            freeSpaceThreads: safeFree,
            bots: bots,
            todos: safeTodos
        )
        let targetUrl = nonFirewallCacheFile
        cacheSaveTask?.cancel()
        cacheSaveTask = Task { [diskActor] in
            try? await Task.sleep(nanoseconds: 300_000_000)
            guard !Task.isCancelled else { return }
            await diskActor.writeProtectedJSON(cache, to: targetUrl)
        }
    }

    /// Confirmed firewall membership based on explicit metadata (safe to cache permanently in `firewallTodoSeqs`).
    private func isConfirmedTodoFirewall(seq: Int, detail: BotTodoDetailResult? = nil) -> Bool {
        if firewallTodoSeqs.contains(seq) { return true }
        let resolvedDetail = detail ?? todoDetailsCache[seq]
        if resolvedDetail?.todo.firewall == true { return true }
        if todos.first(where: { $0.seq == seq })?.firewall == true { return true }
        if let tid = resolvedDetail?.todo.threadId, !tid.isEmpty, firewallThreadIds.contains(tid) {
            return true
        }
        if let repoId = resolvedDetail?.todo.repoId, !repoId.isEmpty,
           projectGroups.first(where: { $0.repoId == repoId || $0.repoName == repoId })?.firewall == true {
            return true
        }
        return false
    }

    /// Fail-closed firewall classification for Privacy Shield & 60s background purge (Spec 5.3.3).
    /// Fails closed whenever a todo's `repoId` is not present in `projectGroups` (e.g., stripped from non-firewall
    /// disk cache on cold-start Bark deep link) OR before live workspace/todo metadata has hydrated.
    func isTodoFirewall(seq: Int, detail: BotTodoDetailResult? = nil) -> Bool {
        if isConfirmedTodoFirewall(seq: seq, detail: detail) { return true }
        if isPreviewMode { return false }

        let resolvedDetail = detail ?? todoDetailsCache[seq]
        if let repoId = resolvedDetail?.todo.repoId, !repoId.isEmpty {
            // If repoId is unknown (not in projectGroups), it may have been stripped from non_firewall_cache_v2.json -> fail closed!
            guard let group = projectGroups.first(where: { $0.repoId == repoId || $0.repoName == repoId }) else {
                return true
            }
            if group.firewall { return true }
        }

        // Before live workspace & todo metadata hydrate, fail closed for any todo whose firewall status isn't live-verified
        if !hasHydratedLiveWorkspaceMetadata || !hasHydratedLiveTodos {
            return true
        }
        return false
    }

    private var shouldShowPrivacyShield: Bool {
        if activeVisibleThreadIsFirewall { return true }
        if let active = activeDecisionSheet,
           isTodoFirewall(seq: active.todoSeq, detail: active.detail) {
            return true
        }
        return false
    }

    private func recordStreamCache(_ result: LoadThreadStreamResult, for threadId: String) {
        streamsByThread[threadId] = result
        streamLruOrder.removeAll { $0 == threadId }
        streamLruOrder.append(threadId)
        while streamLruOrder.count > maxCachedStreams {
            if let evictIdx = streamLruOrder.firstIndex(where: { $0 != activeVisibleThreadId }) {
                let evicted = streamLruOrder.remove(at: evictIdx)
                streamsByThread.removeValue(forKey: evicted)
            } else {
                break
            }
        }
    }

    private func recordTodoDetailCache(_ detail: BotTodoDetailResult, for seq: Int) {
        todoDetailsCache[seq] = detail
        todoDetailLruOrder.removeAll { $0 == seq }
        todoDetailLruOrder.append(seq)
        while todoDetailLruOrder.count > maxCachedTodoDetails {
            if let evictIdx = todoDetailLruOrder.firstIndex(where: { $0 != activeDecisionSheet?.todoSeq }) {
                let evicted = todoDetailLruOrder.remove(at: evictIdx)
                todoDetailsCache.removeValue(forKey: evicted)
            } else {
                break
            }
        }
    }

    /// Spec 5.3.3: Immediately purge all `firewall == true` streams, parsed caches, todo details, and subagent logs from memory.
    func purgeFirewallMemoryCaches() {
        KeelParsedStreamCache.shared.clearAll()

        var idsToPurge = firewallThreadIds
        for (tid, stream) in streamsByThread where stream.firewall {
            idsToPurge.insert(tid)
        }
        for sub in runningSubagents where sub.firewall {
            idsToPurge.insert(sub.childThreadId)
        }
        for sub in completedSubagents where sub.firewall {
            idsToPurge.insert(sub.childThreadId)
        }

        for tid in idsToPurge {
            streamsByThread.removeValue(forKey: tid)
            streamLruOrder.removeAll { $0 == tid }
            imageDraftsByThread.removeValue(forKey: tid)
        }
        liveTurnStore.removeThreads(idsToPurge)

        let seqsToPurge = todoDetailsCache.keys.filter { seq in
            isTodoFirewall(seq: seq, detail: todoDetailsCache[seq])
        }
        for seq in seqsToPurge {
            todoDetailsCache.removeValue(forKey: seq)
            todoDetailLruOrder.removeAll { $0 == seq }
        }
        for seq in firewallTodoSeqs {
            todoDetailsCache.removeValue(forKey: seq)
            todoDetailLruOrder.removeAll { $0 == seq }
        }
        if let active = activeDecisionSheet,
           isTodoFirewall(seq: active.todoSeq, detail: active.detail) {
            activeDecisionSheet = nil
        }
        runningSubagents = runningSubagents.map { sub in
            guard sub.firewall else { return sub }
            var scrubbed = sub
            scrubbed.steps = []
            scrubbed.recentLogs = []
            scrubbed.pendingQuestion = nil
            return scrubbed
        }
        completedSubagents = completedSubagents.map { sub in
            guard sub.firewall else { return sub }
            var scrubbed = sub
            scrubbed.steps = []
            scrubbed.recentLogs = []
            scrubbed.pendingQuestion = nil
            return scrubbed
        }
    }

    // MARK: - ScenePhase Lifecycle (Privacy Shield + Synchronous BackgroundTask 60s Firewall Purge + sinceSeq Reconnect)

    func handleScenePhaseChange(_ phase: ScenePhase) {
        switch phase {
        case .inactive:
            if shouldShowPrivacyShield {
                isPrivacyShieldActive = true
            }

        case .background:
            if shouldShowPrivacyShield {
                isPrivacyShieldActive = true
            }
            schedulePersistSeqCursor(immediate: true)
            backgroundEnteredAt = Date()
            backgroundPurgeTask?.cancel()
            endBackgroundPurgeAssertion()

            // Acquire OS background execution assertion and execute purge + endBackgroundTask SYNCHRONOUSLY on expiry
            backgroundTaskId = UIApplication.shared.beginBackgroundTask(withName: "KeelFirewallMemoryPurge") { [weak self] in
                if Thread.isMainThread {
                    MainActor.assumeIsolated {
                        self?.purgeFirewallMemoryCaches()
                        self?.endBackgroundPurgeAssertion()
                    }
                } else {
                    DispatchQueue.main.sync {
                        MainActor.assumeIsolated {
                            self?.purgeFirewallMemoryCaches()
                            self?.endBackgroundPurgeAssertion()
                        }
                    }
                }
            }
            backgroundPurgeTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 60_000_000_000)
                guard !Task.isCancelled else { return }
                await MainActor.run {
                    self?.purgeFirewallMemoryCaches()
                    self?.endBackgroundPurgeAssertion()
                }
            }

        case .active:
            isPrivacyShieldActive = false
            backgroundPurgeTask?.cancel()
            backgroundPurgeTask = nil
            endBackgroundPurgeAssertion()

            if let entered = backgroundEnteredAt, Date().timeIntervalSince(entered) >= 60 {
                purgeFirewallMemoryCaches()
            }
            backgroundEnteredAt = nil

            if pairedProfile != nil && !isPreviewMode {
                workstationStreamController?.reconnectImmediately()
                superNodeStreamController?.reconnectImmediately()
                Task {
                    await probeMeshStatus(silent: true)
                    if let activeTid = activeVisibleThreadId {
                        let isKnownSubagent = runningSubagents.contains(where: { $0.childThreadId == activeTid })
                            || completedSubagents.contains(where: { $0.childThreadId == activeTid })
                            || workPath.last?.childThreadId == activeTid
                        if isKnownSubagent {
                            await refreshSubagents(silent: true)
                            await fetchLiveTurnSnapshot(threadId: activeTid, routeToSuperNode: false)
                        } else {
                            await refreshThreadAfterReconnect(threadId: activeTid)
                        }
                    } else if selectedTab == .work {
                        await refreshSubagents(silent: true)
                    }
                }
            }

        @unknown default:
            break
        }
    }

    private func endBackgroundPurgeAssertion() {
        if backgroundTaskId != .invalid {
            UIApplication.shared.endBackgroundTask(backgroundTaskId)
            backgroundTaskId = .invalid
        }
    }

    // MARK: - Deep Link Routing (Spec 4.2)

    func handleDeepLink(_ url: URL) {
        switch KeelDeepLinkRouter.parse(url) {
        case .failure(let error):
            bannerError = error.localizedDescription

        case .success(let target):
            applyDeepLinkTarget(target)
        }
    }

    func applyDeepLinkTarget(_ target: KeelDeepLinkTarget) {
        switch target {
        case .todo(let seq):
            selectedTab = .work
            workSegment = .todos
            todoFilter = .pending
            openDecisionSheet(todoSeq: seq)

        case .thread(let threadId):
            if let sub = runningSubagents.first(where: { $0.childThreadId == threadId })
                ?? completedSubagents.first(where: { $0.childThreadId == threadId }) {
                selectedTab = .work
                workSegment = .subtasks
                workPath = [SubagentRouteDestination(childThreadId: sub.childThreadId, focusComposer: false)]
                return
            }
            if let bot = bots.first(where: { $0.threadId == threadId }) {
                openBotChat(bot)
                return
            }
            let route = makeRouteForThreadId(threadId)
            selectedTab = .chats
            chatsPath = [route]

        case .bot(let normalizedHandle):
            selectedTab = .bots
            if let bot = bots.first(where: { $0.handle.lowercased() == normalizedHandle.lowercased() }) {
                openBotChat(bot)
            } else if let hosted = edgeMeshStatus?.superNode.hostedBots.first(where: {
                $0.handle.lowercased() == normalizedHandle.lowercased()
            }) {
                let route = ChatRouteDestination(
                    threadId: "bot-direct:\(hosted.id)",
                    title: hosted.name,
                    subtitle: "\(hosted.handle) · \(displaySuperNodeName)",
                    backLabel: "Bot",
                    engine: hosted.engine,
                    agentHandle: hosted.handle,
                    isBot: true,
                    isRemoteSuperNode: true,
                    firewall: false,
                    firewallLocked: false
                )
                botsPath = [route]
            } else if pairedProfile != nil && !isPreviewMode {
                Task { [weak self] in
                    await self?.resolveAndOpenBotDeepLink(normalizedHandle: normalizedHandle)
                }
            } else {
                bannerError = "未找到专职 Bot \(normalizedHandle)，请先配对或进入预览模式"
            }

        case .mobilePair(let rawUri, _):
            selectedTab = .settings
            showConnectDetail = true
            pendingPairUri = rawUri
            showQRScanner = true
        }
    }

    func openBotChat(_ bot: MobileBotChannel) {
        selectedTab = .bots
        let route = ChatRouteDestination(
            threadId: bot.threadId,
            title: bot.name,
            subtitle: "\(bot.handle) · \(bot.hostNodeName.isEmpty ? (bot.isRemoteSuperNode ? displaySuperNodeName : displayWorkstationName) : bot.hostNodeName)",
            backLabel: "Bot",
            engine: bot.engine,
            agentHandle: bot.handle,
            isBot: true,
            isRemoteSuperNode: bot.isRemoteSuperNode,
            firewall: false,
            firewallLocked: false
        )
        botsPath = [route]
    }

    private func resolveAndOpenBotDeepLink(normalizedHandle: String) async {
        if edgeMeshStatus == nil {
            await probeMeshStatus(silent: true)
        }
        await refreshBots(silent: true)
        if let bot = bots.first(where: { $0.handle.lowercased() == normalizedHandle.lowercased() }) {
            openBotChat(bot)
            return
        }
        if let hosted = edgeMeshStatus?.superNode.hostedBots.first(where: {
            $0.handle.lowercased() == normalizedHandle.lowercased()
        }) {
            let route = ChatRouteDestination(
                threadId: "bot-direct:\(hosted.id)",
                title: hosted.name,
                subtitle: "\(hosted.handle) · \(displaySuperNodeName)",
                backLabel: "Bot",
                engine: hosted.engine,
                agentHandle: hosted.handle,
                isBot: true,
                isRemoteSuperNode: true,
                firewall: false,
                firewallLocked: false
            )
            botsPath = [route]
            return
        }
        bannerError = "未找到专职 Bot \(normalizedHandle)"
    }

    private func makeRouteForThreadId(_ threadId: String) -> ChatRouteDestination {
        for group in projectGroups {
            if let t = group.threads.first(where: { $0.id == threadId }) {
                let isFirewall = t.firewall || group.firewall
                let sub = isFirewall ? "\(group.repoName) · 防火墙隔离" : "\(group.repoName) · \(t.branch ?? "main")"
                return ChatRouteDestination(
                    threadId: t.id,
                    title: t.title,
                    subtitle: sub,
                    backLabel: "对话",
                    engine: t.engine,
                    agentHandle: nil,
                    isBot: false,
                    isRemoteSuperNode: false,
                    firewall: isFirewall,
                    firewallLocked: t.firewallLocked || (isFirewall && group.firewallMobilePolicy == "metadata_only")
                )
            }
        }
        if let free = freeSpaceThreads.first(where: { $0.id == threadId }) {
            return ChatRouteDestination(
                threadId: free.id,
                title: free.title,
                subtitle: "自由空间 · 无仓库绑定",
                backLabel: "对话",
                engine: free.engine,
                agentHandle: nil,
                isBot: false,
                isRemoteSuperNode: false,
                firewall: false,
                firewallLocked: false
            )
        }
        return ChatRouteDestination(
            threadId: threadId,
            title: "会话详情",
            subtitle: threadId,
            backLabel: "对话",
            engine: "AGY",
            agentHandle: nil,
            isBot: false,
            isRemoteSuperNode: false,
            firewall: false,
            firewallLocked: false
        )
    }

    // MARK: - Pairing & Clean State Teardown (Spec 2.2)

    private func resetSessionMemoryAndTasks(removeDiskCache: Bool) {
        workstationSignalTask?.cancel()
        workstationSignalTask = nil
        superNodeSignalTask?.cancel()
        superNodeSignalTask = nil
        workstationStreamController?.stop()
        workstationStreamController = nil
        superNodeStreamController?.stop()
        superNodeStreamController = nil
        superNodeStreamConnected = false

        backgroundPurgeTask?.cancel()
        backgroundPurgeTask = nil
        endBackgroundPurgeAssertion()
        cacheSaveTask?.cancel()
        cacheSaveTask = nil
        seqSaveTask?.cancel()
        seqSaveTask = nil
        for t in previewReplyTasks.values { t.cancel() }
        previewReplyTasks.removeAll()
        for entry in debouncedRefreshTasks.values { entry.task.cancel() }
        debouncedRefreshTasks.removeAll()
        for entry in remotePollTasks.values { entry.task.cancel() }
        remotePollTasks.removeAll()

        purgeFirewallMemoryCaches()
        KeelParsedStreamCache.shared.clearAll()

        if removeDiskCache {
            let cacheUrl = nonFirewallCacheFile
            let seqUrl = seqStateFile
            Task { [diskActor] in
                await diskActor.removeFile(at: cacheUrl)
                await diskActor.removeFile(at: seqUrl)
            }
        }

        edgeMeshStatus = nil
        innerTopology = nil
        projectGroups = []
        freeSpaceThreads = []
        bots = []
        todos = []
        todoCounts = MobileTodoCounts(pending: 0, active: 0, done: 0)
        runningSubagents = []
        completedSubagents = []
        streamsByThread = [:]
        streamLruOrder = []
        liveTurnStore.clearAll()
        imageDraftsByThread = [:]
        todoDetailsCache = [:]
        todoDetailLruOrder = []
        activeDecisionSheet = nil
        firewallThreadIds = []
        firewallTodoSeqs = []
        hasHydratedLiveWorkspaceMetadata = false
        hasHydratedLiveTodos = false
        chatsPath = []
        botsPath = []
        workPath = []
        workstationSeqBox.set(0)
        superNodeSeqBox.set(0)
        workstationSeqEpoch &+= 1
        superNodeSeqEpoch &+= 1
    }

    func pairWithTicket(uri: String, gatewayUrlOverride: String? = nil) async -> Bool {
        guard let identity else {
            bannerError = "设备加密密钥尚未就绪"
            return false
        }
        isPairing = true
        bannerError = nil
        defer { isPairing = false }

        do {
            let ticket = try MobilePairTicketV2.parse(uri: uri)
            if ticket.isExpired() {
                bannerError = "配对票据已过期，请在桌面端重新生成一次性二维码"
                return false
            }

            let deviceName = UIDevice.current.name
            let (profile, rttMs) = try await gateway.pair(
                ticket: ticket,
                gatewayUrlOverride: gatewayUrlOverride,
                identity: identity,
                deviceName: deviceName
            )

            try keychain.savePairedProfile(profile)

            // Wipe any previous node's in-memory firewall streams and disk cache cleanly before activating new profile
            resetSessionMemoryAndTasks(removeDiskCache: true)

            isPreviewMode = false
            pairedProfile = profile
            gatewayLatencyMs = rttMs
            gatewayOnline = true
            workstationOnline = true
            pendingPairUri = ""

            await startSessionAndHydrate()
            bannerInfo = "配对成功（核对码 \(profile.sasCode)）"
            return true
        } catch {
            bannerError = "配对失败：\(error.localizedDescription)"
            return false
        }
    }

    func disconnectAndUnpair() {
        try? keychain.deletePairedProfile()
        resetSessionMemoryAndTasks(removeDiskCache: true)
        pairedProfile = nil
        isPreviewMode = false
        gatewayOnline = false
        workstationOnline = false
        gatewayLatencyMs = nil
        bannerInfo = "已断开配对并清除本地敏感缓存"
    }

    // MARK: - Live Session Hydration & Dual WebSocket Streams (Workstation + Remote SuperNode)

    func startSessionAndHydrate() async {
        guard let profile = pairedProfile, let identity else { return }

        workstationSignalTask?.cancel()
        workstationSignalTask = nil
        superNodeSignalTask?.cancel()
        superNodeSignalTask = nil
        workstationStreamController?.stop()
        superNodeStreamController?.stop()
        superNodeStreamConnected = false

        let wsController = MobileEventStreamController(
            profile: profile,
            identity: identity,
            routeToSuperNode: profile.isDirectSuperNode,
            getSinceSeq: { [workstationSeqBox] in workstationSeqBox.get() }
        )
        workstationStreamController = wsController
        let primaryIsSuper = profile.isDirectSuperNode
        workstationSignalTask = Task { @MainActor [weak self] in
            for await signal in wsController.signals {
                guard !Task.isCancelled, let self else { break }
                self.handleStreamSignal(signal, isSuperNodeStream: primaryIsSuper)
            }
        }
        wsController.start()

        // Dual stream: if paired through Workstation, also keep an independent FIFO WSS stream to SuperNode
        // so SuperNode-hosted resident bots (e.g. @ops-vps) stream live even while Workstation is asleep!
        if !profile.isDirectSuperNode {
            let snController = MobileEventStreamController(
                profile: profile,
                identity: identity,
                routeToSuperNode: true,
                getSinceSeq: { [superNodeSeqBox] in superNodeSeqBox.get() }
            )
            superNodeStreamController = snController
            superNodeSignalTask = Task { @MainActor [weak self] in
                for await signal in snController.signals {
                    guard !Task.isCancelled, let self else { break }
                    self.handleStreamSignal(signal, isSuperNodeStream: true)
                }
            }
            snController.start()
        }

        await refreshAllData()
    }

    func refreshAllData() async {
        if isPreviewMode {
            gatewayLatencyMs = 282 + Int.random(in: 0...18)
            return
        }
        guard pairedProfile != nil else { return }
        isRefreshing = true
        defer { isRefreshing = false }

        await probeMeshStatus(silent: true)

        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.refreshWorkspaceThreads(silent: true) }
            group.addTask { await self.refreshBots(silent: true) }
            group.addTask { await self.refreshBotTodos(silent: true) }
            group.addTask { await self.refreshSubagents(silent: true) }
            group.addTask { await self.refreshInnerTopology(silent: true) }
        }
    }

    func probeMeshStatus(silent: Bool = false) async {
        if isPreviewMode {
            isProbingLatency = true
            try? await Task.sleep(nanoseconds: 250_000_000)
            let ms = 282 + Int.random(in: 0...18)
            gatewayLatencyMs = ms
            isProbingLatency = false
            if !silent {
                bannerInfo = "\(displaySuperNodeName) 测速完成：\(ms)ms"
            }
            return
        }
        guard let profile = pairedProfile, let identity else { return }
        isProbingLatency = true
        defer { isProbingLatency = false }

        do {
            let (status, rttMs) = try await gateway.fetchMeshStatus(profile: profile, identity: identity)
            edgeMeshStatus = status
            gatewayLatencyMs = rttMs
            gatewayOnline = status.superNode.online
            if profile.isDirectSuperNode {
                workstationOnline = status.superNode.online
            } else {
                let matched = status.workstations.first(where: { $0.nodeId.lowercased() == profile.workstationNodeId })
                workstationOnline = matched?.online ?? false
            }
            mergeHostedSuperNodeBots(from: status)
            if !silent {
                bannerInfo = "\(displaySuperNodeName) 测速完成：\(rttMs)ms"
            }
        } catch {
            gatewayOnline = false
            if !silent {
                bannerError = "节点测速失败：\(error.localizedDescription)"
            }
        }
    }

    private func mergeHostedSuperNodeBots(from status: MobileMeshStatusResponse) {
        let superName = status.superNode.displayName
        let superId = status.superNode.nodeId
        for hosted in status.superNode.hostedBots {
            if !bots.contains(where: { $0.id == hosted.id || $0.handle.lowercased() == hosted.handle.lowercased() }) {
                let badge = String(hosted.handle.trimmingCharacters(in: CharacterSet(charactersIn: "@")).prefix(1)).uppercased()
                bots.append(MobileBotChannel(
                    id: hosted.id,
                    name: hosted.name,
                    handle: hosted.handle,
                    badge: badge.isEmpty ? "H" : badge,
                    isChief: false,
                    hostNodeId: superId,
                    hostNodeName: superName,
                    isRemoteSuperNode: true,
                    engine: hosted.engine,
                    threadId: "bot-direct:\(hosted.id)",
                    status: hosted.status,
                    lastActivitySnippet: "\(superName) 常驻节点在线",
                    updatedAt: KeelTimeFormat.isoNow()
                ))
            }
        }
    }

    // MARK: - RPC Wrappers (14 Whitelisted Methods / 16 Branches)

    private struct SeqCursorSnapshot {
        let seq: UInt64
        let epoch: UInt64
    }

    private func currentSeq(isSuperNode: Bool) -> SeqCursorSnapshot {
        if isSuperNode && pairedProfile?.isDirectSuperNode != true {
            return SeqCursorSnapshot(seq: superNodeSeqBox.get(), epoch: superNodeSeqEpoch)
        }
        return SeqCursorSnapshot(seq: workstationSeqBox.get(), epoch: workstationSeqEpoch)
    }

    /// Reconciles `latestSeq` from RPC responses using causal happens-before + monotonic reset epoch:
    /// - `cursorBeforeRpc` is sampled BEFORE sending the HTTP RPC (prevents in-flight WS frames from triggering rollback).
    /// - `epoch` increments on every downward reset (RPC reconciliation, `.replayGap`, or session reset) so concurrent
    ///   in-flight RPCs from the old epoch (e.g. 5-way `refreshAllData()`) become strict no-ops after the first reset.
    private func reconcileRpcLatestSeq(_ rpcLatestSeq: UInt64?, cursorBeforeRpc: SeqCursorSnapshot, isSuperNode: Bool) {
        guard let latest = rpcLatestSeq, !isPreviewMode else { return }
        let useSuperStream = isSuperNode && pairedProfile?.isDirectSuperNode != true
        let currentEpoch = useSuperStream ? superNodeSeqEpoch : workstationSeqEpoch
        guard cursorBeforeRpc.epoch == currentEpoch else { return }
        guard latest < cursorBeforeRpc.seq else { return }

        if useSuperStream {
            superNodeSeqEpoch &+= 1
            superNodeSeqBox.set(latest)
            schedulePersistSeqCursor()
            superNodeStreamController?.reconnectImmediately()
        } else {
            workstationSeqEpoch &+= 1
            workstationSeqBox.set(latest)
            liveTurnStore.lastAppliedSeq = latest
            schedulePersistSeqCursor()
            workstationStreamController?.reconnectImmediately()
        }
    }

    private struct ListThreadsParams: Encodable, Sendable {
        let search: String?
        let limitPerGroup: Int
    }

    func refreshWorkspaceThreads(search: String? = nil, silent: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (res, latestSeq, rtt) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "list_workspace_threads",
                params: ListThreadsParams(search: search, limitPerGroup: 30),
                responseType: ListWorkspaceThreadsResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            gatewayLatencyMs = rtt
            workstationOnline = true

            projectGroups = res.projectGroups
            freeSpaceThreads = res.freeSpace
            for group in res.projectGroups where group.firewall {
                for t in group.threads {
                    firewallThreadIds.insert(t.id)
                }
            }
            for t in res.freeSpace where t.firewall {
                firewallThreadIds.insert(t.id)
            }
            if search == nil || search?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == true {
                hasHydratedLiveWorkspaceMetadata = true
            }
            schedulePersistNonFirewallCache()
        } catch {
            handleRpcError(error, context: "加载会话列表", silent: silent)
        }
    }

    private struct CreateThreadParams: Encodable, Sendable {
        let repoId: String?
        let title: String?
        let engine: String
    }

    func createWorkspaceThread(repoId: String?, title: String, engine: KeelEngineId) async -> ChatRouteDestination? {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveTitle = cleanTitle.isEmpty ? "新对话" : cleanTitle

        if isPreviewMode {
            let newId = "preview-thread-\(UUID().uuidString.prefix(6).lowercased())"
            let summary = MobileThreadSummary(
                id: newId,
                title: effectiveTitle,
                branch: repoId == nil ? nil : "main",
                engine: engine.rawValue,
                status: "idle",
                snippet: "已创建新对话，输入指令开始协作",
                updatedAt: KeelTimeFormat.isoNow()
            )
            if let repoId, let idx = projectGroups.firstIndex(where: { $0.repoId == repoId }) {
                projectGroups[idx].threads.insert(summary, at: 0)
            } else {
                freeSpaceThreads.insert(summary, at: 0)
            }
            streamsByThread[newId] = LoadThreadStreamResult(
                threadId: newId,
                title: effectiveTitle,
                repoName: projectGroups.first(where: { $0.repoId == repoId })?.repoName,
                branch: repoId == nil ? nil : "main"
            )
            bannerInfo = "已创建会话「\(effectiveTitle)」"
            return makeRouteForThreadId(newId)
        }

        guard let profile = pairedProfile, let identity else { return nil }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (created, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "create_workspace_thread",
                params: CreateThreadParams(repoId: repoId, title: effectiveTitle, engine: engine.rawValue),
                responseType: MobileThreadSummary.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            await refreshWorkspaceThreads(silent: true)
            bannerInfo = "已新建会话「\(created.title)」"
            return makeRouteForThreadId(created.id)
        } catch {
            handleRpcError(error, context: "新建会话", silent: false)
            return nil
        }
    }

    func refreshBots(silent: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }

        var merged: [MobileBotChannel] = []
        var primaryError: Error?

        // 1. Fetch primary target bots (Workstation or direct SuperNode)
        let primaryCursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (res, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "list_bots",
                params: EmptyParams(),
                responseType: ListBotsResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: primaryCursorBefore, isSuperNode: profile.isDirectSuperNode)
            merged = res.bots
        } catch {
            primaryError = error
            // Preserve previously known workstation bots while workstation is offline so they remain visible with "离线" badge
            if !profile.isDirectSuperNode {
                merged = bots.filter { !$0.isRemoteSuperNode }
            }
        }

        // 2. Also fetch SuperNode hosted bots directly so canonical threadId stays accurate even when Workstation is asleep
        if !profile.isDirectSuperNode {
            let superCursorBefore = currentSeq(isSuperNode: true)
            if let (superRes, superSeq, _) = try? await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: true,
                method: "list_bots",
                params: EmptyParams(),
                responseType: ListBotsResult.self
            ) {
                reconcileRpcLatestSeq(superSeq, cursorBeforeRpc: superCursorBefore, isSuperNode: true)
                let fallbackHostName = displaySuperNodeName
                for remoteBot in superRes.bots {
                    let normalized = MobileBotChannel(
                        id: remoteBot.id,
                        name: remoteBot.name,
                        handle: remoteBot.handle,
                        badge: remoteBot.badge,
                        isChief: remoteBot.isChief,
                        hostNodeId: remoteBot.hostNodeId.isEmpty ? profile.superNodeId : remoteBot.hostNodeId,
                        hostNodeName: remoteBot.hostNodeName.isEmpty ? fallbackHostName : remoteBot.hostNodeName,
                        isRemoteSuperNode: true,
                        engine: remoteBot.engine,
                        modelId: remoteBot.modelId,
                        effort: remoteBot.effort,
                        threadId: remoteBot.threadId,
                        status: remoteBot.status,
                        pendingDecisionCount: remoteBot.pendingDecisionCount,
                        runningSubagentCount: remoteBot.runningSubagentCount,
                        lastActivitySnippet: remoteBot.lastActivitySnippet,
                        updatedAt: remoteBot.updatedAt
                    )
                    if let idx = merged.firstIndex(where: {
                        $0.id == normalized.id || $0.handle.lowercased() == normalized.handle.lowercased()
                    }) {
                        merged[idx] = normalized
                    } else {
                        merged.append(normalized)
                    }
                }
            }
        }

        if !merged.isEmpty {
            bots = merged
            if let status = edgeMeshStatus {
                mergeHostedSuperNodeBots(from: status)
            }
            schedulePersistNonFirewallCache()
        } else if let status = edgeMeshStatus {
            mergeHostedSuperNodeBots(from: status)
        }

        if let err = primaryError {
            handleRpcError(err, context: "加载 Bot 频道", silent: silent || !merged.isEmpty)
        }
    }

    private struct LoadStreamParams: Encodable, Sendable {
        let threadId: String
        let limit: Int
        let beforeSeq: UInt64?
    }

    func loadThreadStream(
        threadId: String,
        beforeSeq: UInt64? = nil,
        routeToSuperNode: Bool = false,
        silent: Bool = false
    ) async {
        if isPreviewMode { return }
        guard let profile = pairedProfile, let identity else { return }
        let useSuper = routeToSuperNode || profile.isDirectSuperNode
        let cursorBefore = currentSeq(isSuperNode: useSuper)

        do {
            let (res, latestSeq, rtt) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: useSuper,
                method: "load_thread_stream",
                params: LoadStreamParams(threadId: threadId, limit: 40, beforeSeq: beforeSeq),
                responseType: LoadThreadStreamResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: useSuper)
            gatewayLatencyMs = rtt

            if res.firewall {
                firewallThreadIds.insert(threadId)
            }

            if beforeSeq != nil, var existing = streamsByThread[threadId] {
                let existingIds = Set(existing.items.map(\.id))
                let prepended = res.items.filter { !existingIds.contains($0.id) }
                existing.items = prepended + existing.items
                recordStreamCache(
                    LoadThreadStreamResult(
                        threadId: existing.threadId,
                        title: res.title,
                        repoName: res.repoName,
                        branch: res.branch,
                        firewall: res.firewall,
                        firewallMobilePolicy: res.firewallMobilePolicy,
                        items: existing.items,
                        totalCount: res.totalCount,
                        hasMore: res.hasMore,
                        oldestSeq: res.oldestSeq,
                        liveTurn: res.liveTurn,
                        reminderStrip: res.reminderStrip
                    ),
                    for: threadId
                )
            } else {
                recordStreamCache(res, for: threadId)
            }

            if let live = res.liveTurn {
                liveTurnStore.setTurn(live, for: threadId)
            } else if beforeSeq == nil {
                // Only clear live turn if we don't have a newer locally started turn
                if let existing = liveTurnStore.turn(for: threadId),
                   Date().timeIntervalSince1970 * 1000 - Double(existing.startedAtMs) > 2_000 {
                    liveTurnStore.setTurn(nil, for: threadId)
                }
            }
        } catch {
            handleRpcError(error, context: "加载消息流", silent: silent)
        }
    }

    private struct ThreadIdParam: Encodable, Sendable {
        let threadId: String
    }

    func fetchLiveTurnSnapshot(threadId: String, routeToSuperNode: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let useSuper = routeToSuperNode || profile.isDirectSuperNode
        let cursorBefore = currentSeq(isSuperNode: useSuper)
        do {
            let (res, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: useSuper,
                method: "get_live_turn_snapshot",
                params: ThreadIdParam(threadId: threadId),
                responseType: LiveTurnSnapshotResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: useSuper)
            liveTurnStore.setTurn(res.liveTurn, for: threadId)
        } catch {
            // Silent background sync error
        }
    }

    // MARK: Atomic Image Drafts & Sending Prompts with Failure Rollback (Spec 3.3.5)

    func imageDraft(for threadId: String) -> KeelImageDraftState {
        imageDraftsByThread[threadId] ?? KeelImageDraftState()
    }

    func addImageToDraft(threadId: String, processed: KeelImageProcessor.ProcessedImage) {
        var draft = imageDraftsByThread[threadId] ?? KeelImageDraftState()
        do {
            let item = try draft.appendImage(
                name: processed.suggestedFilename,
                mimeType: processed.mimeType,
                data: processed.data,
                thumbnailData: processed.thumbnailData
            )
            imageDraftsByThread[threadId] = draft
            bannerInfo = "已附加原子图片芯片 \(item.placeholderToken)"
        } catch {
            bannerError = error.localizedDescription
        }
    }

    func removeImageFromDraft(threadId: String, itemId: String) {
        var draft = imageDraftsByThread[threadId] ?? KeelImageDraftState()
        let removedLabel = draft.items.first(where: { $0.id == itemId })?.placeholderToken
        draft.removeImage(id: itemId)
        imageDraftsByThread[threadId] = draft
        if let removedLabel {
            bannerInfo = "已移除 \(removedLabel)"
        }
    }

    /// Returns `true` if dispatched cleanly; returns `false` and restores optimistic state + draft on failure.
    @discardableResult
    func sendPrompt(
        destination: ChatRouteDestination,
        rawText: String,
        reusedOperationId: String? = nil
    ) async -> Bool {
        let draft = imageDraftsByThread[destination.threadId] ?? KeelImageDraftState()
        let composedText = draft.composePromptText(userText: rawText)
        guard !composedText.isEmpty else { return false }

        let nowClock = KeelTimeFormat.clockNow()
        let optimisticAttachments = draft.items.map { item in
            MobileStreamAttachment(
                id: item.id,
                kind: "image",
                path: "attachment://\(item.attachmentId ?? item.id)",
                name: item.name,
                mimeType: item.mimeType,
                isDirectory: false,
                imageIndex: item.imageIndex
            )
        }
        let optimisticId = "opt-\(UUID().uuidString.lowercased())"
        let optimisticEntry = MobileStreamEntry(
            seq: (streamsByThread[destination.threadId]?.items.last?.seq ?? 0) + 1,
            item: MobileStreamItem(
                type: "user",
                id: optimisticId,
                time: nowClock,
                text: composedText,
                attachments: optimisticAttachments
            )
        )

        var currentStream = streamsByThread[destination.threadId] ?? LoadThreadStreamResult(
            threadId: destination.threadId,
            title: destination.title,
            firewall: destination.firewall
        )
        currentStream.items.append(optimisticEntry)
        streamsByThread[destination.threadId] = currentStream
        imageDraftsByThread[destination.threadId]?.clear()

        if isPreviewMode {
            let live = AcpLiveTurnSnapshot(
                threadId: destination.threadId,
                engine: destination.engine,
                author: destination.agentHandle ?? "@chief",
                phase: "streaming",
                text: "",
                thought: "已接收指令并核对幂等键，准备写入执行队列。"
            )
            liveTurnStore.setTurn(live, for: destination.threadId)
            let taskId = UUID()
            let task = Task { [weak self] in
                defer {
                    Task { @MainActor [weak self] in
                        self?.previewReplyTasks.removeValue(forKey: taskId)
                    }
                }
                try? await Task.sleep(nanoseconds: 750_000_000)
                guard !Task.isCancelled, let self, self.isPreviewMode else { return }
                self.liveTurnStore.setTurn(nil, for: destination.threadId)
                let reply = MobileStreamEntry(
                    seq: optimisticEntry.seq + 1,
                    item: MobileStreamItem(
                        type: "assistant",
                        time: KeelTimeFormat.clockNow(),
                        text: "已收到指令（幂等键已绑定），已同步至 \(self.displayWorkstationName) 执行队列。",
                        engine: destination.engine,
                        author: destination.agentHandle ?? "@chief",
                        thought: "已核对上下文并分配至对应执行轨道。",
                        thoughtSec: 1.2
                    )
                )
                self.streamsByThread[destination.threadId]?.items.append(reply)
            }
            previewReplyTasks[taskId] = task
            return true
        }

        guard let profile = pairedProfile, let identity else {
            rollbackOptimisticPrompt(threadId: destination.threadId, entryId: optimisticId, restoreDraft: draft)
            return false
        }
        let routeSuper = destination.isRemoteSuperNode || profile.isDirectSuperNode
        let opId = reusedOperationId ?? UUID().uuidString.lowercased()

        // Perform Base64 encoding & network upload off MainActor inside KeelGatewayClient actor;
        // persist uploaded attachmentIds onto updatedDraft so retrying a failed multi-image send skips already-uploaded images.
        var updatedDraft = draft
        var attachmentRefs: [AttachmentRefParam] = []
        var rawInlineItems: [KeelImageDraftItem] = []

        if updatedDraft.items.count == 1 && updatedDraft.items[0].attachmentId == nil {
            rawInlineItems = updatedDraft.items
        } else {
            for item in updatedDraft.items {
                if let alreadyUploadedId = item.attachmentId {
                    attachmentRefs.append(AttachmentRefParam(
                        attachmentId: alreadyUploadedId,
                        name: item.name,
                        mimeType: item.mimeType,
                        imageIndex: item.imageIndex
                    ))
                    continue
                }
                do {
                    let (uploaded, _, _) = try await gateway.uploadAttachmentRaw(
                        profile: profile,
                        identity: identity,
                        routeToSuperNode: routeSuper,
                        clientUploadId: item.id,
                        name: item.name,
                        mimeType: item.mimeType,
                        rawData: item.data,
                        imageIndex: item.imageIndex
                    )
                    updatedDraft.markUploaded(id: item.id, attachmentId: uploaded.attachmentId)
                    attachmentRefs.append(AttachmentRefParam(
                        attachmentId: uploaded.attachmentId,
                        name: uploaded.name,
                        mimeType: uploaded.mimeType,
                        imageIndex: uploaded.imageIndex ?? item.imageIndex
                    ))
                } catch {
                    rollbackOptimisticPrompt(threadId: destination.threadId, entryId: optimisticId, restoreDraft: updatedDraft)
                    handleRpcError(error, context: "上传图片 \(item.placeholderToken)", silent: false)
                    return false
                }
            }
        }

        let enqueueCursorBefore = currentSeq(isSuperNode: routeSuper)
        do {
            let (_, latestSeq, _) = try await gateway.enqueuePromptWithRawImages(
                profile: profile,
                identity: identity,
                routeToSuperNode: routeSuper,
                threadId: destination.threadId,
                clientOperationId: opId,
                text: composedText,
                engine: destination.engine,
                agentHandle: destination.agentHandle,
                attachmentRefs: attachmentRefs,
                rawInlineImages: rawInlineItems
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: enqueueCursorBefore, isSuperNode: routeSuper)
            if liveTurnStore.turn(for: destination.threadId) == nil {
                liveTurnStore.setTurn(
                    AcpLiveTurnSnapshot(
                        threadId: destination.threadId,
                        engine: destination.engine,
                        author: destination.agentHandle,
                        phase: "thinking"
                    ),
                    for: destination.threadId
                )
            }
            // Fallback poll if SuperNode WS isn't connected so remote bot never stalls
            if routeSuper && !superNodeStreamConnected {
                startFallbackLiveTurnPoll(threadId: destination.threadId, routeToSuperNode: true)
            }
            return true
        } catch {
            rollbackOptimisticPrompt(threadId: destination.threadId, entryId: optimisticId, restoreDraft: updatedDraft)
            handleRpcError(error, context: "发送消息", silent: false)
            return false
        }
    }

    private func rollbackOptimisticPrompt(threadId: String, entryId: String, restoreDraft: KeelImageDraftState) {
        if var stream = streamsByThread[threadId] {
            stream.items.removeAll { $0.item.id == entryId }
            streamsByThread[threadId] = stream
        }
        if !restoreDraft.isEmpty {
            imageDraftsByThread[threadId] = restoreDraft
        }
    }

    private func startFallbackLiveTurnPoll(threadId: String, routeToSuperNode: Bool) {
        remotePollTasks[threadId]?.task.cancel()
        let token = UUID()
        let task = Task { [weak self] in
            defer {
                Task { @MainActor [weak self] in
                    if self?.remotePollTasks[threadId]?.token == token {
                        self?.remotePollTasks.removeValue(forKey: threadId)
                    }
                }
            }
            guard let self else { return }
            for _ in 0..<45 {
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                guard !Task.isCancelled else { return }
                await self.fetchLiveTurnSnapshot(threadId: threadId, routeToSuperNode: routeToSuperNode)
                if self.liveTurnStore.turn(for: threadId) == nil {
                    await self.loadThreadStream(threadId: threadId, routeToSuperNode: routeToSuperNode, silent: true)
                    return
                }
            }
        }
        remotePollTasks[threadId] = (token: token, task: task)
    }

    func cancelThreadTurn(threadId: String, routeToSuperNode: Bool = false) async {
        remotePollTasks[threadId]?.task.cancel()
        remotePollTasks.removeValue(forKey: threadId)
        liveTurnStore.setTurn(nil, for: threadId)

        if isPreviewMode {
            bannerInfo = "已发送停止信号"
            return
        }
        guard let profile = pairedProfile, let identity else { return }
        let useSuper = routeToSuperNode || profile.isDirectSuperNode
        do {
            _ = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: useSuper,
                method: "cancel_thread_turn",
                params: ThreadIdParam(threadId: threadId),
                responseType: CancelTurnResult.self
            )
            bannerInfo = "已请求停止当前生成"
        } catch {
            handleRpcError(error, context: "停止生成", silent: false)
        }
    }

    // MARK: - Tab 3: Bot Todos & Non-Blocking Decision Sheet (Spec 3.3.6)

    private struct ListTodosParams: Encodable, Sendable {
        let filter: String
        let limit: Int
    }

    func refreshBotTodos(silent: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (res, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "list_bot_todos",
                params: ListTodosParams(filter: "all", limit: 100),
                responseType: ListBotTodosResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            todos = res.todos
            if let counts = res.counts {
                todoCounts = counts
            } else {
                recomputeTodoCounts()
            }
            for item in res.todos where item.firewall {
                firewallTodoSeqs.insert(item.seq)
            }
            hasHydratedLiveTodos = true
            schedulePersistNonFirewallCache()
        } catch {
            handleRpcError(error, context: "加载事项列表", silent: silent)
        }
    }

    private func recomputeTodoCounts() {
        let pending = todos.filter(\.isPendingDecision).count
        let done = todos.filter(\.isDone).count
        let active = todos.filter { !$0.isPendingDecision && !$0.isDone }.count
        todoCounts = MobileTodoCounts(pending: pending, active: active, done: done)
    }

    private struct GetTodoParams: Encodable, Sendable {
        let todoRef: String
    }

    func openDecisionSheet(todoSeq: Int) {
        let summary = todos.first(where: { $0.seq == todoSeq })
        let cached = todoDetailsCache[todoSeq]
        activeDecisionSheet = DecisionSheetPresentation(
            todoSeq: todoSeq,
            titleHint: summary?.title ?? "事项 #\(todoSeq)",
            detail: cached,
            isLoading: cached == nil && !isPreviewMode
        )

        if isPreviewMode { return }

        Task {
            await fetchTodoDetail(todoSeq: todoSeq)
        }
    }

    func fetchTodoDetail(todoSeq: Int) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (detail, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "get_bot_todo",
                params: GetTodoParams(todoRef: "#\(todoSeq)"),
                responseType: BotTodoDetailResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            if isConfirmedTodoFirewall(seq: todoSeq, detail: detail) {
                firewallTodoSeqs.insert(todoSeq)
            }
            recordTodoDetailCache(detail, for: todoSeq)
            if activeDecisionSheet?.todoSeq == todoSeq {
                activeDecisionSheet?.detail = detail
                activeDecisionSheet?.isLoading = false
                activeDecisionSheet?.errorMessage = nil
            }
        } catch {
            if activeDecisionSheet?.todoSeq == todoSeq {
                activeDecisionSheet?.isLoading = false
                activeDecisionSheet?.errorMessage = error.localizedDescription
            }
            handleRpcError(error, context: "加载事项 #\(todoSeq) 详情", silent: false)
        }
    }

    private struct CreateTodoParams: Encodable, Sendable {
        let title: String
        let acceptanceCriteria: String?
        let botHandle: String
    }

    func createBotTodo(title: String, acceptanceCriteria: String?, botHandle: String = "@chief") async -> Bool {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else { return false }
        let cleanAC = acceptanceCriteria?.trimmingCharacters(in: .whitespacesAndNewlines)

        if isPreviewMode {
            let nextSeq = (todos.map(\.seq).max() ?? 23) + 1
            let item = MobileBotTodoSummary(
                id: "preview-todo-\(nextSeq)",
                seq: nextSeq,
                title: cleanTitle,
                botHandle: botHandle,
                status: "in_progress",
                hasPendingDecision: false,
                updatedAt: KeelTimeFormat.isoNow()
            )
            todos.insert(item, at: 0)
            recomputeTodoCounts()
            bannerInfo = "已新建事项 #\(nextSeq) 并同步至 \(botHandle)"
            return true
        }

        guard let profile = pairedProfile, let identity else { return false }
        do {
            let (created, _, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "create_bot_todo",
                params: CreateTodoParams(
                    title: cleanTitle,
                    acceptanceCriteria: (cleanAC?.isEmpty == false) ? cleanAC : nil,
                    botHandle: botHandle
                ),
                responseType: BotTodoDetailResult.self
            )
            if isConfirmedTodoFirewall(seq: created.todo.seq, detail: created) {
                firewallTodoSeqs.insert(created.todo.seq)
            }
            recordTodoDetailCache(created, for: created.todo.seq)
            await refreshBotTodos(silent: true)
            bannerInfo = "已创建事项 #\(created.todo.seq)"
            return true
        } catch {
            handleRpcError(error, context: "新建事项", silent: false)
            return false
        }
    }

    func submitTodoDecision(
        todoSeq: Int,
        questionSetId: String,
        answers: [StructuredQuestionAnswer],
        clientOperationId: String = UUID().uuidString.lowercased()
    ) async -> Bool {
        activeDecisionSheet?.errorMessage = nil
        activeDecisionSheet?.isSubmitting = true
        defer { activeDecisionSheet?.isSubmitting = false }

        if isPreviewMode {
            if var detail = todoDetailsCache[todoSeq] {
                detail.activeQuestionSet?.status = "answered"
                detail.activeQuestionSet?.answers = answers
                detail.activeQuestionSet?.answeredAt = KeelTimeFormat.isoNow()
                todoDetailsCache[todoSeq] = detail
                if activeDecisionSheet?.todoSeq == todoSeq {
                    activeDecisionSheet?.detail = detail
                }
            }
            if let idx = todos.firstIndex(where: { $0.seq == todoSeq }) {
                todos[idx].status = "in_progress"
                todos[idx].hasPendingDecision = false
            }
            recomputeTodoCounts()
            let chosenLabel = firstChosenOptionLabel(todoSeq: todoSeq, answers: answers)
            bannerInfo = "已拍板 #\(todoSeq)：\(chosenLabel)"
            return true
        }

        guard let profile = pairedProfile, let identity else { return false }
        let params = SubmitTodoDecisionParams(
            todoRef: "#\(todoSeq)",
            questionSetId: questionSetId,
            clientOperationId: clientOperationId,
            answers: answers
        )
        do {
            let (res, _, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "submit_todo_decision",
                params: params,
                responseType: SubmitTodoDecisionResult.self
            )

            if var detail = todoDetailsCache[todoSeq] {
                if let updatedSet = res.questionSet {
                    detail.activeQuestionSet = updatedSet
                } else {
                    detail.activeQuestionSet?.status = "answered"
                    detail.activeQuestionSet?.answers = answers
                }
                todoDetailsCache[todoSeq] = detail
                if activeDecisionSheet?.todoSeq == todoSeq {
                    activeDecisionSheet?.detail = detail
                }
            }
            if let idx = todos.firstIndex(where: { $0.seq == todoSeq }) {
                todos[idx].status = res.todoStatus ?? "in_progress"
                todos[idx].hasPendingDecision = false
            }
            recomputeTodoCounts()
            schedulePersistNonFirewallCache()

            let woke = res.wokeBotHandle ?? "@chief"
            bannerInfo = "拍板已加密回传至 \(woke)，事项 #\(todoSeq) 继续推进"
            return true
        } catch {
            if activeDecisionSheet?.todoSeq == todoSeq {
                activeDecisionSheet?.errorMessage = error.localizedDescription
            }
            handleRpcError(error, context: "提交拍板决定", silent: false)
            return false
        }
    }

    private func firstChosenOptionLabel(todoSeq: Int, answers: [StructuredQuestionAnswer]) -> String {
        guard let detail = todoDetailsCache[todoSeq],
              let qset = detail.activeQuestionSet,
              let firstAns = answers.first
        else { return "已确认" }
        if let q = qset.questions.first(where: { $0.id == firstAns.questionId }),
           let optId = firstAns.selectedOptions.first,
           let opt = q.options.first(where: { $0.id == optId }) {
            return opt.label
        }
        return firstAns.freeText ?? "已确认"
    }

    // MARK: - Tab 3: Subagents (`list_subagents`, `steer_subagent`, `cancel_subagent`)

    private struct ListSubagentsParams: Encodable, Sendable {
        let statusFilter: String
        let limit: Int
    }

    func refreshSubagents(silent: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (res, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "list_subagents",
                params: ListSubagentsParams(statusFilter: "all", limit: 40),
                responseType: ListSubagentsResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            runningSubagents = res.running
            completedSubagents = res.completed
            for sub in res.running where sub.firewall {
                firewallThreadIds.insert(sub.childThreadId)
            }
            for sub in res.completed where sub.firewall {
                firewallThreadIds.insert(sub.childThreadId)
            }
        } catch {
            handleRpcError(error, context: "加载子任务列表", silent: silent)
        }
    }

    func steerSubagent(
        childThreadId: String,
        text: String,
        questionId: String? = nil,
        clientOperationId: String = UUID().uuidString.lowercased()
    ) async -> Bool {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return false }

        if isPreviewMode {
            let ts = KeelTimeFormat.clockNow()
            if let idx = runningSubagents.firstIndex(where: { $0.childThreadId == childThreadId }) {
                runningSubagents[idx].recentLogs.append(MobileSubagentLogEntry(ts: ts, text: "主人追问：\(clean)", muted: false))
                runningSubagents[idx].recentLogs.append(MobileSubagentLogEntry(ts: ts, text: "已接收追问，正在更新当前验证用例…", muted: false))
                runningSubagents[idx].pendingQuestion = nil
            }
            bannerInfo = "追问已送达子任务线程"
            return true
        }

        guard let profile = pairedProfile, let identity else { return false }
        let params = SteerSubagentParams(
            childThreadId: childThreadId,
            text: clean,
            questionId: questionId,
            clientOperationId: clientOperationId
        )
        let steerCursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (_, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "steer_subagent",
                params: params,
                responseType: SteerSubagentResult.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: steerCursorBefore, isSuperNode: profile.isDirectSuperNode)
            let ts = KeelTimeFormat.clockNow()
            if let idx = runningSubagents.firstIndex(where: { $0.childThreadId == childThreadId }) {
                runningSubagents[idx].recentLogs.append(MobileSubagentLogEntry(ts: ts, text: "追问：\(clean)", muted: false))
                runningSubagents[idx].pendingQuestion = nil
            }
            bannerInfo = "追问已送达子任务"
            return true
        } catch {
            handleRpcError(error, context: "发送子任务追问", silent: false)
            return false
        }
    }

    private struct CancelSubagentParams: Encodable, Sendable {
        let childThreadId: String
    }

    func cancelSubagent(childThreadId: String) async {
        if isPreviewMode {
            if let idx = runningSubagents.firstIndex(where: { $0.childThreadId == childThreadId }) {
                var stopped = runningSubagents.remove(at: idx)
                stopped.status = "stopped"
                stopped.elapsed = "已停止"
                completedSubagents.insert(stopped, at: 0)
            }
            bannerInfo = "已发送安全停止信号"
            return
        }

        guard let profile = pairedProfile, let identity else { return }
        do {
            _ = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "cancel_subagent",
                params: CancelSubagentParams(childThreadId: childThreadId),
                responseType: CancelSubagentResult.self
            )
            await refreshSubagents(silent: true)
            bannerInfo = "已停止子任务"
        } catch {
            handleRpcError(error, context: "停止子任务", silent: false)
        }
    }

    func refreshInnerTopology(silent: Bool = false) async {
        guard let profile = pairedProfile, let identity, !isPreviewMode else { return }
        let cursorBefore = currentSeq(isSuperNode: profile.isDirectSuperNode)
        do {
            let (topo, latestSeq, _) = try await gateway.callRpc(
                profile: profile,
                identity: identity,
                routeToSuperNode: profile.isDirectSuperNode,
                method: "mesh_status",
                params: EmptyParams(),
                responseType: MobileMeshTopology.self
            )
            reconcileRpcLatestSeq(latestSeq, cursorBeforeRpc: cursorBefore, isSuperNode: profile.isDirectSuperNode)
            innerTopology = topo
        } catch {
            handleRpcError(error, context: "获取节点拓扑", silent: silent)
        }
    }

    // MARK: - WebSocket Real-Time Event Dispatch, Debouncing & ReplayGap Recovery (Spec 2.6)
    // NOTE: Only WebSocket `.event(seq)` and `.replayGap(latestSeq)` advance the seq cursors so
    // point-in-time HTTP RPC responses can never race ahead and drop in-flight WS streaming frames.

    private func handleStreamSignal(_ signal: MobileWsStreamSignal, isSuperNodeStream: Bool) {
        switch signal {
        case .connected(_, let wsOnline):
            gatewayOnline = true
            if isSuperNodeStream {
                superNodeStreamConnected = true
                if pairedProfile?.isDirectSuperNode == true {
                    workstationOnline = wsOnline
                }
            } else {
                workstationOnline = wsOnline
            }

        case .workstationStatus(_, let online, _):
            workstationOnline = online
            if !online {
                bannerInfo = "\(displayWorkstationName) 反向桥接已断开，云端常驻 Bot 仍可用"
            } else {
                scheduleDebouncedRefresh(key: "all", delayMs: 250) { [weak self] in
                    await self?.refreshAllData()
                }
            }

        case .disconnected:
            if isSuperNodeStream {
                superNodeStreamConnected = false
                if pairedProfile?.isDirectSuperNode == true {
                    gatewayOnline = false
                }
            } else if !superNodeStreamConnected || pairedProfile?.isDirectSuperNode == true {
                gatewayOnline = false
            }

        case .replayGap(_, _, let latestSeq):
            // Unconditionally align seq cursor & bump reset epoch so older concurrent RPCs cannot roll back
            if isSuperNodeStream && pairedProfile?.isDirectSuperNode != true {
                superNodeSeqEpoch &+= 1
                superNodeSeqBox.set(latestSeq)
                schedulePersistSeqCursor()
                if let activeTid = activeVisibleThreadId,
                   bots.first(where: { $0.threadId == activeTid })?.isRemoteSuperNode == true {
                    Task { await refreshThreadAfterReconnect(threadId: activeTid) }
                }
            } else {
                workstationSeqEpoch &+= 1
                workstationSeqBox.set(latestSeq)
                liveTurnStore.lastAppliedSeq = latestSeq
                schedulePersistSeqCursor()
                scheduleDebouncedRefresh(key: "replay-gap", delayMs: 120) { [weak self] in
                    await self?.handleReplayGapRecovery()
                }
            }

        case .event(_, let seq, _, let eventName, let payload):
            if isSuperNodeStream && pairedProfile?.isDirectSuperNode != true {
                guard superNodeSeqBox.advance(to: seq) else { return }
                schedulePersistSeqCursor()
            } else {
                guard workstationSeqBox.advance(to: seq) else { return }
                // Update fine-grained @Observable seq without firing global KeelAppStore.objectWillChange
                liveTurnStore.lastAppliedSeq = seq
                schedulePersistSeqCursor()
            }
            applyRealTimeEvent(eventName: eventName, payload: payload, fromSuperNode: isSuperNodeStream)
        }
    }

    private func scheduleDebouncedRefresh(key: String, delayMs: UInt64, operation: @escaping @MainActor @Sendable () async -> Void) {
        debouncedRefreshTasks[key]?.task.cancel()
        let token = UUID()
        let task = Task { @MainActor [weak self] in
            defer {
                if self?.debouncedRefreshTasks[key]?.token == token {
                    self?.debouncedRefreshTasks.removeValue(forKey: key)
                }
            }
            try? await Task.sleep(nanoseconds: delayMs * 1_000_000)
            guard !Task.isCancelled else { return }
            await operation()
        }
        debouncedRefreshTasks[key] = (token: token, task: task)
    }

    private func handleReplayGapRecovery() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.refreshWorkspaceThreads(silent: true) }
            group.addTask { await self.refreshBots(silent: true) }
            if let tid = activeVisibleThreadId {
                group.addTask { await self.refreshThreadAfterReconnect(threadId: tid) }
            }
            if selectedTab == .work || activeDecisionSheet != nil {
                group.addTask { await self.refreshBotTodos(silent: true) }
                group.addTask { await self.refreshSubagents(silent: true) }
            }
        }
    }

    /// Sequentially loads persisted stream then fetches live turn snapshot so stale stream never overwrites a live turn.
    private func refreshThreadAfterReconnect(threadId: String) async {
        let isRemote = bots.first(where: { $0.threadId == threadId })?.isRemoteSuperNode ?? false
        await loadThreadStream(threadId: threadId, routeToSuperNode: isRemote, silent: true)
        await fetchLiveTurnSnapshot(threadId: threadId, routeToSuperNode: isRemote)
    }

    /// Strictly aligned with Rust `AcpSessionUpdateEvent` (`src-tauri/src/types.rs:966-977`) & Spec 2.6 event whitelist.
    private func applyRealTimeEvent(eventName: String, payload: AnyCodableValue?, fromSuperNode: Bool) {
        let threadId = payload?["threadId"]?.stringValue ?? payload?["thread_id"]?.stringValue

        switch eventName {
        case "acp:turn_started":
            guard let tid = threadId else { return }
            if payload?["firewallRedacted"]?.boolValue == true {
                return
            }
            let isSteer = payload?["isSteer"]?.boolValue ?? false
            // Do NOT wipe an active turn's accumulated streaming text/thought on a steer sub-turn
            if isSteer && liveTurnStore.turn(for: tid) != nil {
                return
            }
            let engine = payload?["engine"]?.stringValue ?? "AGY"
            let author = payload?["author"]?.stringValue
            liveTurnStore.setTurn(
                AcpLiveTurnSnapshot(
                    threadId: tid,
                    sessionId: payload?["sessionId"]?.stringValue ?? "",
                    engine: engine,
                    author: author,
                    phase: "thinking"
                ),
                for: tid
            )

        case "acp:session_update":
            guard let tid = threadId else { return }
            // Ignore metadata_only firewall-redacted status summaries so no phantom empty spinner appears
            if payload?["firewallRedacted"]?.boolValue == true {
                return
            }
            let engine = payload?["engine"]?.stringValue ?? liveTurnStore.turn(for: tid)?.engine ?? "AGY"
            var turn = liveTurnStore.turn(for: tid) ?? AcpLiveTurnSnapshot(
                threadId: tid,
                sessionId: payload?["sessionId"]?.stringValue ?? "",
                engine: engine,
                author: payload?["author"]?.stringValue
            )

            let kind = payload?["kind"]?.stringValue?.lowercased() ?? ""
            let textVal = payload?["text"]?.stringValue

            switch kind {
            case "text_delta":
                if let chunk = textVal, !chunk.isEmpty {
                    turn.phase = "streaming"
                    turn.text += chunk
                }
                liveTurnStore.setTurn(turn, for: tid)

            case "thought_delta":
                if let chunk = textVal, !chunk.isEmpty {
                    if turn.text.isEmpty { turn.phase = "thinking" }
                    turn.thought += chunk
                }
                liveTurnStore.setTurn(turn, for: tid)

            case "tool_call":
                turn.phase = "tool"
                turn.activeToolName = payload?["toolName"]?.stringValue ?? payload?["tool_name"]?.stringValue ?? textVal
                turn.totalToolCalls += 1
                liveTurnStore.setTurn(turn, for: tid)

            case "tool_result", "status":
                turn.activeToolName = nil
                if turn.text.isEmpty && turn.phase == "tool" {
                    turn.phase = "thinking"
                }
                if let statusText = textVal ?? payload?["status"]?.stringValue, !statusText.isEmpty {
                    turn.focusText = statusText
                }
                liveTurnStore.setTurn(turn, for: tid)

            case "done":
                remotePollTasks[tid]?.task.cancel()
                remotePollTasks.removeValue(forKey: tid)
                liveTurnStore.setTurn(nil, for: tid)
                let isRemote = fromSuperNode || (bots.first(where: { $0.threadId == tid })?.isRemoteSuperNode ?? false)
                scheduleDebouncedRefresh(key: "stream-\(tid)", delayMs: 120) { [weak self] in
                    await self?.loadThreadStream(threadId: tid, routeToSuperNode: isRemote, silent: true)
                    if !isRemote {
                        await self?.refreshWorkspaceThreads(silent: true)
                    }
                }

            case "error":
                remotePollTasks[tid]?.task.cancel()
                remotePollTasks.removeValue(forKey: tid)
                liveTurnStore.setTurn(nil, for: tid)
                if let errMsg = textVal, !errMsg.isEmpty {
                    bannerError = "智能体执行异常：\(errMsg)"
                }

            default:
                // Fallback compatibility for delta-keyed payloads
                if let delta = payload?["delta"]?.stringValue ?? payload?["textDelta"]?.stringValue, !delta.isEmpty {
                    turn.phase = "streaming"
                    turn.text += delta
                }
                if let thought = payload?["thoughtDelta"]?.stringValue ?? payload?["thinkingDelta"]?.stringValue, !thought.isEmpty {
                    if turn.text.isEmpty { turn.phase = "thinking" }
                    turn.thought += thought
                }
                if let tool = payload?["toolName"]?.stringValue ?? payload?["toolTitle"]?.stringValue, !tool.isEmpty {
                    turn.phase = "tool"
                    turn.activeToolName = tool
                    turn.totalToolCalls += 1
                }
                liveTurnStore.setTurn(turn, for: tid)
            }

        case "acp:turn_finished":
            guard let tid = threadId else { return }
            let isSteer = payload?["isSteer"]?.boolValue ?? false
            if let errMsg = payload?["error"]?.stringValue, !errMsg.isEmpty {
                bannerError = "智能体执行异常：\(errMsg)"
            }
            guard !isSteer else { return }
            remotePollTasks[tid]?.task.cancel()
            remotePollTasks.removeValue(forKey: tid)
            liveTurnStore.setTurn(nil, for: tid)
            if payload?["firewallRedacted"]?.boolValue == true {
                // metadata_only firewall threads reject load_thread_stream; skip pointless RPC
                return
            }
            let isRemote = fromSuperNode || (bots.first(where: { $0.threadId == tid })?.isRemoteSuperNode ?? false)
            scheduleDebouncedRefresh(key: "stream-\(tid)", delayMs: 120) { [weak self] in
                await self?.loadThreadStream(threadId: tid, routeToSuperNode: isRemote, silent: true)
                if !isRemote {
                    await self?.refreshWorkspaceThreads(silent: true)
                }
            }

        case "acp:steer_status":
            // Align with Rust AcpSteerStatusEvent (`phase`, `textPreview`) plus `message`/`status` fallback
            if let phase = payload?["phase"]?.stringValue?.lowercased(), !phase.isEmpty {
                let phaseLabel: String
                switch phase {
                case "waiting_read": phaseLabel = "追问已送达，等待智能体读取"
                case "read": phaseLabel = "智能体已读取追问"
                case "answered": phaseLabel = "智能体已响应追问"
                case "not_answered_before_stop": phaseLabel = "回合结束前未处理追问"
                default: phaseLabel = phase
                }
                if let preview = payload?["textPreview"]?.stringValue, !preview.isEmpty {
                    bannerInfo = "\(phaseLabel)：\(preview)"
                } else {
                    bannerInfo = phaseLabel
                }
            } else if let msg = payload?["message"]?.stringValue ?? payload?["status"]?.stringValue, !msg.isEmpty {
                bannerInfo = "纠偏状态：\(msg)"
            }

        case "acp:permission_request":
            let title = payload?["title"]?.stringValue ?? "智能体正在等待权限确认"
            bannerInfo = "权限请求：\(title)"
            if let tid = threadId {
                scheduleDebouncedRefresh(key: "stream-\(tid)", delayMs: 200) { [weak self] in
                    await self?.loadThreadStream(threadId: tid, routeToSuperNode: fromSuperNode, silent: true)
                }
            }

        case "todo:updated", "todo:deleted", "qa:questions_created", "qa:questions_answered":
            scheduleDebouncedRefresh(key: "todos", delayMs: 220) { [weak self] in
                guard let self else { return }
                await self.refreshBotTodos(silent: true)
                if let activeSeq = self.activeDecisionSheet?.todoSeq {
                    await self.fetchTodoDetail(todoSeq: activeSeq)
                }
            }

        case "orchestration:child_update":
            scheduleDebouncedRefresh(key: "subagents", delayMs: 220) { [weak self] in
                await self?.refreshSubagents(silent: true)
            }

        case "store:threads_updated":
            scheduleDebouncedRefresh(key: "threads", delayMs: 250) { [weak self] in
                await self?.refreshWorkspaceThreads(silent: true)
            }

        case "store:agents_updated":
            scheduleDebouncedRefresh(key: "bots", delayMs: 250) { [weak self] in
                await self?.refreshBots(silent: true)
            }

        default:
            break
        }
    }

    private func handleRpcError(_ error: Error, context: String, silent: Bool) {
        if let gwErr = error as? KeelGatewayError {
            switch gwErr {
            case .workstationOffline:
                workstationOnline = false
            default:
                break
            }
        }
        if !silent {
            bannerError = "\(context)失败：\(error.localizedDescription)"
        }
    }

    // MARK: - Interactive Preview Mode (Zero Real Personal/Company Hostnames or Secrets)

    func enterPreviewMode() {
        resetSessionMemoryAndTasks(removeDiskCache: false)
        isPreviewMode = true
        gatewayOnline = true
        workstationOnline = true
        gatewayLatencyMs = 294
        liveTurnStore.lastAppliedSeq = 4829

        let nowIso = KeelTimeFormat.isoNow()
        let wsName = "Workstation-Mac"
        let superName = "vps-supernode"

        projectGroups = [
            MobileProjectGroup(
                repoId: "repo-keel",
                repoName: "keel-demo",
                repoShort: "KD",
                accent: "#2563EB",
                firewall: false,
                firewallMobilePolicy: "e2ee_command",
                threads: [
                    MobileThreadSummary(
                        id: "conv-keel-mobile",
                        title: "手机端 MVP 架构与视觉稿",
                        branch: "keel-feat-mobile-rpc",
                        engine: "AGY",
                        status: "running",
                        runningSubagentCount: 2,
                        pendingDecisionCount: 1,
                        linkedTodoSeq: 23,
                        snippet: "已同步 v2 四栏信息架构并挂载 #23 待拍板项",
                        updatedAt: nowIso
                    ),
                    MobileThreadSummary(
                        id: "conv-keel-ext",
                        title: "外部扩展准入 Spec (v1)",
                        branch: "main",
                        engine: "AGY",
                        status: "waiting",
                        runningSubagentCount: 0,
                        pendingDecisionCount: 1,
                        snippet: "卡片级 firewall_tainted 与按需挂载状态栏已确认",
                        updatedAt: "11:40"
                    ),
                ]
            ),
            MobileProjectGroup(
                repoId: "repo-ledger",
                repoName: "enterprise-ledger",
                repoShort: "EL",
                accent: nil,
                firewall: true,
                firewallMobilePolicy: "e2ee_command",
                threads: [
                    MobileThreadSummary(
                        id: "conv-corp-settle",
                        title: "日终对账幂等流水修复",
                        branch: "fix/settle-idempotent",
                        engine: "CDX",
                        status: "idle",
                        snippet: "受公司防火墙保护 · 源码与 Diff 仅留存宿主机",
                        updatedAt: "昨天",
                        firewall: true,
                        firewallLocked: false
                    ),
                ]
            ),
        ]
        firewallThreadIds = ["conv-corp-settle"]

        freeSpaceThreads = [
            MobileThreadSummary(
                id: "conv-free-ideas",
                title: "个人架构随记与待办梳理",
                branch: nil,
                engine: "AGY",
                status: "idle",
                snippet: "记录 SideStore 自动续签脚本与 Bark 深链规则",
                updatedAt: "昨天"
            ),
            MobileThreadSummary(
                id: "conv-free-weekly",
                title: "本周研发排期与复盘提纲",
                branch: nil,
                engine: "AGY",
                status: "idle",
                snippet: "已整理 4 项重点里程碑，待晚间继续补充",
                updatedAt: "周三"
            ),
        ]

        bots = [
            MobileBotChannel(
                id: "bot-chief",
                name: "研发主管",
                handle: "@chief",
                badge: "K",
                isChief: true,
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "AGY",
                threadId: "bot-thread-chief",
                status: "idle",
                pendingDecisionCount: 1,
                runningSubagentCount: 2,
                lastActivitySnippet: "已整理手机端离线推送双通道方案，挂载 #23",
                updatedAt: nowIso
            ),
            MobileBotChannel(
                id: "bot-dev-lead",
                name: "研发调度官",
                handle: "@dev-lead",
                badge: "D",
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "AGY",
                threadId: "bot-thread-dev-lead",
                status: "running",
                runningSubagentCount: 2,
                lastActivitySnippet: "并行推进 mobile-rpc 与 vps-bridge worktree",
                updatedAt: "2m"
            ),
            MobileBotChannel(
                id: "bot-prd",
                name: "需求评审官",
                handle: "@prd",
                badge: "P",
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "AGY",
                threadId: "bot-thread-prd",
                status: "idle",
                lastActivitySnippet: "已输出手机端代码资产摸底与 6 维风险矩阵",
                updatedAt: "12m"
            ),
            MobileBotChannel(
                id: "bot-release",
                name: "发版构建官",
                handle: "@release",
                badge: "R",
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "AGY",
                threadId: "bot-thread-release",
                status: "idle",
                lastActivitySnippet: "v0.4.20 桌面构建产物就绪，待发版指令",
                updatedAt: "1h"
            ),
            MobileBotChannel(
                id: "bot-rancher",
                name: "环境管理员",
                handle: "@rancher",
                badge: "C",
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "CLAUDE",
                threadId: "bot-thread-rancher",
                status: "idle",
                lastActivitySnippet: "dev / test 集群巡检通过，0 异常告警",
                updatedAt: "2h"
            ),
            MobileBotChannel(
                id: "bot-ds",
                name: "协议调研助手",
                handle: "@ds",
                badge: "S",
                hostNodeId: "workstation-preview",
                hostNodeName: wsName,
                isRemoteSuperNode: false,
                engine: "CDX",
                threadId: "bot-thread-ds",
                status: "idle",
                lastActivitySnippet: "待命 · 随时承接协议逆向与脚本调研",
                updatedAt: "昨天"
            ),
            MobileBotChannel(
                id: "bot-ops-vps",
                name: "服务器管理员",
                handle: "@ops-vps",
                badge: "V",
                hostNodeId: "supernode-preview",
                hostNodeName: superName,
                isRemoteSuperNode: true,
                engine: "CLAUDE",
                threadId: "bot-thread-ops-vps",
                status: "idle",
                lastActivitySnippet: "SuperNode 8791 网关与自托管 Bark 在线",
                updatedAt: nowIso
            ),
        ]

        let q23 = StructuredQuestionSet(
            id: "qset-23",
            threadId: "bot-thread-chief",
            title: "MVP 锁屏离线推送通道选型",
            contextMarkdown: "侧载免费阶段与后续正式上架阶段，锁屏收到 @chief 拍板请求时如何唤醒？",
            questions: [
                StructuredQuestionItem(
                    id: "q-push-channel",
                    question: "MVP 锁屏离线推送通道选型",
                    description: "侧载免费阶段与后续正式上架阶段，锁屏收到 @chief 拍板请求时如何唤醒？",
                    multiSelect: false,
                    allowFreeText: false,
                    required: true,
                    options: [
                        StructuredQuestionOption(
                            id: "bark",
                            label: "自托管 Bark + keel:// 深链",
                            description: "零付费证书、零源码外泄，点通知直跳对应拍板 Sheet，最适配免费侧载 MVP",
                            recommended: true
                        ),
                        StructuredQuestionOption(
                            id: "apns",
                            label: "原生 APNs 推送中继",
                            description: "需 Apple 开发者账号配置推送证书，作为后续 TestFlight 阶段升级通道",
                            recommended: false
                        ),
                        StructuredQuestionOption(
                            id: "foreground",
                            label: "仅前台 since_seq 自动追帧",
                            description: "切回 App 后增量补齐缺失事件，锁屏期间不主动弹窗打扰",
                            recommended: false
                        ),
                    ]
                ),
            ],
            status: "pending",
            todoId: "todo-23"
        )

        let q21 = StructuredQuestionSet(
            id: "qset-21",
            threadId: "bot-thread-dev-lead",
            title: "主力机休眠离线时的手机指令策略",
            contextMarkdown: "当桌面 Mac 合盖休眠，手机向 @chief 发送指令时应如何处理？",
            questions: [
                StructuredQuestionItem(
                    id: "q-offline-policy",
                    question: "主力机休眠离线时的手机指令策略",
                    description: "当桌面 Mac 合盖休眠，手机向 @chief 发送指令时应如何处理？",
                    multiSelect: false,
                    allowFreeText: false,
                    required: true,
                    options: [
                        StructuredQuestionOption(
                            id: "queue",
                            label: "网关幂等暂存，唤醒自动投递",
                            description: "绑定 clientOperationId 暂存，Mac 恢复连接后按序自动唤醒 @chief 执行",
                            recommended: true
                        ),
                        StructuredQuestionOption(
                            id: "vps-bot",
                            label: "自动切换云端常驻 Bot 先行响应",
                            description: "由 SuperNode 上的常驻 Bot 先行回复非仓类问题，再异步回写会话",
                            recommended: false
                        ),
                    ]
                ),
            ],
            status: "pending",
            todoId: "todo-21"
        )

        todos = [
            MobileBotTodoSummary(
                id: "todo-23",
                seq: 23,
                title: "规划并落地 Keel 手机端（MVP 调研与实施）",
                botId: "bot-chief",
                botHandle: "@chief",
                botName: "研发主管",
                threadId: "bot-thread-chief",
                repoName: "keel-demo",
                status: "waiting",
                hasPendingDecision: true,
                questionSetId: "qset-23",
                questionPreviewTitle: "MVP 锁屏离线推送通道选型",
                runningSubtaskCount: 2,
                updatedAt: nowIso
            ),
            MobileBotTodoSummary(
                id: "todo-21",
                seq: 21,
                title: "SuperNode 反向桥接断线重连策略",
                botId: "bot-dev-lead",
                botHandle: "@dev-lead",
                botName: "研发调度官",
                threadId: "bot-thread-dev-lead",
                repoName: "keel-demo",
                status: "waiting",
                hasPendingDecision: true,
                questionSetId: "qset-21",
                questionPreviewTitle: "主力机休眠离线时的手机指令策略",
                runningSubtaskCount: 0,
                updatedAt: "14 分钟前"
            ),
            MobileBotTodoSummary(
                id: "todo-22",
                seq: 22,
                title: "KernelRpc 补齐事项板与结构化问答接口",
                botId: "bot-dev-lead",
                botHandle: "@dev-lead",
                botName: "研发调度官",
                threadId: "bot-thread-dev-lead",
                repoName: "keel-demo",
                status: "in_progress",
                hasPendingDecision: false,
                runningSubtaskCount: 1,
                updatedAt: "今天 14:15"
            ),
            MobileBotTodoSummary(
                id: "todo-19",
                seq: 19,
                title: "外部扩展准入 Spec (keel-extension.json v1)",
                botId: "bot-prd",
                botHandle: "@prd",
                botName: "需求评审官",
                repoName: "keel-demo",
                status: "done",
                hasPendingDecision: false,
                updatedAt: "今天 11:40"
            ),
        ]
        recomputeTodoCounts()

        todoDetailsCache = [
            23: BotTodoDetailResult(
                todo: BotTodoRecord(id: "todo-23", seq: 23, title: "规划并落地 Keel 手机端（MVP 调研与实施）", botHandle: "@chief", status: "waiting"),
                activeQuestionSet: q23
            ),
            21: BotTodoDetailResult(
                todo: BotTodoRecord(id: "todo-21", seq: 21, title: "SuperNode 反向桥接断线重连策略", botHandle: "@dev-lead", status: "waiting"),
                activeQuestionSet: q21
            ),
            22: BotTodoDetailResult(
                todo: BotTodoRecord(id: "todo-22", seq: 22, title: "KernelRpc 补齐事项板与结构化问答接口", botHandle: "@dev-lead", status: "in_progress"),
                activeQuestionSet: nil
            ),
        ]

        runningSubagents = [
            MobileSubagentSummary(
                childThreadId: "task-1",
                parentThreadId: "bot-thread-dev-lead",
                title: "补齐 KernelRpc 事项与拍板接口",
                role: "Backend Worker",
                ownerHandle: "@dev-lead",
                engine: "CDX",
                repoName: "keel-demo",
                branch: "keel-feat-mobile-rpc",
                status: "running",
                elapsed: "03:42",
                linkedTodoSeq: 23,
                steps: [
                    MobileSubagentStep(done: true, text: "已注册 list_bot_todos 与 structured_questions 方法映射"),
                    MobileSubagentStep(done: false, text: "正在校验 NodeRole::Mobile 权限天花板单测…"),
                ],
                recentLogs: [
                    MobileSubagentLogEntry(ts: "14:13", text: "已创建独立 worktree：keel-feat-mobile-rpc", muted: true),
                    MobileSubagentLogEntry(ts: "14:14", text: "注册 14 项移动白名单 RPC 路由与权限守卫", muted: false),
                    MobileSubagentLogEntry(ts: "14:15", text: "注入 firewall: true 硬拦截与路径脱敏策略", muted: false),
                    MobileSubagentLogEntry(ts: "14:17", text: "正在运行 cargo test mobile_ceiling_tests…", muted: false),
                ]
            ),
            MobileSubagentSummary(
                childThreadId: "task-2",
                parentThreadId: "bot-thread-dev-lead",
                title: "SuperNode 反向桥接心跳保活",
                role: "Gateway Worker",
                ownerHandle: "@dev-lead",
                engine: "CDX",
                repoName: "keel-demo",
                branch: "keel-feat-vps-bridge",
                status: "running",
                elapsed: "01:18",
                linkedTodoSeq: 23,
                steps: [
                    MobileSubagentStep(done: true, text: "已冻结 /v1/mesh/workstation-bridge 双工帧头协议"),
                    MobileSubagentStep(done: false, text: "正在实现 2048 条 SeqEventBus 断线补拉…"),
                ],
                recentLogs: [
                    MobileSubagentLogEntry(ts: "14:16", text: "已确认 8790 内部端口与 8791 公网端口物理隔离", muted: true),
                    MobileSubagentLogEntry(ts: "14:16", text: "冻结桌面端出站 Ed25519 双向验签帧", muted: false),
                    MobileSubagentLogEntry(ts: "14:17", text: "正在实现 SubscribeEvents { since_seq } 与 ReplayGap 对账…", muted: false),
                ]
            ),
        ]

        completedSubagents = [
            MobileSubagentSummary(
                childThreadId: "task-3",
                parentThreadId: "bot-thread-prd",
                title: "手机端代码资产摸底与双路径评估",
                role: "Research Worker",
                ownerHandle: "@prd",
                engine: "AGY",
                repoName: "keel-demo",
                branch: "只读核查",
                status: "done",
                elapsed: "12 分钟前",
                linkedTodoSeq: 23,
                steps: [
                    MobileSubagentStep(done: true, text: "已交付 keel-mobile-readiness-audit.md"),
                ],
                recentLogs: [
                    MobileSubagentLogEntry(ts: "13:58", text: "只读核查 keel-mesh 与 src-tauri/src/remote", muted: true),
                    MobileSubagentLogEntry(ts: "14:04", text: "完成摸底报告落盘并同步至事项 #23", muted: false),
                ]
            ),
        ]

        let sampleItems: [MobileStreamEntry] = [
            MobileStreamEntry(
                seq: 4827,
                item: MobileStreamItem(
                    type: "user",
                    id: "msg-u-1",
                    time: "14:32",
                    text: "按「对话 / Bot / 事项 / 设置」4 个主频道整理好 v2，确认一下锁屏通知用自托管 Bark 深链怎么配合。"
                )
            ),
            MobileStreamEntry(
                seq: 4828,
                item: MobileStreamItem(
                    type: "assistant",
                    id: "msg-a-1",
                    time: "14:32",
                    text: "已完成四频道架构重组：对话页按「项目 / 自由空间」分组，专职 Bot 独立成频道，子任务与事项在 Tab 3 内通过原生分段一键切换。\n\n锁屏推送双通道拍板已更新至 [规划并落地 Keel 手机端 #23](keel://todo/23)，点进即可单手确认。",
                    engine: "AGY",
                    author: "@chief",
                    thought: "已合并事项与子任务至 Tab 3 分段，将 Keel Connect 收归设置首组；免费侧载期优先自托管 Bark + keel:// 深链，预留 APNs 通道。",
                    thoughtSec: 2.4
                )
            ),
        ]

        streamsByThread["bot-thread-chief"] = LoadThreadStreamResult(
            threadId: "bot-thread-chief",
            title: "研发主管",
            items: sampleItems,
            totalCount: sampleItems.count,
            reminderStrip: MobileReminderStrip(pendingDecisionCount: 2, runningSubagentCount: 2, primaryPendingTodoSeq: 23)
        )
        streamsByThread["conv-keel-mobile"] = LoadThreadStreamResult(
            threadId: "conv-keel-mobile",
            title: "手机端 MVP 架构与视觉稿",
            repoName: "keel-demo",
            branch: "keel-feat-mobile-rpc",
            items: sampleItems,
            totalCount: sampleItems.count,
            reminderStrip: MobileReminderStrip(pendingDecisionCount: 2, runningSubagentCount: 2, primaryPendingTodoSeq: 23)
        )
        streamsByThread["conv-corp-settle"] = LoadThreadStreamResult(
            threadId: "conv-corp-settle",
            title: "日终对账幂等流水修复",
            repoName: "enterprise-ledger",
            branch: "fix/settle-idempotent",
            firewall: true,
            firewallMobilePolicy: "e2ee_command",
            items: []
        )

        bannerInfo = "已进入离线交互预览模式"
    }
}
