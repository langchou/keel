import Foundation
import ImageIO
import UIKit

// MARK: - Lock-Screen Push Channel Abstraction (Spec 4.3 — Zero APNs Entitlement Pollution)

protocol LockScreenPushProvider: Sendable {
    var channelId: String { get }
    var displayName: String { get }
    var subtitle: String { get }
    var isAvailableInSideloadBuild: Bool { get }
}

/// Active self-hosted Bark blind push channel (zero code/prompt leak, carries `keel://` deep link).
struct SelfHostedBarkPushProvider: LockScreenPushProvider, Sendable {
    let channelId = "bark_self_hosted"
    let displayName = "自托管 Bark 盲推"
    let subtitle = "免费侧载方案 · keel:// 深链直跳"
    let isAvailableInSideloadBuild = true

    /// Normalizes `bark://` / `barks://` (case-insensitive) or `https://` self-hosted Bark endpoints safely.
    static func normalizeEndpoint(_ raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let lower = trimmed.lowercased()
        let converted: String
        if lower.hasPrefix("barks://") {
            converted = "https://" + trimmed.dropFirst("barks://".count)
        } else if lower.hasPrefix("bark://") {
            converted = "http://" + trimmed.dropFirst("bark://".count)
        } else {
            converted = trimmed
        }
        guard let url = URL(string: converted),
              let scheme = url.scheme?.lowercased(),
              (scheme == "https" || scheme == "http"),
              let host = url.host, !host.isEmpty
        else { return nil }
        return url
    }

    /// Sends a strictly sanitized blind-push test notification (zero source code, prompt, or secret text).
    static func sendBlindTestPush(to endpointRaw: String, hostLabel: String) async throws {
        guard let url = normalizeEndpoint(endpointRaw) else {
            throw NSError(
                domain: "ai.keel.mobile.push",
                code: 400,
                userInfo: [NSLocalizedDescriptionKey: "请先填写有效的自托管 Bark 地址（HTTPS）"]
            )
        }

        let safeHost = hostLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Keel"
            : String(hostLabel.prefix(24))

        let payload: [String: String] = [
            "title": "[\(safeHost)] 盲推通道连通测试",
            "body": "点此通过 keel:// 深链回到 Keel 手机端",
            "group": "Keel",
            "url": "keel://bot/chief",
            "sound": "minuet",
            "level": "active",
        ]

        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 12
        request.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        request.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: payload)

        // Use ephemeral session so Bark endpoint URL containing device key is never written to disk URLCache
        let ephemeral = URLSession(configuration: .ephemeral)
        defer { ephemeral.finishTasksAndInvalidate() }
        let (_, response) = try await ephemeral.data(for: request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            let code = (response as? HTTPURLResponse)?.statusCode ?? -1
            throw NSError(
                domain: "ai.keel.mobile.push",
                code: code,
                userInfo: [NSLocalizedDescriptionKey: "自托管 Bark 网关返回 HTTP \(code)"]
            )
        }
    }
}

/// Strictly decoupled APNs placeholder:
/// Does not invoke remote notification registration APIs and requires zero APNs entitlements.
struct NativeApnsPushProviderPlaceholder: LockScreenPushProvider, Sendable {
    let channelId = "apns_reserved"
    let displayName = "原生 APNs 推送"
    let subtitle = "预留通道 · 需 Apple 开发者账号"
    let isAvailableInSideloadBuild = false
    let detailNotice = "预留通道 · 需付费 Apple 开发者账号配置推送证书后启用。当前免费侧载版本严禁声明推送 Entitlement，以避免 0xe8008016 签名失败。"
}

// MARK: - SideStore 7-Day Resign Cycle Tracker

struct SideStoreResignStatus: Equatable, Sendable {
    let lastSignedAt: Date
    let expiresAt: Date
    let daysRemaining: Int
    let expiryMonthDay: String
    let isExpiringSoon: Bool

    static func compute(lastSignedAt: Date, now: Date = Date()) -> SideStoreResignStatus {
        let cycleSeconds: TimeInterval = 7 * 24 * 60 * 60
        let expiresAt = lastSignedAt.addingTimeInterval(cycleSeconds)
        let remainingSeconds = expiresAt.timeIntervalSince(now)
        let days = max(0, Int(ceil(remainingSeconds / 86_400)))
        return SideStoreResignStatus(
            lastSignedAt: lastSignedAt,
            expiresAt: expiresAt,
            daysRemaining: days,
            expiryMonthDay: KeelTimeFormat.monthDay(from: expiresAt),
            isExpiringSoon: days <= 2
        )
    }
}

// MARK: - Memory-Safe ImageIO Preprocessor (Spec 3.3.5: <= 2048px, JPEG 0.82, <= 2 MiB, + 60px thumbnail)

enum KeelImageProcessor {
    static let maxLongEdge: Int = 2048
    static let thumbnailPixels: Int = 60
    static let jpegQuality: CGFloat = 0.82
    static let maxPngPassthroughBytes = 1_572_864 // 1.5 MiB
    static let maxOutputBytes = KeelImageDraftState.maxSingleImageBytes

