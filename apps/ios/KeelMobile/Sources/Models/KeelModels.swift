import Foundation

// MARK: - Core Engine & Model Identifiers

enum KeelEngineId: String, Codable, CaseIterable, Identifiable, Hashable, Sendable {
    case agy = "AGY"
    case cdx = "CDX"
    case claude = "CLAUDE"
    case gemini = "GEMINI"
    case opencode = "OPENCODE"
    case goose = "GOOSE"

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .agy: return "Antigravity"
        case .cdx: return "Codex"
        case .claude: return "Claude Code"
        case .gemini: return "Gemini CLI"
        case .opencode: return "OpenCode"
        case .goose: return "Goose"
        }
    }

    var brandAssetName: String {
        switch self {
        case .agy: return "brand-antigravity"
        case .cdx: return "brand-codex"
        case .claude: return "brand-claudecode"
        case .gemini: return "brand-geminicli"
        case .opencode: return "brand-opencode"
        case .goose: return "brand-goose"
        }
    }

    var isMonochromeTemplate: Bool {
        switch self {
        case .cdx, .opencode, .goose: return true
        case .agy, .claude, .gemini: return false
        }
    }

    static func parse(_ raw: String?) -> KeelEngineId {
        guard let raw else { return .agy }
        return KeelEngineId(rawValue: raw.uppercased()) ?? .agy
    }
}

enum ModelBrandResolver {
    static func assetName(modelId: String?, modelName: String?, fallbackEngine: KeelEngineId) -> (name: String, isTemplate: Bool) {
        let h = "\(modelId ?? "") \(modelName ?? "")".lowercased()
        if h.contains("gemini") || h.contains("gemma") || h.contains("google/") { return ("brand-gemini", false) }
        if h.contains("claude") || h.contains("sonnet") || h.contains("opus") || h.contains("haiku") { return ("brand-claude", false) }
        if h.contains("gpt") || h.contains("openai/") || h.contains("codex") || h.contains("o3") || h.contains("o4") { return ("brand-openai", true) }
        if h.contains("deepseek") { return ("brand-deepseek", false) }
        if h.contains("qwen") || h.contains("qwq") { return ("brand-qwen", false) }
        if h.contains("kimi") || h.contains("moonshot") { return ("brand-kimi", false) }
        if h.contains("glm") || h.contains("zhipu") { return ("brand-zhipu", false) }
        if h.contains("grok") || h.contains("xai/") { return ("brand-grok", true) }
        if h.contains("minimax") { return ("brand-minimax", false) }
        if h.contains("mistral") || h.contains("codestral") { return ("brand-mistral", false) }
        if h.contains("llama") || h.contains("meta/") { return ("brand-meta", false) }
        if h.contains("ollama/") { return ("brand-ollama", true) }
        return (fallbackEngine.brandAssetName, fallbackEngine.isMonochromeTemplate)
    }
}

// MARK: - Appearance Mode

enum KeelAppearanceMode: String, Codable, CaseIterable, Identifiable, Sendable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: return "跟随系统"
        case .light: return "浅色"
        case .dark: return "深色"
        }
    }
}

// MARK: - Paired Mesh Profile (Stored in Keychain)

struct PairedMeshProfile: Codable, Equatable, Sendable {
    let meshId: String
    let meshName: String
    let gatewayUrl: String
    let mobileNodeId: String
    let certBundleB64: String
    let grantedScopes: [String]
    let expiresAt: Int64
    let sasCode: String
    let superNodeId: String
    let superNodeName: String
    let superNodeX25519Pub: String
    let workstationNodeId: String
    let workstationName: String
    let workstationX25519Pub: String
    let pairedAtIso: String

    var isDirectSuperNode: Bool {
        workstationNodeId.lowercased() == superNodeId.lowercased()
    }
}

// MARK: - Pair Handshake DTOs (Spec 2.2.3)

struct MobilePairRequestPayload: Codable, Sendable {
    let v: Int
    let meshId: String
    let targetNodeId: String
    let token: String
    let mobileNodeId: String
    let mobileX25519Pub: String
    let deviceName: String
    let platform: String
    let requestedScopes: [String]
    let tsMs: Int64
    let csrSig: String
}

struct MobilePairResponsePayload: Codable, Sendable {
    let ok: Bool
    let meshId: String
    let meshName: String
    let mobileNodeId: String
    let certBundleB64: String
    let grantedScopes: [String]
    let expiresAt: Int64
    let sasCode: String
    let superNodeId: String
    let superNodeName: String
    let superNodeX25519Pub: String
    let workstationNodeId: String
    let workstationName: String
    let workstationX25519Pub: String
}

// MARK: - Edge Mesh Status DTOs (Spec 3.1)

struct MobileHostedBotSummary: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let handle: String
    let name: String
    let engine: String
    let status: String
}

struct MobileSuperNodeStatus: Codable, Equatable, Sendable {
    let nodeId: String
    let displayName: String
    let version: String
    let online: Bool
    let uptimeSecs: UInt64?
    let hostedBots: [MobileHostedBotSummary]

    init(
        nodeId: String,
        displayName: String,
        version: String,
        online: Bool,
        uptimeSecs: UInt64? = nil,
        hostedBots: [MobileHostedBotSummary] = []
    ) {
        self.nodeId = nodeId
        self.displayName = displayName
        self.version = version
        self.online = online
        self.uptimeSecs = uptimeSecs
        self.hostedBots = hostedBots
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        nodeId = try c.decode(String.self, forKey: .nodeId)
        displayName = (try? c.decode(String.self, forKey: .displayName)) ?? "SuperNode"
        version = (try? c.decode(String.self, forKey: .version)) ?? ""
        online = (try? c.decode(Bool.self, forKey: .online)) ?? true
        uptimeSecs = try? c.decodeIfPresent(UInt64.self, forKey: .uptimeSecs)
        hostedBots = (try? c.decode([MobileHostedBotSummary].self, forKey: .hostedBots)) ?? []
    }
}

struct MobileWorkstationStatus: Codable, Identifiable, Equatable, Sendable {
    var id: String { nodeId }
    let nodeId: String
    let displayName: String
    let platform: String
    let version: String
    let online: Bool
    let connectedSinceMs: Int64?
    let lastHeartbeatMs: Int64?
    let bridgeRttMs: Int?

    init(
        nodeId: String,
        displayName: String,
        platform: String = "macos",
        version: String = "",
        online: Bool,
        connectedSinceMs: Int64? = nil,
        lastHeartbeatMs: Int64? = nil,
        bridgeRttMs: Int? = nil
    ) {
        self.nodeId = nodeId
        self.displayName = displayName
        self.platform = platform
        self.version = version
        self.online = online
        self.connectedSinceMs = connectedSinceMs
        self.lastHeartbeatMs = lastHeartbeatMs
        self.bridgeRttMs = bridgeRttMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        nodeId = try c.decode(String.self, forKey: .nodeId)
        displayName = (try? c.decode(String.self, forKey: .displayName)) ?? "Workstation"
        platform = (try? c.decode(String.self, forKey: .platform)) ?? "macos"
        version = (try? c.decode(String.self, forKey: .version)) ?? ""
        online = (try? c.decode(Bool.self, forKey: .online)) ?? false
        connectedSinceMs = try? c.decodeIfPresent(Int64.self, forKey: .connectedSinceMs)
        lastHeartbeatMs = try? c.decodeIfPresent(Int64.self, forKey: .lastHeartbeatMs)
        bridgeRttMs = try? c.decodeIfPresent(Int.self, forKey: .bridgeRttMs)
    }
}

