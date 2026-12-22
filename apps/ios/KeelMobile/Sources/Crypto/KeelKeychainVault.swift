import CryptoKit
import Foundation
import Security

// MARK: - Device Identity & SideStore-Safe Keychain Vault (Spec 2.2.2)

struct KeelDeviceIdentity: Sendable {
    let signingKey: Curve25519.Signing.PrivateKey
    let agreementKey: Curve25519.KeyAgreement.PrivateKey
    let mobileNodeId: String
    let mobileX25519Pub: String
}

enum KeelKeychainError: LocalizedError {
    case unhandledStatus(OSStatus, operation: String)
    case encodingFailed

    var errorDescription: String? {
        switch self {
        case .unhandledStatus(let status, let op):
            return "Keychain 操作失败（\(op): OSStatus \(status)）"
        case .encodingFailed:
            return "Keychain 数据编解码失败"
        }
    }
}

/// Strictly free-sideload compliant Keychain wrapper:
/// - Service: `ai.keel.mobile.keystore.v2`
/// - Accessibility: `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`
/// - NEVER sets `kSecAttrAccessGroup` so SideStore 7-day resigning preserves keys 100%.
final class KeelKeychainVault: Sendable {
    static let serviceName = "ai.keel.mobile.keystore.v2"

    private enum AccountKey {
        static let ed25519Priv = "identity.ed25519.v2"
        static let x25519Priv = "identity.x25519.v2"
        static let pairedProfile = "paired.profile.v2"
        static let barkEndpoint = "push.bark.endpoint.v2"
    }

    private let service: String
    private let identityLock = NSLock()

    init(service: String = KeelKeychainVault.serviceName) {
        self.service = service
    }

    // MARK: - Identity Keys

    func loadOrCreateIdentity() throws -> KeelDeviceIdentity {
        identityLock.lock()
        defer { identityLock.unlock() }
        let signingKey: Curve25519.Signing.PrivateKey
        if let raw = try readData(account: AccountKey.ed25519Priv), raw.count == 32 {
            signingKey = try Curve25519.Signing.PrivateKey(rawRepresentation: raw)
        } else {
            let fresh = Curve25519.Signing.PrivateKey()
            try writeData(fresh.rawRepresentation, account: AccountKey.ed25519Priv)
            signingKey = fresh
        }

        let agreementKey: Curve25519.KeyAgreement.PrivateKey
        if let raw = try readData(account: AccountKey.x25519Priv), raw.count == 32 {
            agreementKey = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: raw)
        } else {
            let fresh = Curve25519.KeyAgreement.PrivateKey()
            try writeData(fresh.rawRepresentation, account: AccountKey.x25519Priv)
            agreementKey = fresh
        }

        return KeelDeviceIdentity(
            signingKey: signingKey,
            agreementKey: agreementKey,
            mobileNodeId: KeelCryptoCodec.hexEncode(signingKey.publicKey.rawRepresentation),
            mobileX25519Pub: KeelCryptoCodec.hexEncode(agreementKey.publicKey.rawRepresentation)
        )
    }

    // MARK: - Paired Mesh Profile (stores opaque CertBundle safely in Keychain)

    func savePairedProfile<T: Encodable>(_ profile: T) throws {
        guard let data = try? JSONEncoder().encode(profile) else {
            throw KeelKeychainError.encodingFailed
        }
        try writeData(data, account: AccountKey.pairedProfile)
    }

    func loadPairedProfile<T: Decodable>(as type: T.Type) throws -> T? {
        guard let data = try readData(account: AccountKey.pairedProfile) else {
            return nil
        }
        do {
            return try JSONDecoder().decode(type, from: data)
        } catch {
            throw KeelKeychainError.encodingFailed
        }
    }

    func deletePairedProfile() throws {
        try deleteData(account: AccountKey.pairedProfile)
    }

    // MARK: - Self-Hosted Bark URL (contains private device key -> store in Keychain)

    func saveBarkEndpoint(_ urlString: String) throws {
        let trimmed = urlString.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            try deleteData(account: AccountKey.barkEndpoint)
            return
        }
        try writeData(Data(trimmed.utf8), account: AccountKey.barkEndpoint)
    }

    func loadBarkEndpoint() -> String {
        guard let data = try? readData(account: AccountKey.barkEndpoint),
              let str = String(data: data, encoding: .utf8)
        else { return "" }
        return str
    }

    // MARK: - Low-Level Keychain Helpers (Zero kSecAttrAccessGroup)

    private func baseQuery(account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    private func readData(account: String) throws -> Data? {
        var query = baseQuery(account: account)
        query[kSecReturnData as String] = kCFBooleanTrue
        query[kSecMatchLimit as String] = kSecMatchLimitOne

        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound {
            return nil
        }
        guard status == errSecSuccess else {
            throw KeelKeychainError.unhandledStatus(status, operation: "read:\(account)")
        }
        return result as? Data
    }

    private func writeData(_ data: Data, account: String) throws {
        let matchQuery = baseQuery(account: account)
        let updateAttributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]

        let updateStatus = SecItemUpdate(matchQuery as CFDictionary, updateAttributes as CFDictionary)
        if updateStatus == errSecSuccess {
            return
        }
        if updateStatus != errSecItemNotFound {
            // Fallback clean delete + add in case accessibility class changed across upgrades
            SecItemDelete(matchQuery as CFDictionary)
        }

        var addQuery = matchQuery
        addQuery[kSecValueData as String] = data
        addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly

        let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
        guard addStatus == errSecSuccess else {
            throw KeelKeychainError.unhandledStatus(addStatus, operation: "write:\(account)")
        }
    }

    private func deleteData(account: String) throws {
        let status = SecItemDelete(baseQuery(account: account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeelKeychainError.unhandledStatus(status, operation: "delete:\(account)")
        }
    }
}
