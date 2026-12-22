import CryptoKit
import Foundation
import XCTest
@testable import Keel

final class KeelMobileCoreTests: XCTestCase {
    // Independent cross-end reference vectors computed via Python cryptography 44.0.3 (RFC 8032 / RFC 7748 / RFC 8439)
    private let meshIdHex = "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"
    private let mobileEdSeedHex = "1112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f30"
    private let expectedMobileNodeIdHex = "ed54a59fb1ac3a51239351362941b868e85a60e3d7b2485d828821dc7a69c279"
    private let superEdSeedHex = "2122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f40"
    private let expectedSuperNodeIdHex = "e7f162a10bec559afea195e4dce84b69568d5d2cb0963eb446c0685e2b17f2f0"
    private let workstationIdHex = "3132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f50"
    private let tokenHex = "4142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f60"
    private let mobileXSeedHex = "5152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f70"
    private let expectedMobileXPubHex = "0233f006ef4bed144ea0a5bb46c7067c7c2acec5f8cc811f3df59fdcd5ac7614"
    private let workstationXSeedHex = "6162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f80"
    private let expectedWorkstationXPubHex = "244fe3b963e899dd295baffce248d3530f3a9a7479ba063002680ebfe7adad49"

    private let fixedTsMs: Int64 = 1_765_955_012_345