struct MobileMeshStatusResponse: Codable, Equatable, Sendable {
    let ok: Bool
    let meshId: String
    let serverTimeMs: Int64?
    let superNode: MobileSuperNodeStatus
    let workstations: [MobileWorkstationStatus]
}

// MARK: - RPC Envelope & Standard Error Codes (Spec 3.2)

struct MobileRpcHttpRequest: Codable, Sendable {
    let routeNodeId: String
    let e2ee: MobileE2eeEnvelope
}

struct MobileRpcInnerRequest<Params: Encodable & Sendable>: Encodable, Sendable {
    let id: String
    let method: String
    let params: Params
}

struct EmptyParams: Encodable, Sendable {}

struct MobileRpcErrorBody: Codable, Equatable, Sendable {
    let code: String
    let message: String
}

struct MobileRpcInnerResponse<ResultType: Decodable & Sendable>: Decodable, Sendable {
    let id: String?
    let ok: Bool
    let latestSeq: UInt64?
    let result: ResultType?
    let error: MobileRpcErrorBody?
}

// MARK: - Tab 1: Conversations (`list_workspace_threads` & `create_workspace_thread`)

struct MobileThreadSummary: Codable, Identifiable, Hashable, Sendable {
    let id: String
    var title: String
    var branch: String?
    var engine: String
    var status: String
    var runningSubagentCount: Int
    var pendingDecisionCount: Int
    var linkedTodoSeq: Int?
    var snippet: String
    var updatedAt: String
    var firewall: Bool
    var firewallLocked: Bool

    var engineId: KeelEngineId { KeelEngineId.parse(engine) }
    var isRunning: Bool {
        let s = status.lowercased()
        return s == "running" || s == "working" || s == "streaming" || s == "active" || s == "waiting_reply" || s == "pending"
    }

    init(
        id: String,
        title: String,
        branch: String? = nil,
        engine: String = "AGY",
        status: String = "idle",
        runningSubagentCount: Int = 0,
        pendingDecisionCount: Int = 0,
        linkedTodoSeq: Int? = nil,
        snippet: String = "",
        updatedAt: String = "",
        firewall: Bool = false,
        firewallLocked: Bool = false
    ) {
        self.id = id
        self.title = title
        self.branch = branch
        self.engine = engine
        self.status = status
        self.runningSubagentCount = runningSubagentCount
        self.pendingDecisionCount = pendingDecisionCount
        self.linkedTodoSeq = linkedTodoSeq
        self.snippet = snippet
        self.updatedAt = updatedAt
        self.firewall = firewall
        self.firewallLocked = firewallLocked
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = (try? c.decode(String.self, forKey: .title)) ?? "新对话"
        branch = try? c.decodeIfPresent(String.self, forKey: .branch)
        engine = (try? c.decode(String.self, forKey: .engine)) ?? "AGY"
        status = (try? c.decode(String.self, forKey: .status)) ?? "idle"
        runningSubagentCount = (try? c.decode(Int.self, forKey: .runningSubagentCount)) ?? 0
        pendingDecisionCount = (try? c.decode(Int.self, forKey: .pendingDecisionCount)) ?? 0
        linkedTodoSeq = try? c.decodeIfPresent(Int.self, forKey: .linkedTodoSeq)
        snippet = (try? c.decode(String.self, forKey: .snippet)) ?? ""
        updatedAt = (try? c.decode(String.self, forKey: .updatedAt)) ?? ""
        firewall = (try? c.decode(Bool.self, forKey: .firewall)) ?? false
        firewallLocked = (try? c.decode(Bool.self, forKey: .firewallLocked)) ?? false
    }
}

struct MobileProjectGroup: Codable, Identifiable, Hashable, Sendable {
    var id: String { repoId }
    let repoId: String
    let repoName: String
    let repoShort: String
    let accent: String?
    let firewall: Bool
    let firewallMobilePolicy: String
    var threads: [MobileThreadSummary]

    init(
        repoId: String,
        repoName: String,
        repoShort: String,
        accent: String? = nil,
        firewall: Bool = false,
        firewallMobilePolicy: String = "e2ee_command",
        threads: [MobileThreadSummary] = []
    ) {
        self.repoId = repoId
        self.repoName = repoName
        self.repoShort = repoShort
        self.accent = accent
        self.firewall = firewall
        self.firewallMobilePolicy = firewallMobilePolicy
        self.threads = threads
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        repoId = try c.decode(String.self, forKey: .repoId)
        repoName = (try? c.decode(String.self, forKey: .repoName)) ?? repoId
        repoShort = (try? c.decode(String.self, forKey: .repoShort)) ?? String(repoName.prefix(2)).uppercased()
        accent = try? c.decodeIfPresent(String.self, forKey: .accent)
        firewall = (try? c.decode(Bool.self, forKey: .firewall)) ?? false
        firewallMobilePolicy = (try? c.decode(String.self, forKey: .firewallMobilePolicy)) ?? "e2ee_command"
        threads = (try? c.decode([MobileThreadSummary].self, forKey: .threads)) ?? []
    }
}

struct MobileWorkspaceSummary: Codable, Equatable, Sendable {
    let totalPendingDecisions: Int
    let totalRunningSubagents: Int
}

struct ListWorkspaceThreadsResult: Codable, Equatable, Sendable {
    let projectGroups: [MobileProjectGroup]
    let freeSpace: [MobileThreadSummary]
    let summary: MobileWorkspaceSummary?

    init(
        projectGroups: [MobileProjectGroup] = [],
        freeSpace: [MobileThreadSummary] = [],
        summary: MobileWorkspaceSummary? = nil
    ) {
        self.projectGroups = projectGroups
        self.freeSpace = freeSpace
        self.summary = summary
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        projectGroups = (try? c.decode([MobileProjectGroup].self, forKey: .projectGroups)) ?? []
        freeSpace = (try? c.decode([MobileThreadSummary].self, forKey: .freeSpace)) ?? []
        summary = try? c.decodeIfPresent(MobileWorkspaceSummary.self, forKey: .summary)
    }
}

// MARK: - Tab 2: Specialist Bots (`list_bots`)

