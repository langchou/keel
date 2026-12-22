import CryptoKit
import Foundation
import Security

// MARK: - Crypto Errors

enum KeelCryptoError: LocalizedError, Equatable, Sendable {
    case invalidHex(String)
    case invalidBase64Url(String)
    case invalidKeyLength(expected: Int, actual: Int)
    case invalidTicket(String)
    case unsupportedVersion(Int)
    case lowOrderSharedSecret
    case invalidSignature
    case serverNodeMismatch(expected: String, actual: String)
    case senderMismatch(expected: String, actual: String)
    case recipientMismatch(expected: String, actual: String)
    case pairResponseMismatch(String)
    case timestampSkewExceeded(skewMs: Int64)
    case malformedCiphertext
    case decryptionFailed
    case randomGenerationFailed(OSStatus)
    case invalidDeviceName

    var errorDescription: String? {
        switch self {
        case .invalidHex(let field):
            return "十六进制字段格式无效（\(field)）"
        case .invalidBase64Url(let field):
            return "Base64URL 字段格式无效（\(field)）"
        case .invalidKeyLength(let expected, let actual):
            return "密钥长度无效：期望 \(expected) 字节，实际 \(actual) 字节"
        case .invalidTicket(let reason):
            return "配对票据无效：\(reason)"
        case .unsupportedVersion(let v):
            return "不支持的协议版本：v\(v)"
        case .lowOrderSharedSecret:
            return "检测到非法低阶 ECDH 共享密钥"
        case .invalidSignature:
            return "签名校验失败"
        case .serverNodeMismatch(let expected, let actual):
            return "服务端节点身份不匹配（期望 \(expected.prefix(8))，实际 \(actual.prefix(8))）"
        case .senderMismatch(let expected, let actual):
            return "密文发送节点不匹配（期望 \(expected.prefix(8))，实际 \(actual.prefix(8))）"
        case .recipientMismatch(let expected, let actual):
            return "密文接收节点不匹配（期望 \(expected.prefix(8))，实际 \(actual.prefix(8))）"
        case .pairResponseMismatch(let detail):
            return "配对响应安全核验失败：\(detail)"
        case .timestampSkewExceeded(let skewMs):
            return "时间偏移超出允许窗口（\(skewMs) ms）"
        case .malformedCiphertext:
            return "密文载荷长度不足或损坏"
        case .decryptionFailed:
            return "端到端密文解密或认证失败"
        case .randomGenerationFailed(let status):
            return "系统安全随机数生成失败（OSStatus \(status)）"
        case .invalidDeviceName:
            return "设备名称长度必须为 1–64 字节 UTF-8"
        }
    }
}

// MARK: - Low-Allocation Hex & Base64URL No-Pad Codec

enum KeelCryptoCodec {
    private static let hexChars: [UInt8] = Array("0123456789abcdef".utf8)

    static func hexEncode(_ data: Data) -> String {
        var out = [UInt8]()
        out.reserveCapacity(data.count * 2)
        for byte in data {
            out.append(hexChars[Int(byte >> 4)])
            out.append(hexChars[Int(byte & 0x0F)])
        }
        return String(decoding: out, as: UTF8.self)
    }

    static func hexDecode(_ hex: String, expectedByteCount: Int? = nil, field: String = "hex") throws -> Data {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        let bytes = Array(trimmed.utf8)
        guard !bytes.isEmpty, bytes.count % 2 == 0 else {
            throw KeelCryptoError.invalidHex(field)
        }
        let byteCount = bytes.count / 2
        if let expected = expectedByteCount, byteCount != expected {
            throw KeelCryptoError.invalidKeyLength(expected: expected, actual: byteCount)
        }
        var result = Data(capacity: byteCount)
        var i = 0
        while i < bytes.count {
            guard let hi = hexNibble(bytes[i]), let lo = hexNibble(bytes[i + 1]) else {
                throw KeelCryptoError.invalidHex(field)
            }
            result.append((hi << 4) | lo)
            i += 2
        }
        return result
    }

    private static func hexNibble(_ c: UInt8) -> UInt8? {
        switch c {
        case 48...57: return c - 48           // 0-9
        case 65...70: return c - 65 + 10      // A-F
        case 97...102: return c - 97 + 10     // a-f
        default: return nil
        }
    }