    func testCrossEndCryptoVectorsMatchPythonAndRustSpec() throws {
        let mobileEd = try Curve25519.Signing.PrivateKey(
            rawRepresentation: KeelCryptoCodec.hexDecode(mobileEdSeedHex, expectedByteCount: 32)
        )
        XCTAssertEqual(KeelCryptoCodec.hexEncode(mobileEd.publicKey.rawRepresentation), expectedMobileNodeIdHex)

        let superEd = try Curve25519.Signing.PrivateKey(
            rawRepresentation: KeelCryptoCodec.hexDecode(superEdSeedHex, expectedByteCount: 32)
        )
        XCTAssertEqual(KeelCryptoCodec.hexEncode(superEd.publicKey.rawRepresentation), expectedSuperNodeIdHex)

        let mobileX = try Curve25519.KeyAgreement.PrivateKey(
            rawRepresentation: KeelCryptoCodec.hexDecode(mobileXSeedHex, expectedByteCount: 32)
        )
        XCTAssertEqual(KeelCryptoCodec.hexEncode(mobileX.publicKey.rawRepresentation), expectedMobileXPubHex)

        let workstationX = try Curve25519.KeyAgreement.PrivateKey(
            rawRepresentation: KeelCryptoCodec.hexDecode(workstationXSeedHex, expectedByteCount: 32)
        )
        XCTAssertEqual(KeelCryptoCodec.hexEncode(workstationX.publicKey.rawRepresentation), expectedWorkstationXPubHex)

        // 1. SAS Code (deterministic)
        let sas = try KeelCryptoBox.computeSasCode(
            meshIdHex: meshIdHex,
            workstationNodeIdHex: workstationIdHex,
            tokenHex: tokenHex
        )
        XCTAssertEqual(sas, "437550")

        // 2. Pair CSR Signature (verify both CryptoKit-generated hedged sig and Python RFC 8032 reference sig)
        let csrSig = try KeelCryptoBox.signPairCsr(
            signingKey: mobileEd,
            meshIdHex: meshIdHex,
            targetNodeIdHex: workstationIdHex,
            tokenHex: tokenHex,
            mobileX25519PubHex: expectedMobileXPubHex,
            tsMs: fixedTsMs,
            deviceName: "Test-iPhone"
        )
        XCTAssertTrue(try KeelCryptoBox.verifyPairCsr(
            publicKeyHex: expectedMobileNodeIdHex,
            signatureB64: csrSig,
            meshIdHex: meshIdHex,
            targetNodeIdHex: workstationIdHex,
            tokenHex: tokenHex,
            mobileX25519PubHex: expectedMobileXPubHex,
            tsMs: fixedTsMs,
            deviceName: "Test-iPhone"
        ))
        XCTAssertTrue(try KeelCryptoBox.verifyPairCsr(
            publicKeyHex: expectedMobileNodeIdHex,
            signatureB64: "ziPtqS0LjyL0FUQvwBvYYaoXb7xNIbFqCRAcf8FpDAr_a3QpdwSIzYnqOJLE5gW6A_ohDj2HcPeI-FNjrx7ZAQ",
            meshIdHex: meshIdHex,
            targetNodeIdHex: workstationIdHex,
            tokenHex: tokenHex,
            mobileX25519PubHex: expectedMobileXPubHex,
            tsMs: fixedTsMs,
            deviceName: "Test-iPhone"
        ))

        // 3. Outer HTTP Ed25519-SHA256 Request Digest & Signature
        let reqNonce = try KeelCryptoCodec.hexDecode("a0a1a2a3a4a5a6a7a8a9aaabacadaeaf", expectedByteCount: 16)
        let body = Data("{\"hello\":\"keel\"}".utf8)
        let reqDigest = try KeelCryptoBox.computeHttpRequestDigest(
            meshIdHex: meshIdHex,
            superNodeIdHex: expectedSuperNodeIdHex,
            tsMs: fixedTsMs,
            nonce: reqNonce,
            method: "POST",
            pathAndQuery: "/api/mobile/v1/rpc",
            body: body
        )
        XCTAssertEqual(
            KeelCryptoCodec.hexEncode(reqDigest),
            "027a9936188e7b60c68e9cc257009f3e6dac49695bb38d792ad98d5a988bbe5f"
        )

        let signedHeaders = try KeelCryptoBox.signHttpRequest(
            signingKey: mobileEd,
            certBundleB64: "opaque-cert-token",
            meshIdHex: meshIdHex,
            superNodeIdHex: expectedSuperNodeIdHex,
            method: "POST",
            pathAndQuery: "/api/mobile/v1/rpc",
            body: body,
            tsMs: fixedTsMs,
            nonce: reqNonce
        )
        let swiftReqSigRaw = try KeelCryptoCodec.base64UrlNoPadDecode(signedHeaders.sigB64)
        XCTAssertEqual(swiftReqSigRaw.count, 64)
        XCTAssertTrue(mobileEd.publicKey.isValidSignature(swiftReqSigRaw, for: reqDigest))
        let pyReqSigRaw = try KeelCryptoCodec.base64UrlNoPadDecode(
            "uV6atYpYqmXU8z632oJS7RK4NudbF2GjCQoGLSd_3jie1YZte1NjcVocIytr9hFrJloOMaZf4rpz71Kbw3DuBA"
        )
        XCTAssertTrue(mobileEd.publicKey.isValidSignature(pyReqSigRaw, for: reqDigest))
        XCTAssertEqual(signedHeaders.headerDictionary["x-keel-mesh-hash"], "sha256")

        // 4. Server Response Mutual Verification
        let respDigest = try KeelCryptoBox.computeHttpResponseDigest(
            meshIdHex: meshIdHex,
            superNodeIdHex: expectedSuperNodeIdHex,
            nonce: reqNonce,
            httpStatus: 200
        )
        XCTAssertEqual(
            KeelCryptoCodec.hexEncode(respDigest),
            "d46eab9fd3b98f698a9c1b4afec3858c17f529cac17f61f5ea70832bb15b5d79"
        )
        try KeelCryptoBox.verifyHttpResponse(
            superNodeIdHex: expectedSuperNodeIdHex,
            serverNodeHeader: expectedSuperNodeIdHex,
            serverSigB64: "kqenyUGcBXsKkwnSoskMamg35xb1XBo2U88rLU8NrE7LKR6lrCJyuL2eXhQ47Vqad5r8zY83vCt1gXYNJH5lDg",
            meshIdHex: meshIdHex,
            nonce: reqNonce,
            httpStatus: 200
        )

        // 5. Inner E2EE: X25519 + X9.63-SHA256 + ChaCha20-Poly1305 (strictly ciphertext || 16B tag)
        let symKey = try KeelCryptoBox.deriveE2eeSymmetricKey(
            privateKey: mobileX,
            peerPublicKeyHex: expectedWorkstationXPubHex,
            direction: .c2s,
            meshIdHex: meshIdHex,
            senderNodeIdHex: expectedMobileNodeIdHex,
            recipientNodeIdHex: workstationIdHex
        )
        let symKeyHex = symKey.withUnsafeBytes { KeelCryptoCodec.hexEncode(Data($0)) }
        XCTAssertEqual(symKeyHex, "d1ca1bad247199f253e4b732bd7e86296dfc5501a9973d47e65e5feaa5a6a416")

        let e2eeNonce = try KeelCryptoCodec.hexDecode("c0c1c2c3c4c5c6c7c8c9cacb", expectedByteCount: 12)
        let plaintext = Data("{\"id\":\"req-1\",\"method\":\"list_bots\",\"params\":{}}".utf8)
        let envelope = try KeelCryptoBox.sealEnvelope(
            plaintext: plaintext,
            privateKey: mobileX,
            peerPublicKeyHex: expectedWorkstationXPubHex,
            direction: .c2s,
            meshIdHex: meshIdHex,
            senderNodeIdHex: expectedMobileNodeIdHex,
            recipientNodeIdHex: workstationIdHex,
            tsMs: fixedTsMs,
            nonce: e2eeNonce
        )
        XCTAssertEqual(
            envelope.ciphertextB64,
            "YnQm7P7E0jZ0XmqSmL7Wi8mLDlHN9AWwevkRW1TA3CQH-KRhmDQdHtl_zGax8mKRwabBsUOgtopdIAfJeKKQ"
        )

        // Decrypt on workstation side & assert round-trip with strict sender pinning
        let decrypted = try KeelCryptoBox.openEnvelope(
            envelope,
            privateKey: workstationX,
            peerPublicKeyHex: expectedMobileXPubHex,
            expectedDirection: .c2s,
            meshIdHex: meshIdHex,
            expectedRecipientNodeIdHex: workstationIdHex,
            expectedSenderNodeIdHex: expectedMobileNodeIdHex,
            nowMs: fixedTsMs + 1000
        )
        XCTAssertEqual(decrypted, plaintext)

        // Reject direction mismatch, skew > 120s, Int64.min overflow, sender mismatch, and low-order all-zero X25519 key
        XCTAssertThrowsError(try KeelCryptoBox.openEnvelope(
            envelope,
            privateKey: workstationX,
            peerPublicKeyHex: expectedMobileXPubHex,
            expectedDirection: .s2c,
            meshIdHex: meshIdHex,
            expectedRecipientNodeIdHex: workstationIdHex,
            nowMs: fixedTsMs
        ))
        XCTAssertThrowsError(try KeelCryptoBox.openEnvelope(
            envelope,
            privateKey: workstationX,
            peerPublicKeyHex: expectedMobileXPubHex,
            expectedDirection: .c2s,
            meshIdHex: meshIdHex,
            expectedRecipientNodeIdHex: workstationIdHex,
            expectedSenderNodeIdHex: expectedSuperNodeIdHex,
            nowMs: fixedTsMs
        ))
        XCTAssertThrowsError(try KeelCryptoBox.openEnvelope(
            envelope,
            privateKey: workstationX,
            peerPublicKeyHex: expectedMobileXPubHex,
            expectedDirection: .c2s,
            meshIdHex: meshIdHex,
            expectedRecipientNodeIdHex: workstationIdHex,
            nowMs: fixedTsMs + 120_001
        ))
        let extremeSkewEnv = MobileE2eeEnvelope(
            v: 2,
            senderNodeId: expectedMobileNodeIdHex,
            recipientNodeId: workstationIdHex,
            tsMs: Int64.min,
            nonce: envelope.nonce,
            ciphertextB64: envelope.ciphertextB64
        )
        XCTAssertThrowsError(try KeelCryptoBox.openEnvelope(
            extremeSkewEnv,
            privateKey: workstationX,
            peerPublicKeyHex: expectedMobileXPubHex,
            expectedDirection: .c2s,
            meshIdHex: meshIdHex,
            expectedRecipientNodeIdHex: workstationIdHex,
            nowMs: fixedTsMs
        ))
        let zeroPubHex = String(repeating: "00", count: 32)
        XCTAssertThrowsError(try KeelCryptoBox.deriveE2eeSymmetricKey(
            privateKey: mobileX,
            peerPublicKeyHex: zeroPubHex,
            direction: .c2s,
            meshIdHex: meshIdHex,
            senderNodeIdHex: expectedMobileNodeIdHex,
            recipientNodeIdHex: workstationIdHex
        ))

        // 6. Pair response MITM key-substitution rejection
        let ticket = MobilePairTicketV2(
            v: 2,
            meshId: meshIdHex,
            meshName: "Keel Mesh",
            gatewayUrl: "https://keel.example.com",
            superNodeId: expectedSuperNodeIdHex,
            superNodeX25519Pub: expectedWorkstationXPubHex,
            workstationNodeId: workstationIdHex,
            workstationName: "Workstation-Mac",
            workstationX25519Pub: expectedWorkstationXPubHex,
            token: tokenHex,
            scopes: ["read", "interact", "approve"],
            expiresAt: 1_900_000_000
        )
        try KeelCryptoBox.validatePairResponse(
            ticket: ticket,
            expectedMobileNodeIdHex: expectedMobileNodeIdHex,
            responseMeshId: meshIdHex,
            responseMobileNodeId: expectedMobileNodeIdHex,
            responseCertBundleB64: "valid-cert",
            responseSasCode: "437550",
            responseSuperNodeId: expectedSuperNodeIdHex,
            responseSuperNodeX25519Pub: expectedWorkstationXPubHex,
            responseWorkstationNodeId: workstationIdHex,
            responseWorkstationX25519Pub: expectedWorkstationXPubHex
        )
        XCTAssertThrowsError(try KeelCryptoBox.validatePairResponse(
            ticket: ticket,
            expectedMobileNodeIdHex: expectedMobileNodeIdHex,
            responseMeshId: meshIdHex,
            responseMobileNodeId: expectedMobileNodeIdHex,
            responseCertBundleB64: "valid-cert",
            responseSasCode: "437550",
            responseSuperNodeId: expectedSuperNodeIdHex,
            responseSuperNodeX25519Pub: expectedWorkstationXPubHex,
            responseWorkstationNodeId: workstationIdHex,
            responseWorkstationX25519Pub: expectedMobileXPubHex
        ))
    }

