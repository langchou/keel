import CryptoKit
import Foundation
import Network

// MARK: - Gateway Errors

enum KeelGatewayError: LocalizedError, Equatable, Sendable {
    case invalidGatewayUrl(String)
    case httpError(status: Int, code: String?, message: String)
    case workstationOffline(lastSeenMs: Int64?)
    case firewallLocalOnly(String)
    case rpcError(code: String, message: String)
    case invalidResponseFormat(String)
    case cryptoFailure(String)
    case transportError(String)

    var errorDescription: String? {
        switch self {
        case .invalidGatewayUrl(let raw):
            return "网关地址无效：\(raw)"
        case .workstationOffline:
            return "主力桌面工作站当前离线（休眠或桥接断开），云端常驻 Bot 仍可直连"
        case .firewallLocalOnly(let msg):
            return msg.isEmpty ? "目标仓库受防火墙严格隔离，仅限在宿主机查看与操作" : msg
        case .httpError(let status, let code, let message):
            if let code, !code.isEmpty {
                return "\(message) [\(code)]"
            }
            return "网关请求失败（HTTP \(status)）：\(message)"
        case .rpcError(let code, let message):
            return "\(message) [\(code)]"
        case .invalidResponseFormat(let detail):
            return "响应结构解析失败：\(detail)"
        case .cryptoFailure(let detail):
            return "安全校验失败：\(detail)"
        case .transportError(let detail):
            return "网络连接异常：\(detail)"
        }
    }
}

// MARK: - WebSocket Stream Events

enum MobileWsStreamSignal: Sendable {
    case connected(routeNodeId: String, workstationOnline: Bool)
    case workstationStatus(routeNodeId: String, online: Bool, lastSeenMs: Int64?)
    case event(routeNodeId: String, seq: UInt64, timestamp: String, event: String, payload: AnyCodableValue?)
    case replayGap(routeNodeId: String, oldestAvailableSeq: UInt64, latestSeq: UInt64)
    case disconnected(routeNodeId: String, reason: String)
}

// MARK: - Shared URL Signing Path Extractor (Supports Reverse-Proxy Subpaths)

private func extractSigningPathAndQuery(from url: URL) -> String {
    guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
        return url.path.isEmpty ? "/" : url.path
    }
    let path = components.percentEncodedPath.isEmpty ? "/" : components.percentEncodedPath
    if let query = components.percentEncodedQuery, !query.isEmpty {
        return "\(path)?\(query)"
    }
    return path
}

// MARK: - Pure URLSession + CryptoKit Mobile Gateway Client (Spec 2.2 - 3.3)

