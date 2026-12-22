import AVFoundation
import SwiftUI
import UIKit

struct QRScannerSheet: View {
    enum Mode: Int, CaseIterable, Identifiable {
        case scan = 0
        case paste = 1

        var id: Int { rawValue }
        var label: String {
            switch self {
            case .scan: return "相机扫码"
            case .paste: return "粘贴链接"
            }
        }
    }

    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    @State private var mode: Mode
    @State private var ticketInput: String
    @State private var gatewayUrlOverride: String = ""
    @State private var cachedTicketResult: Result<MobilePairTicketV2, Error>?
    @State private var cachedSasCode: String = "------"
    @State private var pairErrorMessage: String?
    @State private var isTorchOn = false
    @State private var cameraAuthStatus: AVAuthorizationStatus = AVCaptureDevice.authorizationStatus(for: .video)
    @State private var scannedHaptic = 0
    @State private var pairSuccessHaptic = 0

    init(initialMode: Mode = .scan, initialTicketUri: String = "") {
        _mode = State(initialValue: initialMode)
        _ticketInput = State(initialValue: initialTicketUri)
    }

    private var hasHardwareCamera: Bool {
        #if targetEnvironment(simulator)
        return false
        #else
        return AVCaptureDevice.default(for: .video) != nil
        #endif
    }