    static func base64UrlNoPadEncode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    static func base64UrlNoPadDecode(_ raw: String, field: String = "base64url") throws -> Data {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw KeelCryptoError.invalidBase64Url(field)
        }
        // Reject standard base64 chars and explicit padding so decoding stays strictly URL_SAFE_NO_PAD
        for b in trimmed.utf8 {
            let valid = (b >= 65 && b <= 90)   // A-Z
                || (b >= 97 && b <= 122)       // a-z
                || (b >= 48 && b <= 57)        // 0-9
                || b == 45                     // -
                || b == 95                     // _
            if !valid {
                throw KeelCryptoError.invalidBase64Url(field)
            }
        }
        var standard = trimmed
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let remainder = standard.count % 4
        if remainder == 1 {
            throw KeelCryptoError.invalidBase64Url(field)
        } else if remainder > 0 {
            standard.append(String(repeating: "=", count: 4 - remainder))
        }
        guard let decoded = Data(base64Encoded: standard) else {
            throw KeelCryptoError.invalidBase64Url(field)
        }
        return decoded
    }

    static func randomBytes(count: Int) throws -> Data {
        var bytes = Data(count: count)
        let status = bytes.withUnsafeMutableBytes { buf -> OSStatus in
            guard let ptr = buf.baseAddress else { return errSecAllocate }
            return SecRandomCopyBytes(kSecRandomDefault, count, ptr)
        }
        guard status == errSecSuccess else {
            throw KeelCryptoError.randomGenerationFailed(status)
        }
        return bytes
    }

    static func constantTimeEqual(_ lhs: Data, _ rhs: Data) -> Bool {
        guard lhs.count == rhs.count else { return false }
        var diff: UInt8 = 0
        for (a, b) in zip(lhs, rhs) {
            diff |= (a ^ b)
        }
        return diff == 0
    }

    static func isAllZero(_ data: Data) -> Bool {
        var acc: UInt8 = 0
        for byte in data {
            acc |= byte
        }
        return acc == 0
    }

    static func bigEndianBytes(_ value: Int64) -> Data {
        var be = value.bigEndian
        return withUnsafeBytes(of: &be) { Data($0) }
    }

    static func bigEndianBytes(_ value: UInt32) -> Data {
        var be = value.bigEndian
        return withUnsafeBytes(of: &be) { Data($0) }
    }

    static func bigEndianBytes(_ value: UInt16) -> Data {
        var be = value.bigEndian
        return withUnsafeBytes(of: &be) { Data($0) }
    }

    /// Safely normalizes a device name to 1...64 UTF-8 bytes without control characters or splitting multibyte characters.
    static func normalizeDeviceName(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "iPhone" }
        var out = ""
        var byteCount = 0
        for ch in trimmed {
            if ch.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) {
                continue
            }
            let chLen = ch.utf8.count
            if byteCount + chLen > 64 {
                break
            }
            out.append(ch)
            byteCount += chLen
        }
        let finalTrimmed = out.trimmingCharacters(in: .whitespacesAndNewlines)
        return finalTrimmed.isEmpty ? "iPhone" : finalTrimmed
    }
}

// MARK: - Pairing Ticket v2 (`keel://mobile-pair?v=2&t=<base64url_no_pad>`)

struct MobilePairTicketV2: Codable, Equatable, Sendable {
    let v: Int
    let meshId: String
    let meshName: String
    let gatewayUrl: String
    let superNodeId: String
    let superNodeX25519Pub: String
    let workstationNodeId: String
    let workstationName: String
    let workstationX25519Pub: String
    let token: String
    let scopes: [String]
    let expiresAt: Int64

    func isExpired(nowSeconds: Int64 = Int64(Date().timeIntervalSince1970)) -> Bool {
        expiresAt <= nowSeconds
    }

    func computeSasCode() throws -> String {
        try KeelCryptoBox.computeSasCode(
            meshIdHex: meshId,
            workstationNodeIdHex: workstationNodeId,
            tokenHex: token
        )
    }

    static func parse(uri: String) throws -> MobilePairTicketV2 {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: trimmed),
              components.scheme?.lowercased() == "keel",
              components.host?.lowercased() == "mobile-pair"
        else {
            throw KeelCryptoError.invalidTicket("URI 必须以 keel://mobile-pair 开头")
        }