    func testDeepLinkRouterValidationAndNormalization() throws {
        XCTAssertEqual(try KeelDeepLinkRouter.parse(string: "keel://todo/23").get(), .todo(seq: 23))
        XCTAssertEqual(try KeelDeepLinkRouter.parse(string: "keel://thread/abc_123-XYZ").get(), .thread(id: "abc_123-XYZ"))
        XCTAssertEqual(try KeelDeepLinkRouter.parse(string: "keel://bot/chief").get(), .bot(handle: "@chief"))
        XCTAssertEqual(try KeelDeepLinkRouter.parse(string: "keel://bot/@ops-hk").get(), .bot(handle: "@ops-hk"))

        let invalidUris = [
            "https://example.com/todo/23",
            "keel://todo/0",
            "keel://todo/-5",
            "keel://todo/1234567890",
            "keel://todo/23/extra",
            "keel://todo/23%0A",
            "keel://thread/../etc/passwd",
            "keel://thread/abc%0A",
            "keel://thread/",
            "keel://bot/invalid handle",
            "keel://bot/chief%0A",
            "keel://unknown/123",
            "keel://mobile-pair?v=1&t=e30",
            "keel://mobile-pair/evil?v=2&t=e30",
        ]
        for uri in invalidUris {
            if case .success = KeelDeepLinkRouter.parse(string: uri) {
                XCTFail("Expected invalid deep link to fail: \(uri)")
            }
        }
    }