    private var trimmedTicket: String {
        ticketInput.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func requestCameraPermissionIfNeeded() {
        cameraAuthStatus = AVCaptureDevice.authorizationStatus(for: .video)
        if mode == .scan && hasHardwareCamera && cameraAuthStatus == .notDetermined {
            AVCaptureDevice.requestAccess(for: .video) { granted in
                DispatchQueue.main.async {
                    cameraAuthStatus = granted ? .authorized : .denied
                }
            }
        }
    }

    private func reparseTicketInput() {
        pairErrorMessage = nil
        let raw = trimmedTicket
        guard !raw.isEmpty else {
            cachedTicketResult = nil
            cachedSasCode = "------"
            return
        }
        do {
            let ticket = try MobilePairTicketV2.parse(uri: raw)
            cachedTicketResult = .success(ticket)
            cachedSasCode = (try? ticket.computeSasCode()) ?? "------"
            gatewayUrlOverride = ticket.gatewayUrl
        } catch {
            cachedTicketResult = .failure(error)
            cachedSasCode = "------"
        }
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Picker("配对方式", selection: $mode) {
                    ForEach(Mode.allCases) { m in
                        Text(m.label).tag(m)
                    }
                }
                .pickerStyle(.segmented)
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .padding(.bottom, 12)

                Group {
                    switch mode {
                    case .scan:
                        cameraScannerContent
                    case .paste:
                        pasteTicketContent
                    }
                }
            }
            .background(KeelPalette.grouped)
            .navigationTitle("配对 Keel 节点")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
            }
            .onAppear {
                cameraAuthStatus = AVCaptureDevice.authorizationStatus(for: .video)
                reparseTicketInput()
                requestCameraPermissionIfNeeded()
            }
            .onChange(of: mode) { _, _ in
                requestCameraPermissionIfNeeded()
            }
            .onChange(of: ticketInput) { _, _ in
                reparseTicketInput()
            }
            .sensoryFeedback(.success, trigger: scannedHaptic)
            .sensoryFeedback(.success, trigger: pairSuccessHaptic)
        }
    }

    // MARK: - Camera Scanner

    private var cameraScannerContent: some View {
        VStack(spacing: 16) {
            if !hasHardwareCamera {
                noCameraFallbackView(
                    title: "当前环境无可用摄像头",
                    description: "iOS 模拟器或无摄像头设备无法调用实时取景器，请切换粘贴桌面端生成的 keel://mobile-pair?v=2&t=... 链接。"
                )
            } else if cameraAuthStatus == .denied || cameraAuthStatus == .restricted {
                noCameraFallbackView(
                    title: "未授予相机访问权限",
                    description: "请在系统设置中允许 Keel 使用相机扫描配对二维码，或直接切换到粘贴链接完成配对。",
                    showSettingsButton: true
                )
            } else if cameraAuthStatus == .notDetermined {
                VStack(spacing: 14) {
                    ProgressView()
                    Text("正在请求相机权限…")
                        .font(.subheadline)
                        .foregroundStyle(KeelPalette.ink2)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ZStack {
                    QRCameraPreviewView(
                        isScanning: trimmedTicket.isEmpty,
                        isTorchOn: isTorchOn
                    ) { code in
                        guard code.hasPrefix("keel://mobile-pair") else { return }
                        if ticketInput != code {
                            ticketInput = code
                            scannedHaptic += 1
                            mode = .paste
                        }
                    }
                    .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 20, style: .continuous)
                            .strokeBorder(KeelPalette.sep, lineWidth: 1)
                    )

                    ViewfinderFrameOverlay()

                    VStack {
                        HStack {
                            Spacer()
                            Button {
                                isTorchOn.toggle()
                            } label: {
                                Image(systemName: isTorchOn ? "flashlight.on.fill" : "flashlight.off.fill")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.white)
                                    .frame(width: 40, height: 40)
                                    .background(Circle().fill(Color.black.opacity(0.55)))
                            }
                            .accessibilityLabel(isTorchOn ? "关闭手电筒" : "打开手电筒")
                        }
                        Spacer()
                        Text("扫描桌面端「Keel Connect → 添加手机」生成的配对二维码")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.white)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(Capsule().fill(Color.black.opacity(0.6)))
                    }
                    .padding(16)
                }
                .aspectRatio(0.95, contentMode: .fit)
                .padding(.horizontal, 16)

                Button {
                    mode = .paste
                } label: {
                    Label("改用粘贴配对链接", systemImage: "doc.on.clipboard")
                }
                .buttonStyle(KeelSecondaryButtonStyle(compact: true))
                .padding(.horizontal, 16)

                Spacer()
            }
        }
    }

    private func noCameraFallbackView(title: String, description: String, showSettingsButton: Bool = false) -> some View {
        VStack(spacing: 18) {
            Spacer()
            Image(systemName: "qrcode.viewfinder")
                .font(.system(size: 44, weight: .light))
                .foregroundStyle(KeelPalette.ink2)
            VStack(spacing: 6) {
                Text(title)
                    .font(.headline)
                    .foregroundStyle(KeelPalette.ink)
                Text(description)
                    .font(.subheadline)
                    .foregroundStyle(KeelPalette.ink2)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 28)
            }
            VStack(spacing: 10) {
                Button {
                    mode = .paste
                } label: {
                    Label("粘贴配对链接", systemImage: "doc.on.clipboard")
                }
                .buttonStyle(KeelPrimaryButtonStyle(compact: true))

                if showSettingsButton {
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            UIApplication.shared.open(url)
                        }
                    } label: {
                        Text("前往系统设置开启相机")
                    }
                    .buttonStyle(KeelSecondaryButtonStyle(compact: true))
                }
            }
            .padding(.horizontal, 28)
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    // MARK: - Paste Ticket + SAS Verification + Editable Gateway URL (Spec 2.2.1)

    private var pasteTicketContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("一次性配对票据（v2）")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(KeelPalette.ink2)
                        Spacer()
                        Button {
                            if let clip = UIPasteboard.general.string {
                                ticketInput = clip.trimmingCharacters(in: .whitespacesAndNewlines)
                            }
                        } label: {
                            Label("从剪贴板粘贴", systemImage: "doc.on.clipboard")
                                .font(.caption.weight(.medium))
                        }
                        if !ticketInput.isEmpty {
                            Button("清空") {
                                ticketInput = ""
                                gatewayUrlOverride = ""
                            }
                            .font(.caption)
                            .foregroundStyle(KeelPalette.ink3)
                        }
                    }

                    TextField("keel://mobile-pair?v=2&t=...", text: $ticketInput, axis: .vertical)
                        .font(.footnote.monospaced())
                        .lineLimit(3...6)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled(true)
                        .padding(12)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(KeelPalette.elevated)
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(KeelPalette.sep, lineWidth: 0.8)
                                )
                        )
                }

                if let result = cachedTicketResult {
                    switch result {
                    case .success(let ticket):
                        ticketPreviewCard(ticket)
                    case .failure(let error):
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.caption)
                                .foregroundStyle(KeelPalette.sigRedText)
                                .padding(.top, 2)
                            Text(error.localizedDescription)
                                .font(.caption)
                                .foregroundStyle(KeelPalette.sigRedText)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(KeelPalette.sigRedTint)
                        )
                    }
                } else {
                    Text("在桌面端「Keel Connect → 添加设备 → 手机」生成 5 分钟有效的一次性配对链接。解析在本地离线完成，并展示 6 位安全核对码（SAS）供双端比对。")
                        .font(.caption)
                        .foregroundStyle(KeelPalette.ink3)
                        .padding(.horizontal, 2)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 4)
            .padding(.bottom, 28)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    private func ticketPreviewCard(_ ticket: MobilePairTicketV2) -> some View {
        let sas = cachedSasCode
        let expired = ticket.isExpired()
        let expiryDate = Date(timeIntervalSince1970: TimeInterval(ticket.expiresAt))

        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: expired ? "clock.badge.exclamationmark" : "checkmark.shield.fill")
                    .foregroundStyle(expired ? KeelPalette.sigRedText : KeelPalette.sigGreenText)
                Text(expired ? "票据已过期" : "票据离线校验通过")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(expired ? KeelPalette.sigRedText : KeelPalette.sigGreenText)
                Spacer()
                Text("SAS \(sas)")
                    .font(.system(size: 12, weight: .bold, design: .monospaced))
                    .foregroundStyle(KeelPalette.sigBlueText)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Capsule().fill(KeelPalette.sigBlueTint))
            }

            Divider().overlay(KeelPalette.sep)

            VStack(alignment: .leading, spacing: 8) {
                previewField(label: "网络名称", value: ticket.meshName, monospaced: false)
                previewField(label: "目标工作站", value: ticket.workstationName, monospaced: false)
                previewField(label: "节点公钥", value: shortHex(ticket.workstationNodeId), monospaced: true)
                previewField(label: "过期时间", value: expiryDate.formatted(date: .abbreviated, time: .shortened), monospaced: true)
            }

            // Spec 2.2.1 item 4: allow editing gatewayUrl before submitting pair (useful for LAN/custom port testing)
            VStack(alignment: .leading, spacing: 5) {
                Text("自托管网关地址（可覆盖）")
                    .font(.caption)
                    .foregroundStyle(KeelPalette.ink3)
                TextField("https://keel.example.com", text: $gatewayUrlOverride)
                    .font(.caption.monospaced())
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled(true)
                    .keyboardType(.URL)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .background(
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .fill(KeelPalette.grouped)
                            .overlay(
                                RoundedRectangle(cornerRadius: 9, style: .continuous)
                                    .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                            )
                    )
            }

            if !ticket.scopes.isEmpty {
                HStack(spacing: 6) {
                    Text("权限范围")
                        .font(.caption)
                        .foregroundStyle(KeelPalette.ink3)
                    ForEach(Array(ticket.scopes.enumerated()), id: \.offset) { _, scope in
                        KeelMetaTag(text: scope)
                    }
                }
            }

            if let pairErr = pairErrorMessage, !pairErr.isEmpty {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(KeelPalette.sigRedText)
                        .padding(.top, 2)
                    Text(pairErr)
                        .font(.caption)
                        .foregroundStyle(KeelPalette.sigRedText)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(KeelPalette.sigRedTint)
                )
            }

            Button {
                pairErrorMessage = nil
                Task {
                    let overrideUrl = gatewayUrlOverride.trimmingCharacters(in: .whitespacesAndNewlines)
                    let ok = await store.pairWithTicket(
                        uri: trimmedTicket,
                        gatewayUrlOverride: overrideUrl.isEmpty ? nil : overrideUrl
                    )
                    if ok {
                        pairSuccessHaptic += 1
                        dismiss()
                    } else {
                        pairErrorMessage = store.bannerError ?? "配对失败，请检查网关地址与网络连通性"
                    }
                }
            } label: {
                if store.isPairing {
                    HStack(spacing: 8) {
                        ProgressView()
                            .tint(KeelPalette.ctaInk)
                            .controlSize(.small)
                        Text("正在执行 Ed25519 CSR 握手…")
                    }
                } else {
                    Text("核对 SAS \(sas) 并配对")
                }
            }
            .buttonStyle(KeelPrimaryButtonStyle())
            .disabled(store.isPairing || expired)
            .padding(.top, 2)
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(KeelPalette.elevated)
                .overlay(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(KeelPalette.sep, lineWidth: 0.8)
                )
        )
    }

    private func previewField(label: String, value: String, monospaced: Bool) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
                .font(.caption)
                .foregroundStyle(KeelPalette.ink3)
                .frame(width: 68, alignment: .leading)
            Text(value)
                .font(monospaced ? .caption.monospaced() : .subheadline.weight(.semibold))
                .foregroundStyle(KeelPalette.ink)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
        }
    }

    private func shortHex(_ id: String) -> String {
        guard id.count > 20 else { return id }
        return "\(id.prefix(10))…\(id.suffix(8))"
    }
}