    struct ProcessedImage: Sendable {
        let data: Data
        let thumbnailData: Data?
        let mimeType: String
        let suggestedFilename: String
    }

    /// Downsamples directly via ImageIO without decoding 48MP raw bitmaps into memory,
    /// honors EXIF orientation, and produces a tiny 60px thumbnail for zero-jank UI chip rendering.
    static func prepareForUpload(rawImageData: Data, preferredName: String = "IMG.jpg") async throws -> ProcessedImage {
        try await Task.detached(priority: .userInitiated) {
            let sourceOptions: [CFString: Any] = [kCGImageSourceShouldCache: false]
            guard let source = CGImageSourceCreateWithData(rawImageData as CFData, sourceOptions as CFDictionary) else {
                throw KeelImageDraftError.unsupportedMimeType("无法解码图片")
            }

            let sourceType = (CGImageSourceGetType(source) as String?)?.lowercased() ?? ""
            let isPngSource = sourceType.contains("png")

            // Downsample directly to <= 2048px with EXIF orientation transform applied
            let downsampleOpts: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: maxLongEdge,
            ]
            guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, downsampleOpts as CFDictionary) else {
                throw KeelImageDraftError.unsupportedMimeType("图片缩放解码失败")
            }

            // Generate lightweight 60x60 px thumbnail off-main-thread for chip rendering
            let thumbOpts: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: thumbnailPixels,
            ]
            let thumbData: Data? = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOpts as CFDictionary)
                .flatMap { UIImage(cgImage: $0).jpegData(compressionQuality: 0.75) }

            return try encodeCGImage(
                cgImage,
                thumbnailData: thumbData,
                preferPngIfTransparent: isPngSource,
                preferredName: preferredName
            )
        }.value
    }

    static func prepareForUpload(uiImage: UIImage, preferredName: String = "CAM.jpg") async throws -> ProcessedImage {
        try await Task.detached(priority: .userInitiated) {
            let scaled = downscaleUIImageNormalized(uiImage, maxLongEdge: CGFloat(maxLongEdge))
            let thumb = downscaleUIImageNormalized(scaled, maxLongEdge: CGFloat(thumbnailPixels))
            let thumbData = thumb.jpegData(compressionQuality: 0.75)
            guard let cgImage = scaled.cgImage else {
                throw KeelImageDraftError.unsupportedMimeType("相机图片编码失败")
            }
            return try encodeCGImage(
                cgImage,
                thumbnailData: thumbData,
                preferPngIfTransparent: false,
                preferredName: preferredName
            )
        }.value
    }

    private static func encodeCGImage(
        _ cgImage: CGImage,
        thumbnailData: Data?,
        preferPngIfTransparent: Bool,
        preferredName: String
    ) throws -> ProcessedImage {
        let image = UIImage(cgImage: cgImage)
        let base = (preferredName as NSString).deletingPathExtension
        let safeBase = base.isEmpty ? "IMG" : base

        if preferPngIfTransparent && hasAlphaChannel(cgImage),
           let pngData = image.pngData(),
           pngData.count <= maxPngPassthroughBytes {
            return ProcessedImage(
                data: pngData,
                thumbnailData: thumbnailData,
                mimeType: "image/png",
                suggestedFilename: "\(safeBase).png"
            )
        }

        let qualities: [CGFloat] = [jpegQuality, 0.70, 0.56]
        for q in qualities {
            if let jpeg = image.jpegData(compressionQuality: q), jpeg.count <= maxOutputBytes {
                return ProcessedImage(
                    data: jpeg,
                    thumbnailData: thumbnailData,
                    mimeType: "image/jpeg",
                    suggestedFilename: "\(safeBase).jpg"
                )
            }
        }

        throw KeelImageDraftError.imageTooLarge(maxOutputBytes)
    }

    private static func downscaleUIImageNormalized(_ image: UIImage, maxLongEdge: CGFloat) -> UIImage {
        let width = image.size.width * image.scale
        let height = image.size.height * image.scale
        let longest = max(width, height)
        let targetSize: CGSize
        if longest > maxLongEdge && longest > 0 {
            let ratio = maxLongEdge / longest
            targetSize = CGSize(width: max(1, floor(width * ratio)), height: max(1, floor(height * ratio)))
        } else {
            targetSize = CGSize(width: max(1, floor(width)), height: max(1, floor(height)))
        }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.0
        format.opaque = true
        let renderer = UIGraphicsImageRenderer(size: targetSize, format: format)
        return renderer.image { _ in
            image.draw(in: CGRect(origin: .zero, size: targetSize))
        }
    }

    private static func hasAlphaChannel(_ cgImage: CGImage) -> Bool {
        switch cgImage.alphaInfo {
        case .first, .last, .premultipliedFirst, .premultipliedLast:
            return true
        default:
            return false
        }
    }
}