        let items = components.queryItems ?? []
        guard let vStr = items.first(where: { $0.name == "v" })?.value,
              let vNum = Int(vStr)
        else {
            throw KeelCryptoError.invalidTicket("缺少版本号参数 v")
        }
        guard vNum == 2 else {
            throw KeelCryptoError.unsupportedVersion(vNum)
        }
        guard let tokenParam = items.first(where: { $0.name == "t" })?.value, !tokenParam.isEmpty else {
            throw KeelCryptoError.invalidTicket("缺少票据参数 t")
        }
        guard tokenParam.utf8.count <= 16 * 1024 else {
            throw KeelCryptoError.invalidTicket("票据参数超出允许长度上限（16 KiB）")
        }

        let payloadData = try KeelCryptoCodec.base64UrlNoPadDecode(tokenParam, field: "ticket.t")
        let ticket: MobilePairTicketV2
        do {
            ticket = try JSONDecoder().decode(MobilePairTicketV2.self, from: payloadData)
        } catch {
            throw KeelCryptoError.invalidTicket("票据 JSON 结构解析失败")
        }

        guard ticket.v == 2 else {
            throw KeelCryptoError.unsupportedVersion(ticket.v)
        }

        // Validate all 32-byte hex fields strictly
        _ = try KeelCryptoCodec.hexDecode(ticket.meshId, expectedByteCount: 32, field: "meshId")
        _ = try KeelCryptoCodec.hexDecode(ticket.superNodeId, expectedByteCount: 32, field: "superNodeId")
        _ = try KeelCryptoCodec.hexDecode(ticket.superNodeX25519Pub, expectedByteCount: 32, field: "superNodeX25519Pub")
        _ = try KeelCryptoCodec.hexDecode(ticket.workstationNodeId, expectedByteCount: 32, field: "workstationNodeId")
        _ = try KeelCryptoCodec.hexDecode(ticket.workstationX25519Pub, expectedByteCount: 32, field: "workstationX25519Pub")
        _ = try KeelCryptoCodec.hexDecode(ticket.token, expectedByteCount: 32, field: "token")

        guard let gwUrl = URL(string: ticket.gatewayUrl),
              let scheme = gwUrl.scheme?.lowercased(),
              (scheme == "https" || scheme == "http"),
              let host = gwUrl.host, !host.isEmpty
        else {
            throw KeelCryptoError.invalidTicket("gatewayUrl 不是有效的 HTTP(S) 地址")
        }

        return ticket
    }
}

// MARK: - E2EE Envelope & Signed HTTP Headers

enum MobileE2eeDirection: String, Sendable {
    case c2s = "c2s"
    case s2c = "s2c"
}

struct MobileE2eeEnvelope: Codable, Equatable, Sendable {
    let v: Int
    let senderNodeId: String
    let recipientNodeId: String
    let tsMs: Int64
    let nonce: String
    let ciphertextB64: String
}

struct SignedHttpRequestHeaders: Equatable, Sendable {
    let certB64: String
    let targetHex: String
    let tsMs: Int64
    let nonce: Data
    let nonceHex: String
    let hashAlgorithm: String
    let sigB64: String

    var headerDictionary: [String: String] {
        [
            "x-keel-mesh-cert": certB64,
            "x-keel-mesh-target": targetHex,
            "x-keel-mesh-ts": String(tsMs),
            "x-keel-mesh-nonce": nonceHex,
            "x-keel-mesh-hash": hashAlgorithm,
            "x-keel-mesh-sig": sigB64,
        ]
    }
}

// MARK: - KeelCryptoBox (100% Native CryptoKit, Byte-for-Byte Aligned with Rust Spec v2)

enum KeelCryptoBox {
    static let sasDomain = Data("keel-mobile-sas-v2\0".utf8)
    static let pairCsrDomain = Data("keel-mobile-pair-csr-v2\0".utf8)
    static let httpReqSha256Domain = Data("keel-mesh-http-req-sha256-v1".utf8)
    static let httpRespSha256Domain = Data("keel-mesh-http-resp-sha256-v1".utf8)
    static let e2eeInfoPrefix = Data("keel-mobile-e2ee-v2:".utf8)
    static let defaultMaxEnvelopeSkewMs: Int64 = 120_000