struct MobileBotChannel: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let handle: String
    let badge: String
    let isChief: Bool
    let hostNodeId: String
    let hostNodeName: String
    let isRemoteSuperNode: Bool
    let engine: String
    let modelId: String?
    let effort: String?
    let threadId: String
    var status: String
    var pendingDecisionCount: Int
    var runningSubagentCount: Int
    var lastActivitySnippet: String
    var updatedAt: String

    var engineId: KeelEngineId { KeelEngineId.parse(engine) }
    var isRunning: Bool {
        let s = status.lowercased()
        return s == "running" || s == "working" || s == "streaming" || runningSubagentCount > 0
    }

    init(
        id: String,
        name: String,
        handle: String,
        badge: String,
        isChief: Bool = false,
        hostNodeId: String = "",
        hostNodeName: String = "",
        isRemoteSuperNode: Bool = false,
        engine: String = "AGY",
        modelId: String? = nil,
        effort: String? = nil,
        threadId: String,
        status: String = "idle",
        pendingDecisionCount: Int = 0,
        runningSubagentCount: Int = 0,
        lastActivitySnippet: String = "",
        updatedAt: String = ""
    ) {
        self.id = id
        self.name = name
        self.handle = handle
        self.badge = badge
        self.isChief = isChief
        self.hostNodeId = hostNodeId
        self.hostNodeName = hostNodeName
        self.isRemoteSuperNode = isRemoteSuperNode
        self.engine = engine
        self.modelId = modelId
        self.effort = effort
        self.threadId = threadId
        self.status = status
        self.pendingDecisionCount = pendingDecisionCount
        self.runningSubagentCount = runningSubagentCount
        self.lastActivitySnippet = lastActivitySnippet
        self.updatedAt = updatedAt
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = (try? c.decode(String.self, forKey: .name)) ?? id
        handle = (try? c.decode(String.self, forKey: .handle)) ?? "@\(id)"
        badge = (try? c.decode(String.self, forKey: .badge)) ?? String(name.prefix(1)).uppercased()
        isChief = (try? c.decode(Bool.self, forKey: .isChief)) ?? (handle.lowercased() == "@chief")
        hostNodeId = (try? c.decode(String.self, forKey: .hostNodeId)) ?? ""
        hostNodeName = (try? c.decode(String.self, forKey: .hostNodeName)) ?? ""
        isRemoteSuperNode = (try? c.decode(Bool.self, forKey: .isRemoteSuperNode)) ?? false
        engine = (try? c.decode(String.self, forKey: .engine)) ?? "AGY"
        modelId = try? c.decodeIfPresent(String.self, forKey: .modelId)
        effort = try? c.decodeIfPresent(String.self, forKey: .effort)
        threadId = (try? c.decode(String.self, forKey: .threadId)) ?? "bot-direct:\(id)"
        status = (try? c.decode(String.self, forKey: .status)) ?? "idle"
        pendingDecisionCount = (try? c.decode(Int.self, forKey: .pendingDecisionCount)) ?? 0
        runningSubagentCount = (try? c.decode(Int.self, forKey: .runningSubagentCount)) ?? 0
        lastActivitySnippet = (try? c.decode(String.self, forKey: .lastActivitySnippet)) ?? ""
        updatedAt = (try? c.decode(String.self, forKey: .updatedAt)) ?? ""
    }
}

struct ListBotsResult: Codable, Equatable, Sendable {
    let bots: [MobileBotChannel]
}

// MARK: - Chat Stream & Live Turn Snapshot (Spec 3.3.4)

struct MobileStreamAttachment: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let kind: String
    let path: String?
    let name: String
    let mimeType: String?
    let isDirectory: Bool?
    let imageIndex: UInt32?

    init(
        id: String,
        kind: String = "image",
        path: String? = nil,
        name: String,
        mimeType: String? = nil,
        isDirectory: Bool? = false,
        imageIndex: UInt32? = nil
    ) {
        self.id = id
        self.kind = kind
        self.path = path
        self.name = name
        self.mimeType = mimeType
        self.isDirectory = isDirectory
        self.imageIndex = imageIndex
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decode(String.self, forKey: .id)) ?? UUID().uuidString
        kind = (try? c.decode(String.self, forKey: .kind)) ?? "image"
        path = try? c.decodeIfPresent(String.self, forKey: .path)
        name = (try? c.decode(String.self, forKey: .name)) ?? "attachment"
        mimeType = try? c.decodeIfPresent(String.self, forKey: .mimeType)
        isDirectory = try? c.decodeIfPresent(Bool.self, forKey: .isDirectory)
        imageIndex = try? c.decodeIfPresent(UInt32.self, forKey: .imageIndex)
    }
}

struct MobileStreamItem: Codable, Identifiable, Hashable, Sendable {
    let type: String // "user" | "assistant" | "deliverable" | "plan_proposal" | "auto_summary" | "product_decision" | "delegation_card"
    let id: String
    let time: String
    var text: String
    let engine: String?
    let author: String?
    var thought: String?
    var thoughtSec: Double?
    let attachments: [MobileStreamAttachment]
    // Structured fields for non-user/assistant Rust StreamItem variants (src-tauri/src/types.rs:499-610)
    let title: String?
    let summary: String?
    let headline: String?
    let duration: String?
    let childThreadId: String?
    let role: String?
    let slug: String?
    let status: String?
    let question: String?
    let testsSummary: String?
    let filesCount: Int?
    let resolved: String?
    let stepCount: Int?

    var isUser: Bool { type.lowercased() == "user" }
    var isAssistant: Bool { type.lowercased() == "assistant" }
    var isStructuredCard: Bool {
        switch type.lowercased() {
        case "delegation_card", "plan_proposal", "auto_summary", "product_decision", "deliverable":
            return true
        default:
            return false
        }
    }

    enum CodingKeys: String, CodingKey {
        case type, id, time, text, engine, author, thought, thoughtSec, attachments
        case title, summary, headline, duration, childThreadId, role, slug, status, question
        case testsSummary, filesCount, resolved, steps
    }