    func testAtomicImageDraftNumberingAndPromptComposition() throws {
        var draft = KeelImageDraftState()
        let sampleData = Data([0xFF, 0xD8, 0xFF, 0xE0])

        let img1 = try draft.appendImage(name: "a.jpg", mimeType: "image/jpeg", data: sampleData)
        let img2 = try draft.appendImage(name: "b.jpg", mimeType: "image/jpeg", data: sampleData)
        XCTAssertEqual(img1.imageIndex, 1)
        XCTAssertEqual(img2.imageIndex, 2)

        // Removing #1 MUST NOT renumber #2
        draft.removeImage(id: img1.id)
        XCTAssertEqual(draft.items.map(\.imageIndex), [2])

        // Adding another allocates #3
        let img3 = try draft.appendImage(name: "c.jpg", mimeType: "image/png", data: sampleData)
        XCTAssertEqual(img3.imageIndex, 3)
        XCTAssertEqual(draft.composePromptText(userText: "请分析截图"), "[图片 #2] [图片 #3] 请分析截图")

        // Removing all resets nextImageSeq back to 0 -> next image becomes #1
        draft.removeImage(id: img2.id)
        draft.removeImage(id: img3.id)
        XCTAssertEqual(draft.nextImageSeq, 0)
        let resetImg = try draft.appendImage(name: "d.jpg", mimeType: "image/jpeg", data: sampleData)
        XCTAssertEqual(resetImg.imageIndex, 1)
    }