// MARK: - Viewfinder Frame & Native AVFoundation Scanner

private struct ViewfinderFrameOverlay: View {
    var body: some View {
        GeometryReader { geo in
            let side = min(geo.size.width, geo.size.height) * 0.66
            let cornerLen: CGFloat = 24
            let strokeWidth: CGFloat = 3

            ZStack {
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(Color.white.opacity(0.28), lineWidth: 1)
                    .frame(width: side, height: side)

                Path { p in
                    let left = (geo.size.width - side) / 2
                    let right = left + side
                    let top = (geo.size.height - side) / 2
                    let bottom = top + side

                    p.move(to: CGPoint(x: left, y: top + cornerLen))
                    p.addLine(to: CGPoint(x: left, y: top))
                    p.addLine(to: CGPoint(x: left + cornerLen, y: top))

                    p.move(to: CGPoint(x: right - cornerLen, y: top))
                    p.addLine(to: CGPoint(x: right, y: top))
                    p.addLine(to: CGPoint(x: right, y: top + cornerLen))

                    p.move(to: CGPoint(x: right, y: bottom - cornerLen))
                    p.addLine(to: CGPoint(x: right, y: bottom))
                    p.addLine(to: CGPoint(x: right - cornerLen, y: bottom))

                    p.move(to: CGPoint(x: left + cornerLen, y: bottom))
                    p.addLine(to: CGPoint(x: left, y: bottom))
                    p.addLine(to: CGPoint(x: left, y: bottom - cornerLen))
                }
                .stroke(Color.white, style: StrokeStyle(lineWidth: strokeWidth, lineCap: .round, lineJoin: .round))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .allowsHitTesting(false)
    }
}

private struct QRCameraPreviewView: UIViewRepresentable {
    let isScanning: Bool
    let isTorchOn: Bool
    let onDetectCode: (String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(onDetectCode: onDetectCode)
    }

    func makeUIView(context: Context) -> CameraContainerView {
        let view = CameraContainerView()
        context.coordinator.configureSession(in: view)
        return view
    }

    func updateUIView(_ uiView: CameraContainerView, context: Context) {
        context.coordinator.onDetectCode = onDetectCode
        context.coordinator.setScanning(isScanning)
        context.coordinator.setTorch(isTorchOn)
    }

    static func dismantleUIView(_ uiView: CameraContainerView, coordinator: Coordinator) {
        coordinator.stopSession()
    }

    final class CameraContainerView: UIView {
        var previewLayer: AVCaptureVideoPreviewLayer?

        override func layoutSubviews() {
            super.layoutSubviews()
            previewLayer?.frame = bounds
        }
    }

    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate {
        var onDetectCode: (String) -> Void
        private let session = AVCaptureSession()
        private let sessionQueue = DispatchQueue(label: "ai.keel.mobile.qrscanner")
        private let stateLock = NSLock()
        private var isConfigured = false
        private var _scanningEnabled = true
        private var lastTorchOn: Bool?

        private var scanningEnabled: Bool {
            get {
                stateLock.lock()
                defer { stateLock.unlock() }
                return _scanningEnabled
            }
            set {
                stateLock.lock()
                _scanningEnabled = newValue
                stateLock.unlock()
            }
        }

        init(onDetectCode: @escaping (String) -> Void) {
            self.onDetectCode = onDetectCode
        }

        func configureSession(in container: CameraContainerView) {
            let previewLayer = AVCaptureVideoPreviewLayer(session: session)
            previewLayer.videoGravity = .resizeAspectFill
            container.layer.insertSublayer(previewLayer, at: 0)
            container.previewLayer = previewLayer

            sessionQueue.async { [weak self] in
                guard let self, !self.isConfigured else { return }
                self.session.beginConfiguration()
                defer {
                    self.session.commitConfiguration()
                    self.isConfigured = true
                    if self.scanningEnabled && !self.session.isRunning {
                        self.session.startRunning()
                    }
                }

                guard let device = AVCaptureDevice.default(for: .video),
                      let input = try? AVCaptureDeviceInput(device: device),
                      self.session.canAddInput(input)
                else { return }
                self.session.addInput(input)

                let metadataOutput = AVCaptureMetadataOutput()
                guard self.session.canAddOutput(metadataOutput) else { return }
                self.session.addOutput(metadataOutput)
                metadataOutput.setMetadataObjectsDelegate(self, queue: DispatchQueue.main)
                if metadataOutput.availableMetadataObjectTypes.contains(.qr) {
                    metadataOutput.metadataObjectTypes = [.qr]
                }
            }
        }

        func setScanning(_ enabled: Bool) {
            sessionQueue.async { [weak self] in
                guard let self else { return }
                self.scanningEnabled = enabled
                guard self.isConfigured else { return }
                if enabled && !self.session.isRunning {
                    self.session.startRunning()
                } else if !enabled && self.session.isRunning {
                    self.session.stopRunning()
                }
            }
        }

        func setTorch(_ on: Bool) {
            sessionQueue.async { [weak self] in
                guard let self, self.lastTorchOn != on else { return }
                self.lastTorchOn = on
                guard let device = AVCaptureDevice.default(for: .video), device.hasTorch else { return }
                do {
                    try device.lockForConfiguration()
                    device.torchMode = on ? .on : .off
                    device.unlockForConfiguration()
                } catch {}
            }
        }

        func stopSession() {
            setTorch(false)
            sessionQueue.async { [weak self] in
                guard let self else { return }
                if self.session.isRunning {
                    self.session.stopRunning()
                }
            }
        }

        func metadataOutput(
            _ output: AVCaptureMetadataOutput,
            didOutput metadataObjects: [AVMetadataObject],
            from connection: AVCaptureConnection
        ) {
            guard scanningEnabled,
                  let obj = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
                  obj.type == .qr,
                  let value = obj.stringValue
            else { return }
            onDetectCode(value)
        }
    }
}