    init(
        type: String,
        id: String = UUID().uuidString.lowercased(),
        time: String = "",
        text: String,
        engine: String? = nil,
        author: String? = nil,
        thought: String? = nil,
        thoughtSec: Double? = nil,
        attachments: [MobileStreamAttachment] = [],
        title: String? = nil,
        summary: String? = nil,
        headline: String? = nil,
        duration: String? = nil,
        childThreadId: String? = nil,
        role: String? = nil,
        slug: String? = nil,
        status: String? = nil,
        question: String? = nil,
        testsSummary: String? = nil,
        filesCount: Int? = nil,
        resolved: String? = nil,
        stepCount: Int? = nil
    ) {
        self.type = type
        self.id = id
        self.time = time
        self.text = text
        self.engine = engine
        self.author = author
        self.thought = thought
        self.thoughtSec = thoughtSec
        self.attachments = attachments
        self.title = title
        self.summary = summary
        self.headline = headline
        self.duration = duration
        self.childThreadId = childThreadId
        self.role = role
        self.slug = slug
        self.status = status
        self.question = question
        self.testsSummary = testsSummary
        self.filesCount = filesCount
        self.resolved = resolved
        self.stepCount = stepCount
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        type = (try? c.decode(String.self, forKey: .type)) ?? "assistant"
        id = (try? c.decode(String.self, forKey: .id)) ?? UUID().uuidString.lowercased()
        time = (try? c.decode(String.self, forKey: .time)) ?? ""
        text = (try? c.decode(String.self, forKey: .text)) ?? ""
        engine = try? c.decodeIfPresent(String.self, forKey: .engine)
        author = try? c.decodeIfPresent(String.self, forKey: .author)
        thought = try? c.decodeIfPresent(String.self, forKey: .thought)
        if let secDouble = try? c.decodeIfPresent(Double.self, forKey: .thoughtSec) {
            thoughtSec = secDouble
        } else if let secInt = try? c.decodeIfPresent(Int.self, forKey: .thoughtSec) {
            thoughtSec = Double(secInt)
        } else {
            thoughtSec = nil
        }
        attachments = (try? c.decode([MobileStreamAttachment].self, forKey: .attachments)) ?? []
        title = try? c.decodeIfPresent(String.self, forKey: .title)
        summary = try? c.decodeIfPresent(String.self, forKey: .summary)
        headline = try? c.decodeIfPresent(String.self, forKey: .headline)
        duration = try? c.decodeIfPresent(String.self, forKey: .duration)
        childThreadId = try? c.decodeIfPresent(String.self, forKey: .childThreadId)
        role = try? c.decodeIfPresent(String.self, forKey: .role)
        slug = try? c.decodeIfPresent(String.self, forKey: .slug)
        status = try? c.decodeIfPresent(String.self, forKey: .status)
        question = try? c.decodeIfPresent(String.self, forKey: .question)
        testsSummary = try? c.decodeIfPresent(String.self, forKey: .testsSummary)
        filesCount = try? c.decodeIfPresent(Int.self, forKey: .filesCount)
        resolved = try? c.decodeIfPresent(String.self, forKey: .resolved)
        stepCount = (try? c.decodeIfPresent([AnyCodableValue].self, forKey: .steps))?.count
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(type, forKey: .type)
        try c.encode(id, forKey: .id)
        try c.encode(time, forKey: .time)
        try c.encode(text, forKey: .text)
        try c.encodeIfPresent(engine, forKey: .engine)
        try c.encodeIfPresent(author, forKey: .author)
        try c.encodeIfPresent(thought, forKey: .thought)
        try c.encodeIfPresent(thoughtSec, forKey: .thoughtSec)
        if !attachments.isEmpty {
            try c.encode(attachments, forKey: .attachments)
        }
        try c.encodeIfPresent(title, forKey: .title)
        try c.encodeIfPresent(summary, forKey: .summary)
        try c.encodeIfPresent(headline, forKey: .headline)
        try c.encodeIfPresent(duration, forKey: .duration)
        try c.encodeIfPresent(childThreadId, forKey: .childThreadId)
        try c.encodeIfPresent(role, forKey: .role)
        try c.encodeIfPresent(slug, forKey: .slug)
        try c.encodeIfPresent(status, forKey: .status)
        try c.encodeIfPresent(question, forKey: .question)
        try c.encodeIfPresent(testsSummary, forKey: .testsSummary)
        try c.encodeIfPresent(filesCount, forKey: .filesCount)
        try c.encodeIfPresent(resolved, forKey: .resolved)
    }
}

struct MobileStreamEntry: Codable, Identifiable, Hashable, Sendable {
    var id: String { "\(seq)-\(item.id)" }
    let seq: UInt64
    var item: MobileStreamItem
}

struct AcpLiveTurnToolEvent: Codable, Hashable, Sendable {
    let kind: String
    let toolName: String?
    let text: String
    let time: String
}

struct AcpPlanEntry: Codable, Hashable, Sendable {
    let content: String
    let priority: String?
    let status: String?

    init(content: String, priority: String? = nil, status: String? = nil) {
        self.content = content
        self.priority = priority
        self.status = status
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        content = (try? c.decode(String.self, forKey: .content)) ?? ""
        priority = try? c.decodeIfPresent(String.self, forKey: .priority)
        status = try? c.decodeIfPresent(String.self, forKey: .status)
    }
}

struct AcpLiveTurnSnapshot: Codable, Equatable, Sendable {
    let threadId: String
    let sessionId: String
    let engine: String
    let author: String?
    let startedAtMs: Int64
    let ttftMs: UInt64?
    var phase: String // "thinking" | "tool" | "streaming" | "cancelling"
    var text: String
    var thought: String
    var focusText: String?
    var activeToolName: String?
    var totalToolCalls: Int
    var recentToolEvents: [AcpLiveTurnToolEvent]
    var planEntries: [AcpPlanEntry]

    init(
        threadId: String,
        sessionId: String = "",
        engine: String = "AGY",
        author: String? = nil,
        startedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        ttftMs: UInt64? = nil,
        phase: String = "streaming",
        text: String = "",
        thought: String = "",
        focusText: String? = nil,
        activeToolName: String? = nil,
        totalToolCalls: Int = 0,
        recentToolEvents: [AcpLiveTurnToolEvent] = [],
        planEntries: [AcpPlanEntry] = []
    ) {
        self.threadId = threadId
        self.sessionId = sessionId
        self.engine = engine
        self.author = author
        self.startedAtMs = startedAtMs
        self.ttftMs = ttftMs
        self.phase = phase
        self.text = text
        self.thought = thought
        self.focusText = focusText
        self.activeToolName = activeToolName
        self.totalToolCalls = totalToolCalls
        self.recentToolEvents = recentToolEvents
        self.planEntries = planEntries
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        threadId = try c.decode(String.self, forKey: .threadId)
        sessionId = (try? c.decode(String.self, forKey: .sessionId)) ?? ""
        engine = (try? c.decode(String.self, forKey: .engine)) ?? "AGY"
        author = try? c.decodeIfPresent(String.self, forKey: .author)
        startedAtMs = (try? c.decode(Int64.self, forKey: .startedAtMs)) ?? Int64(Date().timeIntervalSince1970 * 1000)
        ttftMs = try? c.decodeIfPresent(UInt64.self, forKey: .ttftMs)
        phase = (try? c.decode(String.self, forKey: .phase)) ?? "streaming"
        text = (try? c.decode(String.self, forKey: .text)) ?? ""
        thought = (try? c.decode(String.self, forKey: .thought)) ?? ""
        focusText = try? c.decodeIfPresent(String.self, forKey: .focusText)
        activeToolName = try? c.decodeIfPresent(String.self, forKey: .activeToolName)
        totalToolCalls = (try? c.decode(Int.self, forKey: .totalToolCalls)) ?? 0
        recentToolEvents = (try? c.decode([AcpLiveTurnToolEvent].self, forKey: .recentToolEvents)) ?? []
        planEntries = (try? c.decode([AcpPlanEntry].self, forKey: .planEntries)) ?? []
    }
}

struct MobileReminderStrip: Codable, Equatable, Sendable {
    let pendingDecisionCount: Int
    let runningSubagentCount: Int
    let primaryPendingTodoSeq: Int?
}

struct LoadThreadStreamResult: Codable, Equatable, Sendable {
    let threadId: String
    let title: String
    let repoName: String?
    let branch: String?
    let firewall: Bool
    let firewallMobilePolicy: String
    var items: [MobileStreamEntry]
    let totalCount: Int
    let hasMore: Bool
    let oldestSeq: UInt64?
    var liveTurn: AcpLiveTurnSnapshot?
    let reminderStrip: MobileReminderStrip?