    func testRustWireDtoCompatibilityWithOptionalAndAliasedFields() throws {
        let decoder = JSONDecoder()

        // 1. Rust PendingDelegationQuestion uses `id` (not `questionId`)
        let subJson = Data("""
        {
          "childThreadId": "sub-1",
          "title": "Worker",
          "pendingQuestion": { "id": "q-rust-1", "question": "是否合并？" }
        }
        """.utf8)
        let sub = try decoder.decode(MobileSubagentSummary.self, from: subJson)
        XCTAssertEqual(sub.pendingQuestion?.questionId, "q-rust-1")
        XCTAssertEqual(sub.pendingQuestion?.question, "是否合并？")

        // 2. Rust BotTodoRecord uses `resolutionSummary` and BotTodoActivity uses `body`
        let detailJson = Data("""
        {
          "todo": { "id": "t-1", "seq": 23, "title": "iOS MVP", "status": "in_progress", "resolutionSummary": "已定稿" },
          "activities": [{ "id": "act-1", "kind": "note", "body": "拍板已完成" }]
        }
        """.utf8)
        let detail = try decoder.decode(BotTodoDetailResult.self, from: detailJson)
        XCTAssertEqual(detail.todo.summary, "已定稿")
        XCTAssertEqual(detail.activities.first?.summary, "拍板已完成")

        // 3. Nullable fields on SubmitTodoDecisionResult, MobileMeshTopology, UploadAttachmentResult
        let decisionRes = try decoder.decode(
            SubmitTodoDecisionResult.self,
            from: Data(#"{"deliveredInTurn": false, "todoStatus": null}"#.utf8)
        )
        XCTAssertNil(decisionRes.todoStatus)

        let topo = try decoder.decode(
            MobileMeshTopology.self,
            from: Data(#"{"meshId": null, "meshName": "Keel Mesh", "onlineCount": 1, "totalCount": 2, "firewallRepoCount": 1, "firewallMobilePolicy": "e2ee_command", "nodes": []}"#.utf8)
        )
        XCTAssertNil(topo.meshId)

        let upload = try decoder.decode(
            UploadAttachmentResult.self,
            from: Data(#"{"attachmentId": "att-1", "name": "a.jpg", "mimeType": "image/jpeg", "imageIndex": null}"#.utf8)
        )
        XCTAssertNil(upload.imageIndex)

        // 4. Rust StreamItem non-user/assistant variants decode structured metadata (never blank)
        let delegation = try decoder.decode(
            MobileStreamItem.self,
            from: Data(#"{"type":"delegation_card","id":"d1","childThreadId":"sub-9","role":"Reviewer","slug":"ios-audit","engine":"CDX","isolation":"shared","status":"waiting_reply","summary":"发现 2 项待确认","question":"是否修复？","time":"14:20"}"#.utf8)
        )
        XCTAssertTrue(delegation.isStructuredCard)
        XCTAssertEqual(delegation.childThreadId, "sub-9")
        XCTAssertEqual(delegation.question, "是否修复？")

        let autoSummary = try decoder.decode(
            MobileStreamItem.self,
            from: Data(#"{"type":"auto_summary","id":"as1","headline":"已完成 3 项构建检查","duration":"12s","steps":[{"id":"s1","actors":["AGY"],"tag":"build","summary":"ok","time":"14:21"}]}"#.utf8)
        )
        XCTAssertTrue(autoSummary.isStructuredCard)
        XCTAssertEqual(autoSummary.headline, "已完成 3 项构建检查")
        XCTAssertEqual(autoSummary.stepCount, 1)

        // 5. BotTodoRecord repoId/threadId & closed todo isPendingDecision guard
        let fwTodoDetail = try decoder.decode(
            BotTodoDetailResult.self,
            from: Data(#"{"todo":{"id":"t-fw","seq":99,"title":"Corp","repoId":"repo-corp","threadId":"th-corp","status":"waiting"},"activities":[]}"#.utf8)
        )
        XCTAssertEqual(fwTodoDetail.todo.repoId, "repo-corp")
        XCTAssertEqual(fwTodoDetail.todo.threadId, "th-corp")

        let closedTodo = MobileBotTodoSummary(id: "t-done", seq: 10, title: "Done", status: "done", hasPendingDecision: true)
        XCTAssertFalse(closedTodo.isPendingDecision)

        // 6. Subagent waiting_reply / pending status & pendingQuestion.options
        let waitingSub = try decoder.decode(
            MobileSubagentSummary.self,
            from: Data(#"{"childThreadId":"sub-w","title":"Wait","status":"waiting_reply","pendingQuestion":{"id":"q-2","question":"继续？","options":["继续","暂停"]}}"#.utf8)
        )
        XCTAssertTrue(waitingSub.isRunning)
        XCTAssertEqual(waitingSub.pendingQuestion?.options, ["继续", "暂停"])

        // 7. Device name control-char sanitization & >16KiB pair ticket guard
        XCTAssertEqual(KeelCryptoCodec.normalizeDeviceName("My\u{0000}iPhone\u{0007}\n16"), "MyiPhone16")
        let hugeTicketUri = "keel://mobile-pair?v=2&t=" + String(repeating: "A", count: 16 * 1024 + 10)
        XCTAssertThrowsError(try MobilePairTicketV2.parse(uri: hugeTicketUri))
    }
}