    // MARK: 1. Deterministic 6-Digit SAS Code (Spec 2.2.1)

    static func computeSasCode(
        meshIdHex: String,
        workstationNodeIdHex: String,
        tokenHex: String
    ) throws -> String {
        let meshId = try KeelCryptoCodec.hexDecode(meshIdHex, expectedByteCount: 32, field: "meshId")
        let workstationId = try KeelCryptoCodec.hexDecode(workstationNodeIdHex, expectedByteCount: 32, field: "workstationNodeId")
        let tokenBytes = try KeelCryptoCodec.hexDecode(tokenHex, expectedByteCount: 32, field: "token")
        let tokenHash = Data(SHA256.hash(data: tokenBytes))

        var hasher = SHA256()
        hasher.update(data: sasDomain)
        hasher.update(data: meshId)
        hasher.update(data: workstationId)
        hasher.update(data: tokenHash)
        let digest = Array(hasher.finalize())

        let value = (UInt32(digest[0]) << 24)
            | (UInt32(digest[1]) << 16)
            | (UInt32(digest[2]) << 8)
            | UInt32(digest[3])
        return String(format: "%06u", value % 1_000_000)
    }

    /// Prevents key-substitution MITM during `POST /api/mobile/v1/pair` by pinning
    /// all cryptographic identities and SAS code strictly to the out-of-band scanned ticket.
    static func validatePairResponse(
        ticket: MobilePairTicketV2,
        expectedMobileNodeIdHex: String,
        responseMeshId: String,
        responseMobileNodeId: String,
        responseCertBundleB64: String,
        responseSasCode: String,
        responseSuperNodeId: String,
        responseSuperNodeX25519Pub: String,
        responseWorkstationNodeId: String,
        responseWorkstationX25519Pub: String
    ) throws {
        guard !responseCertBundleB64.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw KeelCryptoError.pairResponseMismatch("缺少 certBundleB64 授权证书")
        }
        guard responseMeshId.lowercased() == ticket.meshId.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("meshId 与配对票据不一致")
        }
        guard responseMobileNodeId.lowercased() == expectedMobileNodeIdHex.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("mobileNodeId 与本机身份公钥不一致")
        }
        guard responseSuperNodeId.lowercased() == ticket.superNodeId.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("superNodeId 被篡改或与票据不一致")
        }
        guard responseSuperNodeX25519Pub.lowercased() == ticket.superNodeX25519Pub.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("superNodeX25519Pub 被篡改或与票据不一致")
        }
        guard responseWorkstationNodeId.lowercased() == ticket.workstationNodeId.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("workstationNodeId 被篡改或与票据不一致")
        }
        guard responseWorkstationX25519Pub.lowercased() == ticket.workstationX25519Pub.lowercased() else {
            throw KeelCryptoError.pairResponseMismatch("workstationX25519Pub 被篡改或与票据不一致")
        }
        let expectedSas = try ticket.computeSasCode()
        guard responseSasCode.trimmingCharacters(in: .whitespacesAndNewlines) == expectedSas else {
            throw KeelCryptoError.pairResponseMismatch("SAS 核对码不一致")
        }
    }

    // MARK: 2. Pair CSR Proof-of-Possession Signature (Spec 2.2.3)

    static func buildPairCsrPayload(
        meshIdHex: String,
        targetNodeIdHex: String,
        tokenHex: String,
        mobileX25519PubHex: String,
        tsMs: Int64,
        deviceName: String
    ) throws -> Data {
        let nameBytes = Data(deviceName.utf8)
        guard !nameBytes.isEmpty, nameBytes.count <= 64 else {
            throw KeelCryptoError.invalidDeviceName
        }

        let meshId = try KeelCryptoCodec.hexDecode(meshIdHex, expectedByteCount: 32, field: "meshId")
        let targetNodeId = try KeelCryptoCodec.hexDecode(targetNodeIdHex, expectedByteCount: 32, field: "targetNodeId")
        let tokenBytes = try KeelCryptoCodec.hexDecode(tokenHex, expectedByteCount: 32, field: "token")
        let tokenSha256 = Data(SHA256.hash(data: tokenBytes))
        let x25519Pub = try KeelCryptoCodec.hexDecode(mobileX25519PubHex, expectedByteCount: 32, field: "mobileX25519Pub")

        var payload = Data(capacity: 24 + 32 + 32 + 32 + 32 + 8 + nameBytes.count)
        payload.append(pairCsrDomain)
        payload.append(meshId)
        payload.append(targetNodeId)
        payload.append(tokenSha256)
        payload.append(x25519Pub)
        payload.append(KeelCryptoCodec.bigEndianBytes(tsMs))
        payload.append(nameBytes)
        return payload
    }

    static func signPairCsr(
        signingKey: Curve25519.Signing.PrivateKey,
        meshIdHex: String,
        targetNodeIdHex: String,
        tokenHex: String,
        mobileX25519PubHex: String,
        tsMs: Int64,
        deviceName: String
    ) throws -> String {
        let payload = try buildPairCsrPayload(
            meshIdHex: meshIdHex,
            targetNodeIdHex: targetNodeIdHex,
            tokenHex: tokenHex,
            mobileX25519PubHex: mobileX25519PubHex,
            tsMs: tsMs,
            deviceName: deviceName
        )
        let signature = try signingKey.signature(for: payload)
        return KeelCryptoCodec.base64UrlNoPadEncode(signature)
    }

    static func verifyPairCsr(
        publicKeyHex: String,
        signatureB64: String,
        meshIdHex: String,
        targetNodeIdHex: String,
        tokenHex: String,
        mobileX25519PubHex: String,
        tsMs: Int64,
        deviceName: String
    ) throws -> Bool {
        let pubRaw = try KeelCryptoCodec.hexDecode(publicKeyHex, expectedByteCount: 32, field: "mobileNodeId")
        let pubKey = try Curve25519.Signing.PublicKey(rawRepresentation: pubRaw)
        let sigData = try KeelCryptoCodec.base64UrlNoPadDecode(signatureB64, field: "csrSig")
        guard sigData.count == 64 else { return false }
        let payload = try buildPairCsrPayload(
            meshIdHex: meshIdHex,
            targetNodeIdHex: targetNodeIdHex,
            tokenHex: tokenHex,
            mobileX25519PubHex: mobileX25519PubHex,
            tsMs: tsMs,
            deviceName: deviceName
        )
        return pubKey.isValidSignature(sigData, for: payload)
    }

    // MARK: 3. Outer HTTP/WS Ed25519-SHA256 Request & Response Signatures (Spec 2.3)

    static func computeHttpRequestDigest(
        meshIdHex: String,
        superNodeIdHex: String,
        tsMs: Int64,
        nonce: Data,
        method: String,
        pathAndQuery: String,
        body: Data
    ) throws -> Data {
        guard nonce.count == 16 else {
            throw KeelCryptoError.invalidKeyLength(expected: 16, actual: nonce.count)
        }
        let meshId = try KeelCryptoCodec.hexDecode(meshIdHex, expectedByteCount: 32, field: "meshId")
        let superNodeId = try KeelCryptoCodec.hexDecode(superNodeIdHex, expectedByteCount: 32, field: "superNodeId")
        let bodySha256 = Data(SHA256.hash(data: body))
        let methodUpper = method.uppercased()

        var hasher = SHA256()
        hasher.update(data: httpReqSha256Domain)
        hasher.update(data: meshId)
        hasher.update(data: superNodeId)
        hasher.update(data: KeelCryptoCodec.bigEndianBytes(tsMs))
        hasher.update(data: nonce)
        hasher.update(data: Data(methodUpper.utf8))
        hasher.update(data: Data([0x0A]))
        hasher.update(data: Data(pathAndQuery.utf8))
        hasher.update(data: Data([0x0A]))
        hasher.update(data: bodySha256)
        return Data(hasher.finalize())
    }

    static func signHttpRequest(
        signingKey: Curve25519.Signing.PrivateKey,
        certBundleB64: String,
        meshIdHex: String,
        superNodeIdHex: String,
        method: String,
        pathAndQuery: String,
        body: Data,
        tsMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        nonce: Data? = nil
    ) throws -> SignedHttpRequestHeaders {
        let effectiveNonce = try nonce ?? KeelCryptoCodec.randomBytes(count: 16)
        let normalizedTarget = superNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let digest = try computeHttpRequestDigest(
            meshIdHex: meshIdHex,
            superNodeIdHex: normalizedTarget,
            tsMs: tsMs,
            nonce: effectiveNonce,
            method: method,
            pathAndQuery: pathAndQuery,
            body: body
        )
        let sig = try signingKey.signature(for: digest)
        return SignedHttpRequestHeaders(
            certB64: certBundleB64,
            targetHex: normalizedTarget,
            tsMs: tsMs,
            nonce: effectiveNonce,
            nonceHex: KeelCryptoCodec.hexEncode(effectiveNonce),
            hashAlgorithm: "sha256",
            sigB64: KeelCryptoCodec.base64UrlNoPadEncode(sig)
        )
    }

    static func computeHttpResponseDigest(
        meshIdHex: String,
        superNodeIdHex: String,
        nonce: Data,
        httpStatus: UInt16
    ) throws -> Data {
        guard nonce.count == 16 else {
            throw KeelCryptoError.invalidKeyLength(expected: 16, actual: nonce.count)
        }
        let meshId = try KeelCryptoCodec.hexDecode(meshIdHex, expectedByteCount: 32, field: "meshId")
        let superNodeId = try KeelCryptoCodec.hexDecode(superNodeIdHex, expectedByteCount: 32, field: "superNodeId")

        var hasher = SHA256()
        hasher.update(data: httpRespSha256Domain)
        hasher.update(data: meshId)
        hasher.update(data: superNodeId)
        hasher.update(data: nonce)
        hasher.update(data: KeelCryptoCodec.bigEndianBytes(httpStatus))
        return Data(hasher.finalize())
    }

    static func verifyHttpResponse(
        superNodeIdHex: String,
        serverNodeHeader: String,
        serverSigB64: String,
        meshIdHex: String,
        nonce: Data,
        httpStatus: UInt16
    ) throws {
        let expected = superNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let actual = serverNodeHeader.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard expected == actual else {
            throw KeelCryptoError.serverNodeMismatch(expected: expected, actual: actual)
        }

        let pubRaw = try KeelCryptoCodec.hexDecode(expected, expectedByteCount: 32, field: "superNodeId")
        let pubKey = try Curve25519.Signing.PublicKey(rawRepresentation: pubRaw)
        let sigRaw = try KeelCryptoCodec.base64UrlNoPadDecode(serverSigB64, field: "x-keel-server-sig")
        guard sigRaw.count == 64 else {
            throw KeelCryptoError.invalidSignature
        }

        let digest = try computeHttpResponseDigest(
            meshIdHex: meshIdHex,
            superNodeIdHex: expected,
            nonce: nonce,
            httpStatus: httpStatus
        )
        guard pubKey.isValidSignature(sigRaw, for: digest) else {
            throw KeelCryptoError.invalidSignature
        }
    }

    // MARK: 4. Inner E2EE: X25519 + X9.63-SHA256 + ChaCha20-Poly1305 (Spec 2.4)

    static func buildE2eeSharedInfo(
        direction: MobileE2eeDirection,
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String
    ) throws -> Data {
        let meshId = try KeelCryptoCodec.hexDecode(meshIdHex, expectedByteCount: 32, field: "meshId")
        let senderId = try KeelCryptoCodec.hexDecode(senderNodeIdHex, expectedByteCount: 32, field: "senderNodeId")
        let recipientId = try KeelCryptoCodec.hexDecode(recipientNodeIdHex, expectedByteCount: 32, field: "recipientNodeId")

        var info = Data(capacity: 120)
        info.append(e2eeInfoPrefix)                        // 20 bytes
        info.append(Data(direction.rawValue.utf8))         // 3 bytes
        info.append(0x3A)                                  // ":" (1 byte)
        info.append(meshId)                                // 32 bytes
        info.append(senderId)                              // 32 bytes
        info.append(recipientId)                           // 32 bytes
        return info
    }

    static func deriveE2eeSymmetricKey(
        privateKey: Curve25519.KeyAgreement.PrivateKey,
        peerPublicKeyHex: String,
        direction: MobileE2eeDirection,
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String
    ) throws -> SymmetricKey {
        let peerPubRaw = try KeelCryptoCodec.hexDecode(peerPublicKeyHex, expectedByteCount: 32, field: "peerX25519Pub")
        let peerPub = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: peerPubRaw)
        let sharedSecret = try privateKey.sharedSecretFromKeyAgreement(with: peerPub)

        // Explicitly reject low-order all-zero shared secret
        let rawShared = sharedSecret.withUnsafeBytes { Data($0) }
        guard rawShared.count == 32, !KeelCryptoCodec.isAllZero(rawShared) else {
            throw KeelCryptoError.lowOrderSharedSecret
        }

        let sharedInfo = try buildE2eeSharedInfo(
            direction: direction,
            meshIdHex: meshIdHex,
            senderNodeIdHex: senderNodeIdHex,
            recipientNodeIdHex: recipientNodeIdHex
        )
        return sharedSecret.x963DerivedSymmetricKey(
            using: SHA256.self,
            sharedInfo: sharedInfo,
            outputByteCount: 32
        )
    }

    static func buildE2eeAad(
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String,
        tsMs: Int64
    ) -> Data {
        let m = meshIdHex.lowercased()
        let s = senderNodeIdHex.lowercased()
        let r = recipientNodeIdHex.lowercased()
        return Data("v2:\(m):\(s):\(r):\(tsMs)".utf8)
    }

    static func sealEnvelope(
        plaintext: Data,
        privateKey: Curve25519.KeyAgreement.PrivateKey,
        peerPublicKeyHex: String,
        direction: MobileE2eeDirection,
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String,
        tsMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        nonce: Data? = nil
    ) throws -> MobileE2eeEnvelope {
        let senderNorm = senderNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let recipientNorm = recipientNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let meshNorm = meshIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        let key = try deriveE2eeSymmetricKey(
            privateKey: privateKey,
            peerPublicKeyHex: peerPublicKeyHex,
            direction: direction,
            meshIdHex: meshNorm,
            senderNodeIdHex: senderNorm,
            recipientNodeIdHex: recipientNorm
        )
        return try sealEnvelope(
            plaintext: plaintext,
            usingKey: key,
            meshIdHex: meshNorm,
            senderNodeIdHex: senderNorm,
            recipientNodeIdHex: recipientNorm,
            tsMs: tsMs,
            nonce: nonce
        )
    }

    /// Seals an E2EE envelope with a pre-derived 32-byte symmetric key (zero redundant X25519 on hot paths).
    static func sealEnvelope(
        plaintext: Data,
        usingKey key: SymmetricKey,
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String,
        tsMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        nonce: Data? = nil
    ) throws -> MobileE2eeEnvelope {
        let senderNorm = senderNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let recipientNorm = recipientNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let meshNorm = meshIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        let nonceData = try nonce ?? KeelCryptoCodec.randomBytes(count: 12)
        guard nonceData.count == 12 else {
            throw KeelCryptoError.invalidKeyLength(expected: 12, actual: nonceData.count)
        }
        let chachaNonce = try ChaChaPoly.Nonce(data: nonceData)
        let aad = buildE2eeAad(
            meshIdHex: meshNorm,
            senderNodeIdHex: senderNorm,
            recipientNodeIdHex: recipientNorm,
            tsMs: tsMs
        )

        let sealedBox = try ChaChaPoly.seal(plaintext, using: key, nonce: chachaNonce, authenticating: aad)
        // CRITICAL (Spec 2.4): NEVER use `sealedBox.combined` (which prepends the 12B nonce).
        // Rust ChaCha20-Poly1305 expects strictly `ciphertext || 16-byte tag`.
        var cipherAndTag = Data(capacity: sealedBox.ciphertext.count + sealedBox.tag.count)
        cipherAndTag.append(sealedBox.ciphertext)
        cipherAndTag.append(sealedBox.tag)

        return MobileE2eeEnvelope(
            v: 2,
            senderNodeId: senderNorm,
            recipientNodeId: recipientNorm,
            tsMs: tsMs,
            nonce: KeelCryptoCodec.hexEncode(nonceData),
            ciphertextB64: KeelCryptoCodec.base64UrlNoPadEncode(cipherAndTag)
        )
    }

    static func openEnvelope(
        _ envelope: MobileE2eeEnvelope,
        privateKey: Curve25519.KeyAgreement.PrivateKey,
        peerPublicKeyHex: String,
        expectedDirection: MobileE2eeDirection,
        meshIdHex: String,
        expectedRecipientNodeIdHex: String,
        expectedSenderNodeIdHex: String? = nil,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        maxSkewMs: Int64 = defaultMaxEnvelopeSkewMs
    ) throws -> Data {
        let expectedRecipient = expectedRecipientNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let actualRecipient = envelope.recipientNodeId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard expectedRecipient == actualRecipient else {
            throw KeelCryptoError.recipientMismatch(expected: expectedRecipient, actual: actualRecipient)
        }
        let senderNorm = envelope.senderNodeId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let expectedSender = expectedSenderNodeIdHex?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            guard senderNorm == expectedSender else {
                throw KeelCryptoError.senderMismatch(expected: expectedSender, actual: senderNorm)
            }
        }
        let meshNorm = meshIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let key = try deriveE2eeSymmetricKey(
            privateKey: privateKey,
            peerPublicKeyHex: peerPublicKeyHex,
            direction: expectedDirection,
            meshIdHex: meshNorm,
            senderNodeIdHex: senderNorm,
            recipientNodeIdHex: actualRecipient
        )
        return try openEnvelope(
            envelope,
            usingKey: key,
            meshIdHex: meshNorm,
            expectedRecipientNodeIdHex: expectedRecipient,
            expectedSenderNodeIdHex: expectedSenderNodeIdHex,
            nowMs: nowMs,
            maxSkewMs: maxSkewMs
        )
    }

    /// Opens an E2EE envelope with a pre-derived 32-byte symmetric key (zero redundant X25519 on 30-60Hz WS streams).
    static func openEnvelope(
        _ envelope: MobileE2eeEnvelope,
        usingKey key: SymmetricKey,
        meshIdHex: String,
        expectedRecipientNodeIdHex: String,
        expectedSenderNodeIdHex: String? = nil,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000),
        maxSkewMs: Int64 = defaultMaxEnvelopeSkewMs
    ) throws -> Data {
        guard envelope.v == 2 else {
            throw KeelCryptoError.unsupportedVersion(envelope.v)
        }

        let expectedRecipient = expectedRecipientNodeIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let actualRecipient = envelope.recipientNodeId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard expectedRecipient == actualRecipient else {
            throw KeelCryptoError.recipientMismatch(expected: expectedRecipient, actual: actualRecipient)
        }

        let senderNorm = envelope.senderNodeId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let expectedSender = expectedSenderNodeIdHex?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            guard senderNorm == expectedSender else {
                throw KeelCryptoError.senderMismatch(expected: expectedSender, actual: senderNorm)
            }
        }

        // Overflow-safe unsigned difference so hostile extreme tsMs (e.g. Int64.min) cannot trap.
        let skewUnsigned: UInt64 = nowMs >= envelope.tsMs
            ? UInt64(bitPattern: nowMs &- envelope.tsMs)
            : UInt64(bitPattern: envelope.tsMs &- nowMs)
        let allowedSkew = maxSkewMs > 0 ? UInt64(maxSkewMs) : 0
        guard skewUnsigned <= allowedSkew else {
            let clampedSkew = Int64(min(skewUnsigned, UInt64(Int64.max)))
            throw KeelCryptoError.timestampSkewExceeded(skewMs: clampedSkew)
        }

        let meshNorm = meshIdHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let nonceData = try KeelCryptoCodec.hexDecode(envelope.nonce, expectedByteCount: 12, field: "envelope.nonce")
        let rawCipherAndTag = try KeelCryptoCodec.base64UrlNoPadDecode(envelope.ciphertextB64, field: "envelope.ciphertextB64")
        guard rawCipherAndTag.count >= 16 else {
            throw KeelCryptoError.malformedCiphertext
        }

        let chachaNonce = try ChaChaPoly.Nonce(data: nonceData)
        let ciphertext = rawCipherAndTag.dropLast(16)
        let tag = rawCipherAndTag.suffix(16)
        let sealedBox = try ChaChaPoly.SealedBox(nonce: chachaNonce, ciphertext: ciphertext, tag: tag)
        let aad = buildE2eeAad(
            meshIdHex: meshNorm,
            senderNodeIdHex: senderNorm,
            recipientNodeIdHex: actualRecipient,
            tsMs: envelope.tsMs
        )

        do {
            return try ChaChaPoly.open(sealedBox, using: key, authenticating: aad)
        } catch {
            throw KeelCryptoError.decryptionFailed
        }
    }
}