    init(
        threadId: String,
        title: String,
        repoName: String? = nil,
        branch: String? = nil,
        firewall: Bool = false,
        firewallMobilePolicy: String = "e2ee_command",
        items: [MobileStreamEntry] = [],
        totalCount: Int = 0,
        hasMore: Bool = false,
        oldestSeq: UInt64? = nil,
        liveTurn: AcpLiveTurnSnapshot? = nil,
        reminderStrip: MobileReminderStrip? = nil
    ) {
        self.threadId = threadId
        self.title = title
        self.repoName = repoName
        self.branch = branch
        self.firewall = firewall
        self.firewallMobilePolicy = firewallMobilePolicy
        self.items = items
        self.totalCount = totalCount
        self.hasMore = hasMore
        self.oldestSeq = oldestSeq
        self.liveTurn = liveTurn
        self.reminderStrip = reminderStrip
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        threadId = try c.decode(String.self, forKey: .threadId)
        title = (try? c.decode(String.self, forKey: .title)) ?? "对话"
        repoName = try? c.decodeIfPresent(String.self, forKey: .repoName)
        branch = try? c.decodeIfPresent(String.self, forKey: .branch)
        firewall = (try? c.decode(Bool.self, forKey: .firewall)) ?? false
        firewallMobilePolicy = (try? c.decode(String.self, forKey: .firewallMobilePolicy)) ?? "e2ee_command"
        items = (try? c.decode([MobileStreamEntry].self, forKey: .items)) ?? []
        totalCount = (try? c.decode(Int.self, forKey: .totalCount)) ?? items.count
        hasMore = (try? c.decode(Bool.self, forKey: .hasMore)) ?? false
        oldestSeq = try? c.decodeIfPresent(UInt64.self, forKey: .oldestSeq)
        liveTurn = try? c.decodeIfPresent(AcpLiveTurnSnapshot.self, forKey: .liveTurn)
        reminderStrip = try? c.decodeIfPresent(MobileReminderStrip.self, forKey: .reminderStrip)
    }
}

struct LiveTurnSnapshotResult: Codable, Equatable, Sendable {
    let liveTurn: AcpLiveTurnSnapshot?
}

// MARK: - Attachment Upload & Prompt Enqueue (Spec 3.3.5)

struct UploadAttachmentParams: Encodable, Sendable {
    let clientUploadId: String
    let name: String
    let mimeType: String
    let base64Data: String
    let imageIndex: UInt32
}

struct UploadAttachmentResult: Codable, Equatable, Sendable {
    let attachmentId: String
    let name: String
    let mimeType: String
    let imageIndex: UInt32?

    init(attachmentId: String, name: String, mimeType: String, imageIndex: UInt32? = nil) {
        self.attachmentId = attachmentId
        self.name = name
        self.mimeType = mimeType
        self.imageIndex = imageIndex
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        attachmentId = try c.decode(String.self, forKey: .attachmentId)
        name = (try? c.decode(String.self, forKey: .name)) ?? "image"
        mimeType = (try? c.decode(String.self, forKey: .mimeType)) ?? "image/jpeg"
        imageIndex = try? c.decodeIfPresent(UInt32.self, forKey: .imageIndex)
    }
}

struct AttachmentRefParam: Encodable, Sendable {
    let attachmentId: String
    let name: String
    let mimeType: String
    let imageIndex: UInt32
}

struct InlineImageParam: Encodable, Sendable {
    let name: String
    let mimeType: String
    let base64Data: String
    let imageIndex: UInt32
}

struct EnqueueThreadPromptParams: Encodable, Sendable {
    let threadId: String
    let clientOperationId: String
    let text: String
    let engine: String
    let agentHandle: String?
    let modelOverride: String?
    let effortOverride: String?
    let attachmentRefs: [AttachmentRefParam]
    let inlineImages: [InlineImageParam]
}

struct EnqueueThreadPromptResult: Codable, Equatable, Sendable {
    let status: String
    let turnId: String?
    let queuedCardId: String?
    let queueDepth: Int?
}

struct CancelTurnResult: Codable, Equatable, Sendable {
    let cancelled: Bool
}

// MARK: - Tab 3: Bot Todos & Structured Question Sets (Spec 3.3.6)

struct MobileBotTodoSummary: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let seq: Int
    let title: String
    let botId: String?
    let botHandle: String
    let botName: String?
    let threadId: String?
    let repoName: String?
    let firewall: Bool
    var status: String // "todo" | "in_progress" | "waiting" | "done" | "cancelled"
    var hasPendingDecision: Bool
    var questionSetId: String?
    var questionPreviewTitle: String?
    var runningSubtaskCount: Int
    var updatedAt: String

    var isPendingDecision: Bool {
        !isDone && (hasPendingDecision || status.lowercased() == "waiting")
    }

    var isDone: Bool {
        let s = status.lowercased()
        return s == "done" || s == "cancelled"
    }

    init(
        id: String,
        seq: Int,
        title: String,
        botId: String? = nil,
        botHandle: String = "@chief",
        botName: String? = nil,
        threadId: String? = nil,
        repoName: String? = nil,
        firewall: Bool = false,
        status: String = "todo",
        hasPendingDecision: Bool = false,
        questionSetId: String? = nil,
        questionPreviewTitle: String? = nil,
        runningSubtaskCount: Int = 0,
        updatedAt: String = ""
    ) {
        self.id = id
        self.seq = seq
        self.title = title
        self.botId = botId
        self.botHandle = botHandle
        self.botName = botName
        self.threadId = threadId
        self.repoName = repoName
        self.firewall = firewall
        self.status = status
        self.hasPendingDecision = hasPendingDecision
        self.questionSetId = questionSetId
        self.questionPreviewTitle = questionPreviewTitle
        self.runningSubtaskCount = runningSubtaskCount
        self.updatedAt = updatedAt
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        seq = (try? c.decode(Int.self, forKey: .seq)) ?? 0
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        botId = try? c.decodeIfPresent(String.self, forKey: .botId)
        botHandle = (try? c.decode(String.self, forKey: .botHandle)) ?? "@chief"
        botName = try? c.decodeIfPresent(String.self, forKey: .botName)
        threadId = try? c.decodeIfPresent(String.self, forKey: .threadId)
        repoName = try? c.decodeIfPresent(String.self, forKey: .repoName)
        firewall = (try? c.decode(Bool.self, forKey: .firewall)) ?? false
        status = (try? c.decode(String.self, forKey: .status)) ?? "todo"
        hasPendingDecision = (try? c.decode(Bool.self, forKey: .hasPendingDecision)) ?? false
        questionSetId = try? c.decodeIfPresent(String.self, forKey: .questionSetId)
        questionPreviewTitle = try? c.decodeIfPresent(String.self, forKey: .questionPreviewTitle)
        runningSubtaskCount = (try? c.decode(Int.self, forKey: .runningSubtaskCount)) ?? 0
        updatedAt = (try? c.decode(String.self, forKey: .updatedAt)) ?? ""
    }
}

struct MobileTodoCounts: Codable, Equatable, Sendable {
    let pending: Int
    let active: Int
    let done: Int
}

struct ListBotTodosResult: Codable, Equatable, Sendable {
    let todos: [MobileBotTodoSummary]
    let counts: MobileTodoCounts?

    init(todos: [MobileBotTodoSummary] = [], counts: MobileTodoCounts? = nil) {
        self.todos = todos
        self.counts = counts
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        todos = (try? c.decode([MobileBotTodoSummary].self, forKey: .todos)) ?? []
        counts = try? c.decodeIfPresent(MobileTodoCounts.self, forKey: .counts)
    }
}

struct StructuredQuestionOption: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let label: String
    let description: String?
    let recommended: Bool

    init(id: String, label: String, description: String? = nil, recommended: Bool = false) {
        self.id = id
        self.label = label
        self.description = description
        self.recommended = recommended
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        label = (try? c.decode(String.self, forKey: .label)) ?? ""
        let decodedId = (try? c.decode(String.self, forKey: .id)) ?? ""
        id = decodedId.isEmpty ? label : decodedId
        description = try? c.decodeIfPresent(String.self, forKey: .description)
        recommended = (try? c.decode(Bool.self, forKey: .recommended)) ?? false
    }
}