actor KeelGatewayClient {
    private let session: URLSession
    private let encoder: JSONEncoder
    private let decoder: JSONDecoder
    private var e2eeKeyCache: [String: SymmetricKey] = [:]
    private var e2eeKeyOrder: [String] = []
    private let maxCachedKeys = 32

    init() {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 25
        config.timeoutIntervalForResource = 60
        config.waitsForConnectivity = false
        config.httpAdditionalHeaders = [
            "Accept": "application/json",
            "User-Agent": "KeelMobile/0.4.29 (iOS)",
        ]
        self.session = URLSession(configuration: config)
        self.encoder = JSONEncoder()
        self.decoder = JSONDecoder()
    }

    private func cachedE2eeKey(
        privateKey: Curve25519.KeyAgreement.PrivateKey,
        peerPublicKeyHex: String,
        direction: MobileE2eeDirection,
        meshIdHex: String,
        senderNodeIdHex: String,
        recipientNodeIdHex: String
    ) throws -> SymmetricKey {
        let cacheKey = "\(direction.rawValue):\(meshIdHex.lowercased()):\(senderNodeIdHex.lowercased()):\(recipientNodeIdHex.lowercased()):\(peerPublicKeyHex.lowercased())"
        if let hit = e2eeKeyCache[cacheKey] {
            return hit
        }
        let derived = try KeelCryptoBox.deriveE2eeSymmetricKey(
            privateKey: privateKey,
            peerPublicKeyHex: peerPublicKeyHex,
            direction: direction,
            meshIdHex: meshIdHex,
            senderNodeIdHex: senderNodeIdHex,
            recipientNodeIdHex: recipientNodeIdHex
        )
        if e2eeKeyCache.count >= maxCachedKeys, let oldest = e2eeKeyOrder.first {
            e2eeKeyOrder.removeFirst()
            e2eeKeyCache.removeValue(forKey: oldest)
        }
        e2eeKeyCache[cacheKey] = derived
        e2eeKeyOrder.append(cacheKey)
        return derived
    }

    // MARK: 1. One-Time Pairing (`POST /api/mobile/v1/pair`) with Strict Ticket Pinning (Anti-MITM)

    func pair(
        ticket: MobilePairTicketV2,
        gatewayUrlOverride: String? = nil,
        identity: KeelDeviceIdentity,
        deviceName: String
    ) async throws -> (profile: PairedMeshProfile, rttMs: Int) {
        let effectiveGateway = normalizeGatewayBase(gatewayUrlOverride ?? ticket.gatewayUrl)
        guard let url = buildUrl(base: effectiveGateway, pathAndQuery: "/api/mobile/v1/pair") else {
            throw KeelGatewayError.invalidGatewayUrl(effectiveGateway)
        }

        let safeDeviceName = KeelCryptoCodec.normalizeDeviceName(deviceName)
        let tsMs = Int64(Date().timeIntervalSince1970 * 1000)
        let csrSig: String
        do {
            csrSig = try KeelCryptoBox.signPairCsr(
                signingKey: identity.signingKey,
                meshIdHex: ticket.meshId,
                targetNodeIdHex: ticket.workstationNodeId,
                tokenHex: ticket.token,
                mobileX25519PubHex: identity.mobileX25519Pub,
                tsMs: tsMs,
                deviceName: safeDeviceName
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        let payload = MobilePairRequestPayload(
            v: 2,
            meshId: ticket.meshId.lowercased(),
            targetNodeId: ticket.workstationNodeId.lowercased(),
            token: ticket.token.lowercased(),
            mobileNodeId: identity.mobileNodeId,
            mobileX25519Pub: identity.mobileX25519Pub,
            deviceName: safeDeviceName,
            platform: "ios",
            requestedScopes: ticket.scopes.isEmpty ? ["read", "interact", "approve"] : ticket.scopes,
            tsMs: tsMs,
            csrSig: csrSig
        )

        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        req.httpBody = try encoder.encode(payload)

        let started = Date()
        let (data, response) = try await performDataTask(req)
        let rttMs = max(1, Int(Date().timeIntervalSince(started) * 1000))

        guard let http = response as? HTTPURLResponse else {
            throw KeelGatewayError.invalidResponseFormat("非 HTTP 响应")
        }
        guard (200..<300).contains(http.statusCode) else {
            throw parseHttpError(status: http.statusCode, data: data)
        }

        let resp: MobilePairResponsePayload
        do {
            resp = try decoder.decode(MobilePairResponsePayload.self, from: data)
        } catch {
            throw KeelGatewayError.invalidResponseFormat("配对响应体缺失必要字段")
        }
        guard resp.ok else {
            throw KeelGatewayError.invalidResponseFormat("配对响应 ok=false")
        }

        // CRITICAL: Pin all returned public keys, identities, and SAS code strictly against the scanned ticket
        do {
            try KeelCryptoBox.validatePairResponse(
                ticket: ticket,
                expectedMobileNodeIdHex: identity.mobileNodeId,
                responseMeshId: resp.meshId,
                responseMobileNodeId: resp.mobileNodeId,
                responseCertBundleB64: resp.certBundleB64,
                responseSasCode: resp.sasCode,
                responseSuperNodeId: resp.superNodeId,
                responseSuperNodeX25519Pub: resp.superNodeX25519Pub,
                responseWorkstationNodeId: resp.workstationNodeId,
                responseWorkstationX25519Pub: resp.workstationX25519Pub
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        let profile = PairedMeshProfile(
            meshId: ticket.meshId.lowercased(),
            meshName: resp.meshName.isEmpty ? ticket.meshName : resp.meshName,
            gatewayUrl: effectiveGateway,
            mobileNodeId: identity.mobileNodeId,
            certBundleB64: resp.certBundleB64,
            grantedScopes: resp.grantedScopes,
            expiresAt: resp.expiresAt,
            sasCode: resp.sasCode,
            superNodeId: ticket.superNodeId.lowercased(),
            superNodeName: resp.superNodeName,
            superNodeX25519Pub: ticket.superNodeX25519Pub.lowercased(),
            workstationNodeId: ticket.workstationNodeId.lowercased(),
            workstationName: resp.workstationName.isEmpty ? ticket.workstationName : resp.workstationName,
            workstationX25519Pub: ticket.workstationX25519Pub.lowercased(),
            pairedAtIso: KeelTimeFormat.isoNow()
        )
        return (profile, rttMs)
    }

    // MARK: 2. Edge Mesh Status (`GET /api/mobile/v1/mesh-status`)

    func fetchMeshStatus(
        profile: PairedMeshProfile,
        identity: KeelDeviceIdentity
    ) async throws -> (status: MobileMeshStatusResponse, rttMs: Int) {
        guard let url = buildUrl(base: profile.gatewayUrl, pathAndQuery: "/api/mobile/v1/mesh-status") else {
            throw KeelGatewayError.invalidGatewayUrl(profile.gatewayUrl)
        }
        let signingPath = extractSigningPathAndQuery(from: url)

        let signed: SignedHttpRequestHeaders
        do {
            signed = try KeelCryptoBox.signHttpRequest(
                signingKey: identity.signingKey,
                certBundleB64: profile.certBundleB64,
                meshIdHex: profile.meshId,
                superNodeIdHex: profile.superNodeId,
                method: "GET",
                pathAndQuery: signingPath,
                body: Data()
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        var req = URLRequest(url: url)
        req.httpMethod = "GET"
        for (k, v) in signed.headerDictionary {
            req.setValue(v, forHTTPHeaderField: k)
        }

        let started = Date()
        let (data, response) = try await performDataTask(req)
        let rttMs = max(1, Int(Date().timeIntervalSince(started) * 1000))

        guard let http = response as? HTTPURLResponse else {
            throw KeelGatewayError.invalidResponseFormat("非 HTTP 响应")
        }

        // Enforce server mutual auth on 2xx/503; on 4xx/5xx verify if present, otherwise surface real auth/revocation errors.
        try verifyServerHeadersAppropriately(http: http, profile: profile, nonce: signed.nonce)

        guard (200..<300).contains(http.statusCode) else {
            throw parseHttpError(status: http.statusCode, data: data)
        }

        do {
            let status = try decoder.decode(MobileMeshStatusResponse.self, from: data)
            return (status, rttMs)
        } catch {
            throw KeelGatewayError.invalidResponseFormat("mesh-status 解析失败")
        }
    }

    // MARK: 3. E2EE Encrypted RPC (`POST /api/mobile/v1/rpc`)

    func callRpc<Params: Encodable & Sendable, ResultType: Decodable & Sendable>(
        profile: PairedMeshProfile,
        identity: KeelDeviceIdentity,
        routeToSuperNode: Bool = false,
        method: String,
        params: Params,
        responseType: ResultType.Type
    ) async throws -> (result: ResultType, latestSeq: UInt64?, rttMs: Int) {
        let targetNodeId = routeToSuperNode ? profile.superNodeId : profile.workstationNodeId
        let targetX25519Pub = routeToSuperNode ? profile.superNodeX25519Pub : profile.workstationX25519Pub

        let reqId = UUID().uuidString.lowercased()
        let innerReq = MobileRpcInnerRequest(id: reqId, method: method, params: params)
        let innerPlaintext = try encoder.encode(innerReq)

        let envelope: MobileE2eeEnvelope
        do {
            let c2sKey = try cachedE2eeKey(
                privateKey: identity.agreementKey,
                peerPublicKeyHex: targetX25519Pub,
                direction: .c2s,
                meshIdHex: profile.meshId,
                senderNodeIdHex: identity.mobileNodeId,
                recipientNodeIdHex: targetNodeId
            )
            envelope = try KeelCryptoBox.sealEnvelope(
                plaintext: innerPlaintext,
                usingKey: c2sKey,
                meshIdHex: profile.meshId,
                senderNodeIdHex: identity.mobileNodeId,
                recipientNodeIdHex: targetNodeId
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        let httpReqPayload = MobileRpcHttpRequest(routeNodeId: targetNodeId, e2ee: envelope)
        let httpBody = try encoder.encode(httpReqPayload)

        guard let url = buildUrl(base: profile.gatewayUrl, pathAndQuery: "/api/mobile/v1/rpc") else {
            throw KeelGatewayError.invalidGatewayUrl(profile.gatewayUrl)
        }
        let signingPath = extractSigningPathAndQuery(from: url)

        let signed: SignedHttpRequestHeaders
        do {
            signed = try KeelCryptoBox.signHttpRequest(
                signingKey: identity.signingKey,
                certBundleB64: profile.certBundleB64,
                meshIdHex: profile.meshId,
                superNodeIdHex: profile.superNodeId,
                method: "POST",
                pathAndQuery: signingPath,
                body: httpBody
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        for (k, v) in signed.headerDictionary {
            req.setValue(v, forHTTPHeaderField: k)
        }
        req.httpBody = httpBody

        let started = Date()
        let (data, response) = try await performDataTask(req)
        let rttMs = max(1, Int(Date().timeIntervalSince(started) * 1000))

        guard let http = response as? HTTPURLResponse else {
            throw KeelGatewayError.invalidResponseFormat("非 HTTP 响应")
        }

        try verifyServerHeadersAppropriately(http: http, profile: profile, nonce: signed.nonce)

        guard (200..<300).contains(http.statusCode) else {
            throw parseHttpError(status: http.statusCode, data: data)
        }

        let responseEnvelope = try extractResponseEnvelope(from: data)

        let decryptedPlaintext: Data
        do {
            let s2cKey = try cachedE2eeKey(
                privateKey: identity.agreementKey,
                peerPublicKeyHex: targetX25519Pub,
                direction: .s2c,
                meshIdHex: profile.meshId,
                senderNodeIdHex: targetNodeId,
                recipientNodeIdHex: identity.mobileNodeId
            )
            decryptedPlaintext = try KeelCryptoBox.openEnvelope(
                responseEnvelope,
                usingKey: s2cKey,
                meshIdHex: profile.meshId,
                expectedRecipientNodeIdHex: identity.mobileNodeId,
                expectedSenderNodeIdHex: targetNodeId
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }

        let innerResp: MobileRpcInnerResponse<ResultType>
        do {
            innerResp = try decoder.decode(MobileRpcInnerResponse<ResultType>.self, from: decryptedPlaintext)
        } catch {
            throw KeelGatewayError.invalidResponseFormat("内层 RPC \(method) 响应解码失败")
        }

        guard let respId = innerResp.id, respId == reqId else {
            throw KeelGatewayError.invalidResponseFormat("内层 RPC 响应 ID 缺失或不匹配")
        }

        guard innerResp.ok else {
            let code = innerResp.error?.code ?? "INTERNAL_ERROR"
            let msg = innerResp.error?.message ?? "RPC 调用失败"
            if code == "FIREWALL_LOCAL_ONLY" {
                throw KeelGatewayError.firewallLocalOnly(msg)
            }
            if code == "WORKSTATION_OFFLINE" {
                throw KeelGatewayError.workstationOffline(lastSeenMs: nil)
            }
            throw KeelGatewayError.rpcError(code: code, message: msg)
        }

        guard let result = innerResp.result else {
            throw KeelGatewayError.invalidResponseFormat("RPC \(method) 返回空 result")
        }

        return (result, innerResp.latestSeq, rttMs)
    }

    /// Off-main-thread Base64 upload helper so main UI thread never encodes 2 MiB images synchronously.
    func uploadAttachmentRaw(
        profile: PairedMeshProfile,
        identity: KeelDeviceIdentity,
        routeToSuperNode: Bool,
        clientUploadId: String,
        name: String,
        mimeType: String,
        rawData: Data,
        imageIndex: UInt32
    ) async throws -> (result: UploadAttachmentResult, latestSeq: UInt64?, rttMs: Int) {
        let params = UploadAttachmentParams(
            clientUploadId: clientUploadId,
            name: name,
            mimeType: mimeType,
            base64Data: rawData.base64EncodedString(),
            imageIndex: imageIndex
        )
        return try await callRpc(
            profile: profile,
            identity: identity,
            routeToSuperNode: routeToSuperNode,
            method: "upload_attachment",
            params: params,
            responseType: UploadAttachmentResult.self
        )
    }

    func enqueuePromptWithRawImages(
        profile: PairedMeshProfile,
        identity: KeelDeviceIdentity,
        routeToSuperNode: Bool,
        threadId: String,
        clientOperationId: String,
        text: String,
        engine: String,
        agentHandle: String?,
        attachmentRefs: [AttachmentRefParam],
        rawInlineImages: [KeelImageDraftItem]
    ) async throws -> (result: EnqueueThreadPromptResult, latestSeq: UInt64?, rttMs: Int) {
        let inlineParams = rawInlineImages.map { item in
            InlineImageParam(
                name: item.name,
                mimeType: item.mimeType,
                base64Data: item.data.base64EncodedString(),
                imageIndex: item.imageIndex
            )
        }
        let params = EnqueueThreadPromptParams(
            threadId: threadId,
            clientOperationId: clientOperationId,
            text: text,
            engine: engine,
            agentHandle: agentHandle,
            modelOverride: nil,
            effortOverride: nil,
            attachmentRefs: attachmentRefs,
            inlineImages: inlineParams
        )
        return try await callRpc(
            profile: profile,
            identity: identity,
            routeToSuperNode: routeToSuperNode,
            method: "enqueue_thread_prompt",
            params: params,
            responseType: EnqueueThreadPromptResult.self
        )
    }

    // MARK: - Helpers

    private func performDataTask(_ request: URLRequest) async throws -> (Data, URLResponse) {
        do {
            return try await session.data(for: request)
        } catch {
            throw KeelGatewayError.transportError(error.localizedDescription)
        }
    }

    private func verifyServerHeadersAppropriately(
        http: HTTPURLResponse,
        profile: PairedMeshProfile,
        nonce: Data
    ) throws {
        let mustVerify = (200..<300).contains(http.statusCode) || http.statusCode == 503
        let serverNode = http.value(forHTTPHeaderField: "x-keel-server-node")
        let serverSig = http.value(forHTTPHeaderField: "x-keel-server-sig")
        let hasBothHeaders = (serverNode?.isEmpty == false) && (serverSig?.isEmpty == false)

        if mustVerify && !hasBothHeaders {
            throw KeelGatewayError.cryptoFailure("响应缺少服务端互验签名头 x-keel-server-sig")
        }
        guard hasBothHeaders, let node = serverNode, let sig = serverSig else {
            return
        }
        do {
            try KeelCryptoBox.verifyHttpResponse(
                superNodeIdHex: profile.superNodeId,
                serverNodeHeader: node,
                serverSigB64: sig,
                meshIdHex: profile.meshId,
                nonce: nonce,
                httpStatus: UInt16(http.statusCode)
            )
        } catch {
            throw KeelGatewayError.cryptoFailure(error.localizedDescription)
        }
    }

    private struct RpcOuterWrapper: Decodable {
        let ok: Bool?
        let e2ee: MobileE2eeEnvelope?
        let error: MobileRpcErrorBody?
        let code: String?
        let message: String?
    }

    private func extractResponseEnvelope(from data: Data) throws -> MobileE2eeEnvelope {
        if let wrapper = try? decoder.decode(RpcOuterWrapper.self, from: data) {
            if let env = wrapper.e2ee {
                return env
            }
            if wrapper.ok == false {
                let code = wrapper.error?.code ?? wrapper.code ?? "INTERNAL_ERROR"
                let msg = wrapper.error?.message ?? wrapper.message ?? "远端调用失败"
                if code == "WORKSTATION_OFFLINE" {
                    throw KeelGatewayError.workstationOffline(lastSeenMs: nil)
                }
                throw KeelGatewayError.rpcError(code: code, message: msg)
            }
        }
        if let direct = try? decoder.decode(MobileE2eeEnvelope.self, from: data) {
            return direct
        }
        throw KeelGatewayError.invalidResponseFormat("未找到有效的 E2EE 密文信封")
    }

    private struct HttpErrorEnvelope: Decodable {
        let code: String?
        let message: String?
        let lastSeenMs: Int64?
        let error: MobileRpcErrorBody?
    }

    private func parseHttpError(status: Int, data: Data) -> KeelGatewayError {
        if let parsed = try? decoder.decode(HttpErrorEnvelope.self, from: data) {
            let code = parsed.error?.code ?? parsed.code
            let message = parsed.error?.message ?? parsed.message ?? HTTPURLResponse.localizedString(forStatusCode: status)
            if status == 503 || code == "WORKSTATION_OFFLINE" {
                return .workstationOffline(lastSeenMs: parsed.lastSeenMs)
            }
            if code == "FIREWALL_LOCAL_ONLY" {
                return .firewallLocalOnly(message)
            }
            return .httpError(status: status, code: code, message: message)
        }
        let fallback = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return .httpError(
            status: status,
            code: nil,
            message: (fallback?.isEmpty == false) ? String(fallback!.prefix(140)) : HTTPURLResponse.localizedString(forStatusCode: status)
        )
    }

    private func normalizeGatewayBase(_ raw: String) -> String {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        return trimmed
    }

    private func buildUrl(base: String, pathAndQuery: String) -> URL? {
        let normalized = normalizeGatewayBase(base)
        guard let url = URL(string: normalized + pathAndQuery),
              let scheme = url.scheme?.lowercased(),
              (scheme == "https" || scheme == "http"),
              let host = url.host, !host.isEmpty
        else { return nil }
        return url
    }
}

// MARK: - WebSocket Real-Time Event Session with Mandatory 101 Mutual Auth, FIFO Stream, NWPathMonitor & Watchdog (Spec 2.6)

final class MobileEventStreamController: NSObject, URLSessionWebSocketDelegate, @unchecked Sendable {
    private let profile: PairedMeshProfile
    private let identity: KeelDeviceIdentity
    let routeNodeId: String
    private let routeX25519Pub: String
    private let getSinceSeq: @Sendable () -> UInt64

    /// Strictly FIFO signal stream preventing out-of-order Task execution during 2048-frame catch-up bursts.
    let signals: AsyncStream<MobileWsStreamSignal>
    private let signalContinuation: AsyncStream<MobileWsStreamSignal>.Continuation

    private let lock = NSLock()
    private let delegateQueue: OperationQueue
    private let frameDecoder = JSONDecoder()
    private var cachedS2cKey: SymmetricKey?
    private var session: URLSession?
    private var activeTask: URLSessionWebSocketTask?
    private var expectedHandshakeNonce: Data?
    private var lastReadUptimeNs: UInt64 = 0
    private var isStopped = false
    private var reconnectTask: Task<Void, Never>?
    private var keepaliveWatchdogTask: Task<Void, Never>?
    private var backoffIndex = 0

    // NWPathMonitor for Wi-Fi <-> 5G handoff & connectivity recovery (Spec 2.6.5)
    private let pathQueue = DispatchQueue(label: "ai.keel.mobile.nwpath")
    private var pathMonitor: NWPathMonitor?
    private var hasInitialPath = false
    private var lastPathSatisfied = false
    private var lastInterfaceSignature = ""

    private static let backoffScheduleSec: [UInt64] = [1, 2, 4, 8, 15, 30]
    private static let readIdleWatchdogSec: UInt64 = 45

    init(
        profile: PairedMeshProfile,
        identity: KeelDeviceIdentity,
        routeToSuperNode: Bool = false,
        getSinceSeq: @escaping @Sendable () -> UInt64
    ) {
        self.profile = profile
        self.identity = identity
        self.routeNodeId = routeToSuperNode ? profile.superNodeId : profile.workstationNodeId
        self.routeX25519Pub = routeToSuperNode ? profile.superNodeX25519Pub : profile.workstationX25519Pub
        self.getSinceSeq = getSinceSeq
        let (stream, continuation) = AsyncStream.makeStream(of: MobileWsStreamSignal.self)
        self.signals = stream
        self.signalContinuation = continuation
        let queue = OperationQueue()
        queue.name = "ai.keel.mobile.ws.serial"
        queue.maxConcurrentOperationCount = 1
        self.delegateQueue = queue
        super.init()
    }

    func start() {
        lock.lock()
        isStopped = false
        reconnectTask?.cancel()
        reconnectTask = nil
        keepaliveWatchdogTask?.cancel()
        keepaliveWatchdogTask = nil
        backoffIndex = 0
        lock.unlock()
        startPathMonitorIfNeeded()
        connectNow()
    }

    func reconnectImmediately() {
        lock.lock()
        guard !isStopped else {
            lock.unlock()
            return
        }
        reconnectTask?.cancel()
        reconnectTask = nil
        keepaliveWatchdogTask?.cancel()
        keepaliveWatchdogTask = nil
        backoffIndex = 0
        let old = activeTask
        activeTask = nil
        lock.unlock()

        old?.cancel(with: .goingAway, reason: nil)
        connectNow()
    }

    func stop() {
        lock.lock()
        isStopped = true
        reconnectTask?.cancel()
        reconnectTask = nil
        keepaliveWatchdogTask?.cancel()
        keepaliveWatchdogTask = nil
        let task = activeTask
        activeTask = nil
        expectedHandshakeNonce = nil
        let sess = session
        session = nil
        let monitor = pathMonitor
        pathMonitor = nil
        hasInitialPath = false
        lock.unlock()

        monitor?.cancel()
        task?.cancel(with: .normalClosure, reason: nil)
        sess?.invalidateAndCancel()
        signalContinuation.finish()
    }

    private func startPathMonitorIfNeeded() {
        lock.lock()
        guard !isStopped, pathMonitor == nil else {
            lock.unlock()
            return
        }
        let monitor = NWPathMonitor()
        pathMonitor = monitor
        lock.unlock()

        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            let satisfied = (path.status == .satisfied)
            let sig = Self.interfaceSignature(for: path)

            self.lock.lock()
            let stopped = self.isStopped
            let hadInitial = self.hasInitialPath
            let prevSatisfied = self.lastPathSatisfied
            let prevSig = self.lastInterfaceSignature
            self.hasInitialPath = true
            self.lastPathSatisfied = satisfied
            self.lastInterfaceSignature = sig
            self.lock.unlock()

            guard !stopped, hadInitial, satisfied else { return }
            if !prevSatisfied || (sig != prevSig && !sig.isEmpty) {
                self.reconnectImmediately()
            }
        }
        monitor.start(queue: pathQueue)
    }

    private static func interfaceSignature(for path: NWPath) -> String {
        var parts: [String] = []
        if path.usesInterfaceType(.wifi) { parts.append("wifi") }
        if path.usesInterfaceType(.cellular) { parts.append("cell") }
        if path.usesInterfaceType(.wiredEthernet) { parts.append("eth") }
        if path.usesInterfaceType(.other) { parts.append("other") }
        return parts.joined(separator: "+")
    }

    private func prederivedS2cKey() -> SymmetricKey? {
        lock.lock()
        if let existing = cachedS2cKey {
            lock.unlock()
            return existing
        }
        lock.unlock()

        guard let derived = try? KeelCryptoBox.deriveE2eeSymmetricKey(
            privateKey: identity.agreementKey,
            peerPublicKeyHex: routeX25519Pub,
            direction: .s2c,
            meshIdHex: profile.meshId,
            senderNodeIdHex: routeNodeId,
            recipientNodeIdHex: identity.mobileNodeId
        ) else {
            return nil
        }

        lock.lock()
        cachedS2cKey = derived
        lock.unlock()
        return derived
    }

    /// O(1) zero-allocation heartbeat timestamp update called on every incoming WebSocket frame.
    private func markFrameReceived(for task: URLSessionWebSocketTask) {
        lock.lock()
        if !isStopped && activeTask === task {
            lastReadUptimeNs = DispatchTime.now().uptimeNanoseconds
        }
        lock.unlock()
    }

    private enum WatchdogCheckResult {
        case inactive
        case sleep(UInt64)
        case timedOut
    }

    /// Synchronous lock-scoped check so `NSLock` is never acquired directly inside an `async` function.
    private func evaluateWatchdogState(for task: URLSessionWebSocketTask, timeoutNs: UInt64) -> WatchdogCheckResult {
        lock.withLock {
            guard !isStopped, activeTask === task else { return .inactive }
            let now = DispatchTime.now().uptimeNanoseconds
            let elapsed = now >= lastReadUptimeNs ? (now &- lastReadUptimeNs) : 0
            if elapsed >= timeoutNs {
                return .timedOut
            }
            return .sleep(max(1_000_000_000, timeoutNs &- elapsed))
        }
    }

    /// Spawns a single long-lived watchdog Task per opened WebSocket connection (zero per-frame Task churn).
    private func startKeepaliveWatchdog(for task: URLSessionWebSocketTask) {
        let timeoutNs = Self.readIdleWatchdogSec * 1_000_000_000
        lock.lock()
        guard !isStopped, activeTask === task else {
            lock.unlock()
            return
        }
        lastReadUptimeNs = DispatchTime.now().uptimeNanoseconds
        keepaliveWatchdogTask?.cancel()
        keepaliveWatchdogTask = Task { [weak self, weak task] in
            while !Task.isCancelled {
                guard let self, let task else { return }
                switch self.evaluateWatchdogState(for: task, timeoutNs: timeoutNs) {
                case .inactive:
                    return
                case .timedOut:
                    task.cancel(with: .goingAway, reason: nil)
                    self.handleDisconnect(task: task, reason: "WebSocket 读空闲超时（45s），正在自动重连")
                    return
                case .sleep(let remaining):
                    try? await Task.sleep(nanoseconds: remaining)
                }
            }
        }
        lock.unlock()
    }

    private func connectNow() {
        let sinceSeq = getSinceSeq()
        let pathAndQuery = "/api/mobile/v1/events?routeNodeId=\(routeNodeId)&sinceSeq=\(sinceSeq)"

        guard let wsUrl = makeWebSocketUrl(base: profile.gatewayUrl, pathAndQuery: pathAndQuery) else {
            signalContinuation.yield(.disconnected(routeNodeId: routeNodeId, reason: "无效的 WebSocket 地址"))
            return
        }
        let signingPath = extractSigningPathAndQuery(from: wsUrl)

        let signed: SignedHttpRequestHeaders
        do {
            signed = try KeelCryptoBox.signHttpRequest(
                signingKey: identity.signingKey,
                certBundleB64: profile.certBundleB64,
                meshIdHex: profile.meshId,
                superNodeIdHex: profile.superNodeId,
                method: "GET",
                pathAndQuery: signingPath,
                body: Data()
            )
        } catch {
            signalContinuation.yield(.disconnected(routeNodeId: routeNodeId, reason: error.localizedDescription))
            return
        }

        var request = URLRequest(url: wsUrl)
        request.timeoutInterval = 30
        for (k, v) in signed.headerDictionary {
            request.setValue(v, forHTTPHeaderField: k)
        }

        lock.lock()
        guard !isStopped else {
            lock.unlock()
            return
        }
        if session == nil {
            let cfg = URLSessionConfiguration.ephemeral
            cfg.timeoutIntervalForRequest = 30
            session = URLSession(configuration: cfg, delegate: self, delegateQueue: delegateQueue)
        }
        guard let sess = session else {
            lock.unlock()
            return
        }
        expectedHandshakeNonce = signed.nonce
        let previousTask = activeTask
        let task = sess.webSocketTask(with: request)
        activeTask = task
        lock.unlock()

        previousTask?.cancel(with: .goingAway, reason: nil)

        // IMPORTANT: Do NOT start receiveNext() before didOpenWithProtocol completes mandatory 101 server auth!
        task.resume()
    }

    private func receiveNext(on task: URLSessionWebSocketTask) {
        task.receive { [weak self] result in
            guard let self else { return }

            // Strictly validate task identity BEFORE decoding or emitting any signal (prevents stale-task race)
            self.lock.lock()
            let stillActive = !self.isStopped && (self.activeTask === task)
            self.lock.unlock()
            guard stillActive else { return }

            switch result {
            case .success(let message):
                self.markFrameReceived(for: task)
                self.handleWebSocketMessage(message)
                self.lock.lock()
                let continueReading = !self.isStopped && (self.activeTask === task)
                self.lock.unlock()
                if continueReading {
                    self.receiveNext(on: task)
                }

            case .failure(let error):
                self.handleDisconnect(task: task, reason: error.localizedDescription)
            }
        }
    }

    private func handleWebSocketMessage(_ message: URLSessionWebSocketTask.Message) {
        let data: Data
        switch message {
        case .string(let text):
            data = Data(text.utf8)
        case .data(let raw):
            data = raw
        @unknown default:
            return
        }

        // Serial delegateQueue guarantees single-threaded reuse of `frameDecoder`
        guard let frame = try? frameDecoder.decode(MobileWsDownlinkFrame.self, from: data) else {
            return
        }

        switch frame.type {
        case "connected":
            signalContinuation.yield(.connected(
                routeNodeId: frame.routeNodeId ?? routeNodeId,
                workstationOnline: frame.workstationOnline ?? true
            ))

        case "workstation_status":
            signalContinuation.yield(.workstationStatus(
                routeNodeId: frame.routeNodeId ?? routeNodeId,
                online: frame.online ?? false,
                lastSeenMs: frame.lastSeenMs
            ))

        case "keepalive":
            break

        case "e2ee_event":
            guard let envelope = frame.e2ee, let s2cKey = prederivedS2cKey() else { return }
            guard let plaintext = try? KeelCryptoBox.openEnvelope(
                envelope,
                usingKey: s2cKey,
                meshIdHex: profile.meshId,
                expectedRecipientNodeIdHex: identity.mobileNodeId,
                expectedSenderNodeIdHex: routeNodeId
            ),
            let inner = try? frameDecoder.decode(MobileEventInnerPayload.self, from: plaintext)
            else {
                return
            }

            if inner.kind == "replay_gap" {
                let oldest = inner.oldestAvailableSeq ?? 0
                let latest = inner.latestSeq ?? oldest
                signalContinuation.yield(.replayGap(routeNodeId: routeNodeId, oldestAvailableSeq: oldest, latestSeq: latest))
            } else if inner.kind == "event", let seq = inner.seq, let eventName = inner.event {
                signalContinuation.yield(.event(
                    routeNodeId: routeNodeId,
                    seq: seq,
                    timestamp: inner.timestamp ?? KeelTimeFormat.isoNow(),
                    event: eventName,
                    payload: inner.payload
                ))
            }

        default:
            break
        }
    }

    private func handleDisconnect(task: URLSessionWebSocketTask, reason: String) {
        lock.lock()
        guard !isStopped, activeTask === task else {
            lock.unlock()
            return
        }
        activeTask = nil
        keepaliveWatchdogTask?.cancel()
        keepaliveWatchdogTask = nil
        let delaySec = Self.backoffScheduleSec[min(backoffIndex, Self.backoffScheduleSec.count - 1)]
        backoffIndex = min(backoffIndex + 1, Self.backoffScheduleSec.count - 1)
        let jitterMs = UInt64.random(in: 0...500)
        reconnectTask?.cancel()
        reconnectTask = Task { [weak self] in
            let sleepNs = delaySec * 1_000_000_000 + jitterMs * 1_000_000
            try? await Task.sleep(nanoseconds: sleepNs)
            guard !Task.isCancelled else { return }
            self?.connectNow()
        }
        lock.unlock()

        signalContinuation.yield(.disconnected(routeNodeId: routeNodeId, reason: reason))
    }

    // MARK: URLSessionWebSocketDelegate

    func urlSession(
        _ session: URLSession,
        webSocketTask: URLSessionWebSocketTask,
        didOpenWithProtocol protocol: String?
    ) {
        lock.lock()
        let nonce = expectedHandshakeNonce
        let isCurrent = !isStopped && (activeTask === webSocketTask)
        lock.unlock()

        guard isCurrent else {
            webSocketTask.cancel(with: .goingAway, reason: nil)
            return
        }

        // MANDATORY mutual server verification on WebSocket 101 Switching Protocols (Spec 2.3.2).
        // Never allow stripped headers or unverified proxies to open a stream.
        guard let nonce,
              let http = webSocketTask.response as? HTTPURLResponse,
              let serverNode = http.value(forHTTPHeaderField: "x-keel-server-node"),
              let serverSig = http.value(forHTTPHeaderField: "x-keel-server-sig"),
              !serverNode.isEmpty, !serverSig.isEmpty
        else {
            webSocketTask.cancel(with: .policyViolation, reason: nil)
            handleDisconnect(task: webSocketTask, reason: "WebSocket 握手缺少服务端互验签名头")
            return
        }

        do {
            try KeelCryptoBox.verifyHttpResponse(
                superNodeIdHex: profile.superNodeId,
                serverNodeHeader: serverNode,
                serverSigB64: serverSig,
                meshIdHex: profile.meshId,
                nonce: nonce,
                httpStatus: UInt16(http.statusCode)
            )
        } catch {
            webSocketTask.cancel(with: .policyViolation, reason: nil)
            handleDisconnect(task: webSocketTask, reason: "WebSocket 服务端签名校验失败")
            return
        }

        // Only reset backoff, arm 45s read watchdog, and start receiving frames AFTER 101 mutual verification succeeds
        lock.lock()
        let stillValid = !isStopped && (activeTask === webSocketTask)
        if stillValid {
            backoffIndex = 0
        }
        lock.unlock()

        if stillValid {
            startKeepaliveWatchdog(for: webSocketTask)
            receiveNext(on: webSocketTask)
        }
    }

    func urlSession(
        _ session: URLSession,
        webSocketTask: URLSessionWebSocketTask,
        didCloseWith closeCode: URLSessionWebSocketTask.CloseCode,
        reason: Data?
    ) {
        let reasonStr = reason.flatMap { String(data: $0, encoding: .utf8) } ?? "连接已关闭（\(closeCode.rawValue)）"
        handleDisconnect(task: webSocketTask, reason: reasonStr)
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        didCompleteWithError error: Error?
    ) {
        guard let wsTask = task as? URLSessionWebSocketTask, let error else { return }
        handleDisconnect(task: wsTask, reason: error.localizedDescription)
    }

    private func makeWebSocketUrl(base: String, pathAndQuery: String) -> URL? {
        var trimmed = base.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.hasSuffix("/") { trimmed.removeLast() }
        if trimmed.lowercased().hasPrefix("https://") {
            trimmed = "wss://" + trimmed.dropFirst("https://".count)
        } else if trimmed.lowercased().hasPrefix("http://") {
            trimmed = "ws://" + trimmed.dropFirst("http://".count)
        }
        return URL(string: trimmed + pathAndQuery)
    }
}
