import Foundation

// MARK: - Atomic Image Draft Numbering (Spec 3.3.5, Aligned with src/lib/imagePlaceholders.ts)

struct KeelImageDraftItem: Identifiable, Equatable, Sendable {
    let id: String
    let imageIndex: UInt32
    let name: String
    let mimeType: String
    let data: Data
    let thumbnailData: Data?
    var attachmentId: String?

    var placeholderToken: String {
        "[图片 #\(imageIndex)]"
    }

    var chipLabel: String {
        "图片 #\(imageIndex)"
    }
}

enum KeelImageDraftError: LocalizedError, Equatable, Sendable {
    case maxImagesReached(Int)
    case imageTooLarge(Int)
    case unsupportedMimeType(String)

    var errorDescription: String? {
        switch self {
        case .maxImagesReached(let max):
            return "单条消息最多附加 \(max) 张图片"
        case .imageTooLarge(let maxBytes):
            let mb = maxBytes / (1024 * 1024)
            return "单张图片压缩后不可超过 \(mb) MB"
        case .unsupportedMimeType(let mime):
            return "不支持的图片格式：\(mime)"
        }
    }
}

struct KeelImageDraftState: Equatable, Sendable {
    static let maxImages = 4
    static let maxSingleImageBytes = 2 * 1024 * 1024
    static let allowedMimeTypes: Set<String> = [
        "image/jpeg",
        "image/png",
        "image/webp",
        "image/gif",
    ]

    private(set) var items: [KeelImageDraftItem] = []
    private(set) var nextImageSeq: UInt32 = 0

    var isEmpty: Bool { items.isEmpty }
    var canAddMore: Bool { items.count < Self.maxImages }

    @discardableResult
    mutating func appendImage(
        id: String = UUID().uuidString.lowercased(),
        name: String,
        mimeType: String,
        data: Data,
        thumbnailData: Data? = nil
    ) throws -> KeelImageDraftItem {
        guard items.count < Self.maxImages else {
            throw KeelImageDraftError.maxImagesReached(Self.maxImages)
        }
        let normalizedMime = mimeType.lowercased()
        guard Self.allowedMimeTypes.contains(normalizedMime) else {
            throw KeelImageDraftError.unsupportedMimeType(mimeType)
        }
        guard !data.isEmpty, data.count <= Self.maxSingleImageBytes else {
            throw KeelImageDraftError.imageTooLarge(Self.maxSingleImageBytes)
        }

        let used = Set(items.map(\.imageIndex))
        var candidate: UInt32 = nextImageSeq < UInt32.max ? (nextImageSeq + 1) : 1
        while used.contains(candidate) {
            candidate = candidate < UInt32.max ? (candidate + 1) : 1
        }
        nextImageSeq = candidate

        let item = KeelImageDraftItem(
            id: id,
            imageIndex: candidate,
            name: name,
            mimeType: normalizedMime,
            data: data,
            thumbnailData: thumbnailData,
            attachmentId: nil
        )
        items.append(item)
        return item
    }

    /// Removes an image chip WITHOUT renumbering remaining images.
    /// Resets `nextImageSeq` back to 0 only once all images are removed.
    mutating func removeImage(id: String) {
        items.removeAll { $0.id == id }
        if items.isEmpty {
            nextImageSeq = 0
        }
    }

    mutating func markUploaded(id: String, attachmentId: String) {
        if let idx = items.firstIndex(where: { $0.id == id }) {
            items[idx].attachmentId = attachmentId
        }
    }

    mutating func clear() {
        items.removeAll()
        nextImageSeq = 0
    }

    /// Formats prompt text aligned with Spec 3.3.5:
    /// Prepends any missing `[图片 #N]` placeholders in order before user text.
    func composePromptText(userText: String) -> String {
        let trimmed = userText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !items.isEmpty else { return trimmed }

        let missingTokens = items
            .map(\.placeholderToken)
            .filter { !trimmed.contains($0) }

        guard !missingTokens.isEmpty else { return trimmed }
        let prefix = missingTokens.joined(separator: " ")
        if trimmed.isEmpty {
            return prefix
        }
        return "\(prefix) \(trimmed)"
    }
}

// MARK: - Inline Markdown DeepLink & Atomic Image Token Parser

enum KeelInlineSegment: Equatable, Sendable {
    case text(String)
    case imageRef(index: UInt32)
    case deepLink(label: String, url: URL, target: KeelDeepLinkTarget)
}

enum KeelInlineTextParser {
    private static let linkRegex = try! NSRegularExpression(
        pattern: "\\[([^\\]]+)\\]\\((keel://[^\\s\\)]+)\\)"
    )
    private static let imageRefRegex = try! NSRegularExpression(
        pattern: "\\[图片 #([1-9][0-9]{0,8})\\]"
    )

    static func parseAssistantText(_ text: String) -> [KeelInlineSegment] {
        let nsText = text as NSString
        let fullRange = NSRange(location: 0, length: nsText.length)
        let matches = linkRegex.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else {
            return text.isEmpty ? [] : [.text(text)]
        }

        var segments: [KeelInlineSegment] = []
        var cursor = 0

        for match in matches {
            if match.range.location > cursor {
                let prefix = nsText.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
                if !prefix.isEmpty {
                    segments.append(.text(prefix))
                }
            }

            let label = nsText.substring(with: match.range(at: 1))
            let urlStr = nsText.substring(with: match.range(at: 2))
            if let url = URL(string: urlStr),
               case .success(let target) = KeelDeepLinkRouter.parse(url) {
                segments.append(.deepLink(label: label, url: url, target: target))
            } else {
                segments.append(.text(nsText.substring(with: match.range)))
            }
            cursor = match.range.location + match.range.length
        }

        if cursor < nsText.length {
            let tail = nsText.substring(with: NSRange(location: cursor, length: nsText.length - cursor))
            if !tail.isEmpty {
                segments.append(.text(tail))
            }
        }
        return segments
    }

    static func parseUserText(_ text: String) -> [KeelInlineSegment] {
        let nsText = text as NSString
        let fullRange = NSRange(location: 0, length: nsText.length)
        let matches = imageRefRegex.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else {
            return text.isEmpty ? [] : [.text(text)]
        }

        var segments: [KeelInlineSegment] = []
        var cursor = 0

        for match in matches {
            if match.range.location > cursor {
                let prefix = nsText.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
                if !prefix.isEmpty {
                    segments.append(.text(prefix))
                }
            }
            let numStr = nsText.substring(with: match.range(at: 1))
            if let idx = UInt32(numStr) {
                segments.append(.imageRef(index: idx))
            } else {
                segments.append(.text(nsText.substring(with: match.range)))
            }
            cursor = match.range.location + match.range.length
        }

        if cursor < nsText.length {
            let tail = nsText.substring(with: NSRange(location: cursor, length: nsText.length - cursor))
            if !tail.isEmpty {
                segments.append(.text(tail))
            }
        }
        return segments
    }
}