struct StructuredQuestionItem: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let question: String
    let description: String?
    let multiSelect: Bool
    let allowFreeText: Bool
    let required: Bool
    let options: [StructuredQuestionOption]

    init(
        id: String,
        question: String,
        description: String? = nil,
        multiSelect: Bool = false,
        allowFreeText: Bool = true,
        required: Bool = true,
        options: [StructuredQuestionOption]
    ) {
        self.id = id
        self.question = question
        self.description = description
        self.multiSelect = multiSelect
        self.allowFreeText = allowFreeText
        self.required = required
        self.options = options
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decode(String.self, forKey: .id)) ?? UUID().uuidString.lowercased()
        question = (try? c.decode(String.self, forKey: .question)) ?? ""
        description = try? c.decodeIfPresent(String.self, forKey: .description)
        multiSelect = (try? c.decode(Bool.self, forKey: .multiSelect)) ?? false
        allowFreeText = (try? c.decode(Bool.self, forKey: .allowFreeText)) ?? true
        required = (try? c.decode(Bool.self, forKey: .required)) ?? true
        options = (try? c.decode([StructuredQuestionOption].self, forKey: .options)) ?? []
    }
}

struct StructuredQuestionAnswer: Codable, Equatable, Sendable {
    let questionId: String
    let selectedOptions: [String]
    let freeText: String?
}

struct StructuredQuestionSet: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let threadId: String
    let title: String
    let contextMarkdown: String?
    let questions: [StructuredQuestionItem]
    var answers: [StructuredQuestionAnswer]?
    var status: String // "pending" | "answered" | "cancelled"
    let createdAt: String?
    var answeredAt: String?
    let todoId: String?

    var isAnswered: Bool { status.lowercased() == "answered" }

    init(
        id: String,
        threadId: String,
        title: String,
        contextMarkdown: String? = nil,
        questions: [StructuredQuestionItem],
        answers: [StructuredQuestionAnswer]? = nil,
        status: String = "pending",
        createdAt: String? = nil,
        answeredAt: String? = nil,
        todoId: String? = nil
    ) {
        self.id = id
        self.threadId = threadId
        self.title = title
        self.contextMarkdown = contextMarkdown
        self.questions = questions
        self.answers = answers
        self.status = status
        self.createdAt = createdAt
        self.answeredAt = answeredAt
        self.todoId = todoId
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        threadId = (try? c.decode(String.self, forKey: .threadId)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        contextMarkdown = try? c.decodeIfPresent(String.self, forKey: .contextMarkdown)
        questions = (try? c.decode([StructuredQuestionItem].self, forKey: .questions)) ?? []
        answers = try? c.decodeIfPresent([StructuredQuestionAnswer].self, forKey: .answers)
        status = (try? c.decode(String.self, forKey: .status)) ?? "pending"
        createdAt = try? c.decodeIfPresent(String.self, forKey: .createdAt)
        answeredAt = try? c.decodeIfPresent(String.self, forKey: .answeredAt)
        todoId = try? c.decodeIfPresent(String.self, forKey: .todoId)
    }
}

struct BotTodoRecord: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let seq: Int
    let title: String
    let botHandle: String?
    let threadId: String?
    let repoId: String?
    let status: String
    let acceptanceCriteria: String?
    let summary: String?
    let firewall: Bool?
    let updatedAt: String?

    enum CodingKeys: String, CodingKey {
        case id, seq, title, botHandle, threadId, repoId, status, acceptanceCriteria, summary, resolutionSummary, firewall, updatedAt
    }

    init(
        id: String,
        seq: Int,
        title: String,
        botHandle: String? = "@chief",
        threadId: String? = nil,
        repoId: String? = nil,
        status: String = "waiting",
        acceptanceCriteria: String? = nil,
        summary: String? = nil,
        firewall: Bool? = false,
        updatedAt: String? = nil
    ) {
        self.id = id
        self.seq = seq
        self.title = title
        self.botHandle = botHandle
        self.threadId = threadId
        self.repoId = repoId
        self.status = status
        self.acceptanceCriteria = acceptanceCriteria
        self.summary = summary
        self.firewall = firewall
        self.updatedAt = updatedAt
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decode(String.self, forKey: .id)) ?? UUID().uuidString.lowercased()
        seq = (try? c.decode(Int.self, forKey: .seq)) ?? 0
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        botHandle = try? c.decodeIfPresent(String.self, forKey: .botHandle)
        threadId = try? c.decodeIfPresent(String.self, forKey: .threadId)
        repoId = try? c.decodeIfPresent(String.self, forKey: .repoId)
        status = (try? c.decode(String.self, forKey: .status)) ?? "todo"
        acceptanceCriteria = try? c.decodeIfPresent(String.self, forKey: .acceptanceCriteria)
        // Align with Rust BotTodoRecord (`resolutionSummary`) while keeping `summary` fallback
        let resSummary = try? c.decodeIfPresent(String.self, forKey: .resolutionSummary)
        let plainSummary = try? c.decodeIfPresent(String.self, forKey: .summary)
        summary = (resSummary?.isEmpty == false) ? resSummary : plainSummary
        firewall = try? c.decodeIfPresent(Bool.self, forKey: .firewall)
        updatedAt = try? c.decodeIfPresent(String.self, forKey: .updatedAt)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(seq, forKey: .seq)
        try c.encode(title, forKey: .title)
        try c.encodeIfPresent(botHandle, forKey: .botHandle)
        try c.encodeIfPresent(threadId, forKey: .threadId)
        try c.encodeIfPresent(repoId, forKey: .repoId)
        try c.encode(status, forKey: .status)
        try c.encodeIfPresent(acceptanceCriteria, forKey: .acceptanceCriteria)
        try c.encodeIfPresent(summary, forKey: .summary)
        try c.encodeIfPresent(firewall, forKey: .firewall)
        try c.encodeIfPresent(updatedAt, forKey: .updatedAt)
    }
}

struct BotTodoActivity: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let kind: String?
    let summary: String
    let createdAt: String?

    enum CodingKeys: String, CodingKey {
        case id, kind, body, summary, createdAt
    }

    init(id: String = UUID().uuidString.lowercased(), kind: String? = nil, summary: String, createdAt: String? = nil) {
        self.id = id
        self.kind = kind
        self.summary = summary
        self.createdAt = createdAt
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decode(String.self, forKey: .id)) ?? UUID().uuidString.lowercased()
        kind = try? c.decodeIfPresent(String.self, forKey: .kind)
        // Align with Rust BotTodoActivity (`body`) while preserving `summary` fallback
        let bodyText = try? c.decodeIfPresent(String.self, forKey: .body)
        let summaryText = try? c.decodeIfPresent(String.self, forKey: .summary)
        summary = (bodyText?.isEmpty == false ? bodyText : summaryText) ?? ""
        createdAt = try? c.decodeIfPresent(String.self, forKey: .createdAt)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encodeIfPresent(kind, forKey: .kind)
        try c.encode(summary, forKey: .body)
        try c.encodeIfPresent(createdAt, forKey: .createdAt)
    }
}

