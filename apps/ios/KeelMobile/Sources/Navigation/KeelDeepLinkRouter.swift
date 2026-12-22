import Foundation

// MARK: - Root Tabs & Work Hub Navigation Types

enum KeelRootTab: Int, Hashable, CaseIterable, Sendable {
    case chats = 0
    case bots = 1
    case work = 2
    case settings = 3

    var title: String {
        switch self {
        case .chats: return "对话"
        case .bots: return "Bot"
        case .work: return "事项"
        case .settings: return "设置"
        }
    }
}

enum KeelWorkSegment: String, Hashable, CaseIterable, Sendable {
    case todos
    case subtasks

    var title: String {
        switch self {
        case .todos: return "事项"
        case .subtasks: return "子任务"
        }
    }
}

enum KeelTodoFilter: String, Hashable, CaseIterable, Sendable {
    case pending
    case active
    case done

    var title: String {
        switch self {
        case .pending: return "待拍板"
        case .active: return "进行中"
        case .done: return "已完成"
        }
    }
}

// MARK: - Deep Link Targets & Strict Validation (Spec 4.2)

enum KeelDeepLinkTarget: Equatable, Sendable {
    case todo(seq: Int)
    case thread(id: String)
    case bot(handle: String) // Always normalized with leading "@"
    case mobilePair(rawUri: String, ticket: MobilePairTicketV2)
}

enum KeelDeepLinkError: LocalizedError, Equatable, Sendable {
    case unsupportedScheme(String?)
    case unsupportedHost(String?)
    case invalidTodoSeq(String)
    case invalidThreadId(String)
    case invalidBotHandle(String)
    case invalidPairTicket(String)

    var errorDescription: String? {
        switch self {
        case .unsupportedScheme(let s):
            return "不支持的深链协议：\(s ?? "空")"
        case .unsupportedHost(let h):
            return "不支持的深链路由：\(h ?? "空")"
        case .invalidTodoSeq(let v):
            return "事项编号无效：\(v)"
        case .invalidThreadId(let v):
            return "会话 ID 无效：\(v)"
        case .invalidBotHandle(let v):
            return "Bot 标识无效：\(v)"
        case .invalidPairTicket(let msg):
            return "配对深链无效：\(msg)"
        }
    }
}

enum KeelDeepLinkRouter {
    // Compiled once at launch; strictly anchored with \A...\z so trailing %0A newline injection is rejected.
    private static let todoSeqRegex = try! NSRegularExpression(pattern: "\\A[1-9][0-9]{0,8}\\z")
    private static let threadIdRegex = try! NSRegularExpression(pattern: "\\A[A-Za-z0-9_-]{1,64}\\z")
    private static let botHandleRegex = try! NSRegularExpression(pattern: "\\A@?[A-Za-z0-9_-]{1,32}\\z")

    static func parse(_ url: URL) -> Result<KeelDeepLinkTarget, KeelDeepLinkError> {
        guard url.scheme?.lowercased() == "keel" else {
            return .failure(.unsupportedScheme(url.scheme))
        }
        guard let host = url.host?.lowercased(), !host.isEmpty else {
            return .failure(.unsupportedHost(url.host))
        }

        switch host {
        case "todo":
            let value = singlePathSegment(from: url)
            guard matches(todoSeqRegex, value), let seq = Int(value), seq > 0 else {
                return .failure(.invalidTodoSeq(value))
            }
            return .success(.todo(seq: seq))

        case "thread":
            let value = singlePathSegment(from: url)
            guard matches(threadIdRegex, value) else {
                return .failure(.invalidThreadId(value))
            }
            return .success(.thread(id: value))

        case "bot":
            let value = singlePathSegment(from: url)
            guard matches(botHandleRegex, value) else {
                return .failure(.invalidBotHandle(value))
            }
            let normalized = value.hasPrefix("@") ? value : "@\(value)"
            return .success(.bot(handle: normalized))

        case "mobile-pair":
            guard url.path.isEmpty || url.path == "/" else {
                return .failure(.invalidPairTicket("配对深链不允许附加路径 \(url.path)"))
            }
            do {
                let ticket = try MobilePairTicketV2.parse(uri: url.absoluteString)
                return .success(.mobilePair(rawUri: url.absoluteString, ticket: ticket))
            } catch {
                return .failure(.invalidPairTicket(error.localizedDescription))
            }

        default:
            return .failure(.unsupportedHost(host))
        }
    }

    static func parse(string: String) -> Result<KeelDeepLinkTarget, KeelDeepLinkError> {
        let trimmed = string.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: trimmed) else {
            return .failure(.unsupportedScheme(nil))
        }
        return parse(url)
    }

    /// Drops strictly one leading "/" from URL.path so nested paths or traversal like `/../x` are rejected.
    private static func singlePathSegment(from url: URL) -> String {
        let rawPath = url.path
        if rawPath.hasPrefix("/") {
            return String(rawPath.dropFirst())
        }
        return rawPath
    }

    private static func matches(_ regex: NSRegularExpression, _ value: String) -> Bool {
        guard !value.isEmpty else { return false }
        let range = NSRange(value.startIndex..<value.endIndex, in: value)
        return regex.firstMatch(in: value, options: [], range: range) != nil
    }
}