struct BotTodoDetailResult: Codable, Equatable, Sendable {
    let todo: BotTodoRecord
    let activities: [BotTodoActivity]
    var activeQuestionSet: StructuredQuestionSet?

    init(todo: BotTodoRecord, activities: [BotTodoActivity] = [], activeQuestionSet: StructuredQuestionSet? = nil) {
        self.todo = todo
        self.activities = activities
        self.activeQuestionSet = activeQuestionSet
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        todo = try c.decode(BotTodoRecord.self, forKey: .todo)
        activities = (try? c.decode([BotTodoActivity].self, forKey: .activities)) ?? []
        activeQuestionSet = try? c.decodeIfPresent(StructuredQuestionSet.self, forKey: .activeQuestionSet)
    }
}

struct SubmitTodoDecisionParams: Encodable, Sendable {
    let todoRef: String
    let questionSetId: String
    let clientOperationId: String
    let answers: [StructuredQuestionAnswer]
}

struct SubmitTodoDecisionResult: Codable, Equatable, Sendable {
    let questionSet: StructuredQuestionSet?
    let deliveredInTurn: Bool
    let wokeBotHandle: String?
    let todoStatus: String?

    init(
        questionSet: StructuredQuestionSet? = nil,
        deliveredInTurn: Bool = false,
        wokeBotHandle: String? = nil,
        todoStatus: String? = nil
    ) {
        self.questionSet = questionSet
        self.deliveredInTurn = deliveredInTurn
        self.wokeBotHandle = wokeBotHandle
        self.todoStatus = todoStatus
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        questionSet = try? c.decodeIfPresent(StructuredQuestionSet.self, forKey: .questionSet)
        deliveredInTurn = (try? c.decode(Bool.self, forKey: .deliveredInTurn)) ?? false
        wokeBotHandle = try? c.decodeIfPresent(String.self, forKey: .wokeBotHandle)
        todoStatus = try? c.decodeIfPresent(String.self, forKey: .todoStatus)
    }
}

// MARK: - Tab 3: Subagents (`list_subagents`, `steer_subagent`, `cancel_subagent`)

struct MobileSubagentStep: Codable, Identifiable, Hashable, Sendable {
    var id: String { "\(done)-\(text)" }
    let done: Bool
    let text: String
}

struct MobileSubagentLogEntry: Codable, Identifiable, Hashable, Sendable {
    var id: String { "\(ts)-\(text)" }
    let ts: String
    let text: String
    let muted: Bool

    init(ts: String, text: String, muted: Bool = false) {
        self.ts = ts
        self.text = text
        self.muted = muted
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ts = (try? c.decode(String.self, forKey: .ts)) ?? ""
        text = (try? c.decode(String.self, forKey: .text)) ?? ""
        muted = (try? c.decode(Bool.self, forKey: .muted)) ?? false
    }
}

struct MobileSubagentPendingQuestion: Codable, Equatable, Hashable, Sendable {
    let questionId: String
    let question: String
    let options: [String]

    enum CodingKeys: String, CodingKey {
        case id
        case questionId
        case question
        case options
    }

    init(questionId: String, question: String, options: [String] = []) {
        self.questionId = questionId
        self.question = question
        self.options = options
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        // Align with Rust PendingDelegationQuestion (`id`, `options`) while supporting `questionId`
        let decodedId = (try? c.decodeIfPresent(String.self, forKey: .questionId))
            ?? (try? c.decodeIfPresent(String.self, forKey: .id))
        guard let finalId = decodedId, !finalId.isEmpty else {
            throw DecodingError.keyNotFound(
                CodingKeys.id,
                DecodingError.Context(codingPath: decoder.codingPath, debugDescription: "Missing id/questionId")
            )
        }
        questionId = finalId
        question = (try? c.decode(String.self, forKey: .question)) ?? ""
        options = (try? c.decode([String].self, forKey: .options)) ?? []
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(questionId, forKey: .id)
        try c.encode(questionId, forKey: .questionId)
        try c.encode(question, forKey: .question)
        if !options.isEmpty {
            try c.encode(options, forKey: .options)
        }
    }
}

struct MobileSubagentSummary: Codable, Identifiable, Hashable, Sendable {
    var id: String { childThreadId }
    let childThreadId: String
    let parentThreadId: String
    let title: String
    let role: String?
    let ownerHandle: String
    let engine: String
    let repoName: String
    let branch: String
    let firewall: Bool
    var status: String // "running" | "done" | "stopped" | "failed"
    let startedAtMs: Int64?
    var elapsed: String
    let linkedTodoSeq: Int?
    var pendingQuestion: MobileSubagentPendingQuestion?
    var steps: [MobileSubagentStep]
    var recentLogs: [MobileSubagentLogEntry]

    var isRunning: Bool {
        let s = status.lowercased()
        return s == "running" || s == "working" || s == "streaming" || s == "active" || s == "waiting_reply" || s == "pending"
    }

    init(
        childThreadId: String,
        parentThreadId: String = "",
        title: String,
        role: String? = nil,
        ownerHandle: String = "@dev-lead",
        engine: String = "CDX",
        repoName: String = "keel-demo",
        branch: String = "main",
        firewall: Bool = false,
        status: String = "running",
        startedAtMs: Int64? = nil,
        elapsed: String = "00:00",
        linkedTodoSeq: Int? = nil,
        pendingQuestion: MobileSubagentPendingQuestion? = nil,
        steps: [MobileSubagentStep] = [],
        recentLogs: [MobileSubagentLogEntry] = []
    ) {
        self.childThreadId = childThreadId
        self.parentThreadId = parentThreadId
        self.title = title
        self.role = role
        self.ownerHandle = ownerHandle
        self.engine = engine
        self.repoName = repoName
        self.branch = branch
        self.firewall = firewall
        self.status = status
        self.startedAtMs = startedAtMs
        self.elapsed = elapsed
        self.linkedTodoSeq = linkedTodoSeq
        self.pendingQuestion = pendingQuestion
        self.steps = steps
        self.recentLogs = recentLogs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        childThreadId = try c.decode(String.self, forKey: .childThreadId)
        parentThreadId = (try? c.decode(String.self, forKey: .parentThreadId)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? "子任务"
        role = try? c.decodeIfPresent(String.self, forKey: .role)
        ownerHandle = (try? c.decode(String.self, forKey: .ownerHandle)) ?? "@dev-lead"
        engine = (try? c.decode(String.self, forKey: .engine)) ?? "AGY"
        repoName = (try? c.decode(String.self, forKey: .repoName)) ?? ""
        branch = (try? c.decode(String.self, forKey: .branch)) ?? ""
        firewall = (try? c.decode(Bool.self, forKey: .firewall)) ?? false
        status = (try? c.decode(String.self, forKey: .status)) ?? "running"
        startedAtMs = try? c.decodeIfPresent(Int64.self, forKey: .startedAtMs)
        elapsed = (try? c.decode(String.self, forKey: .elapsed)) ?? ""
        linkedTodoSeq = try? c.decodeIfPresent(Int.self, forKey: .linkedTodoSeq)
        pendingQuestion = try? c.decodeIfPresent(MobileSubagentPendingQuestion.self, forKey: .pendingQuestion)
        steps = (try? c.decode([MobileSubagentStep].self, forKey: .steps)) ?? []
        recentLogs = (try? c.decode([MobileSubagentLogEntry].self, forKey: .recentLogs)) ?? []
    }
}

struct ListSubagentsResult: Codable, Equatable, Sendable {
    let running: [MobileSubagentSummary]
    let completed: [MobileSubagentSummary]

    init(running: [MobileSubagentSummary] = [], completed: [MobileSubagentSummary] = []) {
        self.running = running
        self.completed = completed
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        running = (try? c.decode([MobileSubagentSummary].self, forKey: .running)) ?? []
        completed = (try? c.decode([MobileSubagentSummary].self, forKey: .completed)) ?? []
    }
}

struct SteerSubagentParams: Encodable, Sendable {
    let childThreadId: String
    let text: String
    let questionId: String?
    let clientOperationId: String
}

struct SteerSubagentResult: Codable, Equatable, Sendable {
    let ok: Bool
    let deliveryMode: String?
}

struct CancelSubagentResult: Codable, Equatable, Sendable {
    let cancelled: Bool
}

// MARK: - Inner Mesh Topology (`mesh_status`, Spec 3.3.7)

struct MobileMeshNodeInfo: Codable, Identifiable, Equatable, Sendable {
    var id: String { nodeId }
    let nodeId: String
    let displayName: String
    let role: String
    let platform: String
    let online: Bool
    let transportMode: String?
    let rttMs: Int?
}

struct MobileMeshTopology: Codable, Equatable, Sendable {
    let meshId: String?
    let meshName: String
    let onlineCount: Int
    let totalCount: Int
    let firewallRepoCount: Int
    let firewallMobilePolicy: String
    let nodes: [MobileMeshNodeInfo]

    init(
        meshId: String? = nil,
        meshName: String = "Keel Mesh",
        onlineCount: Int = 0,
        totalCount: Int = 0,
        firewallRepoCount: Int = 0,
        firewallMobilePolicy: String = "e2ee_command",
        nodes: [MobileMeshNodeInfo] = []
    ) {
        self.meshId = meshId
        self.meshName = meshName
        self.onlineCount = onlineCount
        self.totalCount = totalCount
        self.firewallRepoCount = firewallRepoCount
        self.firewallMobilePolicy = firewallMobilePolicy
        self.nodes = nodes
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        meshId = try? c.decodeIfPresent(String.self, forKey: .meshId)
        meshName = (try? c.decode(String.self, forKey: .meshName)) ?? "Keel Mesh"
        onlineCount = (try? c.decode(Int.self, forKey: .onlineCount)) ?? 0
        totalCount = (try? c.decode(Int.self, forKey: .totalCount)) ?? 0
        firewallRepoCount = (try? c.decode(Int.self, forKey: .firewallRepoCount)) ?? 0
        firewallMobilePolicy = (try? c.decode(String.self, forKey: .firewallMobilePolicy)) ?? "e2ee_command"
        nodes = (try? c.decode([MobileMeshNodeInfo].self, forKey: .nodes)) ?? []
    }
}

// MARK: - WebSocket Real-Time Frames (Spec 2.6)

struct MobileWsDownlinkFrame: Codable, Sendable {
    let type: String // "connected" | "workstation_status" | "keepalive" | "e2ee_event"
    let routeNodeId: String?
    let workstationOnline: Bool?
    let online: Bool?
    let lastSeenMs: Int64?
    let serverTimeMs: Int64?
    let seq: UInt64?
    let e2ee: MobileE2eeEnvelope?
}

struct MobileEventInnerPayload: Decodable, Sendable {
    let kind: String // "event" | "replay_gap"
    let seq: UInt64?
    let timestamp: String?
    let event: String?
    let payload: AnyCodableValue?
    let oldestAvailableSeq: UInt64?
    let latestSeq: UInt64?
}

/// Lightweight Sendable JSON value for untyped real-time event payloads.
enum AnyCodableValue: Decodable, Equatable, Sendable {
    case string(String)
    case int(Int64)
    case double(Double)
    case bool(Bool)
    case array([AnyCodableValue])
    case object([String: AnyCodableValue])
    case null

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let b = try? container.decode(Bool.self) {
            self = .bool(b)
        } else if let i = try? container.decode(Int64.self) {
            self = .int(i)
        } else if let d = try? container.decode(Double.self) {
            self = .double(d)
        } else if let s = try? container.decode(String.self) {
            self = .string(s)
        } else if let arr = try? container.decode([AnyCodableValue].self) {
            self = .array(arr)
        } else if let obj = try? container.decode([String: AnyCodableValue].self) {
            self = .object(obj)
        } else {
            self = .null
        }
    }

    var objectValue: [String: AnyCodableValue]? {
        if case .object(let dict) = self { return dict }
        return nil
    }

    var stringValue: String? {
        if case .string(let s) = self { return s }
        return nil
    }

    var intValue: Int? {
        switch self {
        case .int(let v): return Int(v)
        case .double(let d): return Int(d)
        default: return nil
        }
    }

    var boolValue: Bool? {
        if case .bool(let b) = self { return b }
        return nil
    }

    subscript(key: String) -> AnyCodableValue? {
        objectValue?[key]
    }
}

// MARK: - Navigation Destinations (Typed Hashable Values)

struct ChatRouteDestination: Hashable, Sendable {
    let threadId: String
    let title: String
    let subtitle: String
    let backLabel: String
    let engine: String
    let agentHandle: String?
    let isBot: Bool
    let isRemoteSuperNode: Bool
    let firewall: Bool
    let firewallLocked: Bool
}

struct SubagentRouteDestination: Hashable, Sendable {
    let childThreadId: String
    let focusComposer: Bool
}

// MARK: - Cached Time Formatters (Zero Per-Cell Allocation)

enum KeelTimeFormat {
    private static let lock = NSLock()
    private static let isoFractional: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()
    private static let isoPlain: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime]
        return f
    }()
    private static let clockFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "zh_CN")
        f.dateFormat = "HH:mm"
        return f
    }()
    private static let monthDayFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "zh_CN")
        f.dateFormat = "MM/dd"
        return f
    }()

    static func isoNow() -> String {
        lock.lock()
        defer { lock.unlock() }
        return isoPlain.string(from: Date())
    }

    static func clockNow() -> String {
        lock.lock()
        defer { lock.unlock() }
        return clockFormatter.string(from: Date())
    }

    static func monthDay(from date: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return monthDayFormatter.string(from: date)
    }

    static func parseIso(_ raw: String) -> Date? {
        guard !raw.isEmpty else { return nil }
        lock.lock()
        defer { lock.unlock() }
        return isoFractional.date(from: raw) ?? isoPlain.date(from: raw)
    }

    static func relativeLabel(from raw: String) -> String {
        guard !raw.isEmpty else { return "刚刚" }
        guard let date = parseIso(raw) else { return raw }
        let sec = Int(Date().timeIntervalSince(date))
        if sec < 45 { return "刚刚" }
        if sec < 3600 { return "\(max(1, sec / 60))m" }
        if sec < 86400 {
            lock.lock()
            let hm = clockFormatter.string(from: date)
            lock.unlock()
            return hm
        }
        if sec < 172800 { return "昨天" }
        return "\(sec / 86400)天前"
    }
}
