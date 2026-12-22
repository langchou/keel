import SwiftUI

@main
struct KeelMobileApp: App {
    @StateObject private var store = KeelAppStore()
    @Environment(\.scenePhase) private var scenePhase

    private var preferredColorScheme: ColorScheme? {
        switch store.appearanceMode {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }

    var body: some Scene {
        WindowGroup {
            ZStack(alignment: .top) {
                TabView(selection: $store.selectedTab) {
                    ChatsTabView()
                        .tabItem {
                            Label("对话", systemImage: "bubble.left")
                        }
                        .tag(KeelRootTab.chats)

                    BotsTabView()
                        .tabItem {
                            Label("Bot", systemImage: "cpu")
                        }
                        .tag(KeelRootTab.bots)

                    WorkTabView()
                        .tabItem {
                            Label("事项", systemImage: "checkmark.square")
                        }
                        .tag(KeelRootTab.work)
                        .badge(store.pendingDecisionCount)

                    SettingsTabView()
                        .tabItem {
                            Label("设置", systemImage: "gearshape")
                        }
                        .tag(KeelRootTab.settings)
                }
                .tint(KeelPalette.ink)

                toastOverlay

                if store.isPrivacyShieldActive {
                    ZStack {
                        Rectangle()
                            .fill(.ultraThinMaterial)
                            .ignoresSafeArea()
                        VStack(spacing: 10) {
                            Image(systemName: "checkmark.shield")
                                .font(.system(size: 32, weight: .medium))
                                .foregroundStyle(KeelPalette.ink)
                            Text("防火墙会话隐私保护中")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(KeelPalette.ink2)
                        }
                    }
                    .transition(.opacity)
                }
            }
            .environmentObject(store)
            .preferredColorScheme(preferredColorScheme)
            .sheet(item: $store.activeDecisionSheet) { presentation in
                DecisionSheetView(presentation: presentation)
                    .environmentObject(store)
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
                    .presentationCornerRadius(28)
            }
            .sheet(isPresented: $store.showQRScanner) {
                QRScannerSheet(
                    initialMode: store.pendingPairUri.isEmpty ? .scan : .paste,
                    initialTicketUri: store.pendingPairUri
                )
                .environmentObject(store)
            }
            .onOpenURL { url in
                store.handleDeepLink(url)
            }
            .onChange(of: scenePhase) { _, newPhase in
                store.handleScenePhaseChange(newPhase)
            }
            .task(id: store.bannerInfo) {
                guard store.bannerInfo != nil else { return }
                try? await Task.sleep(nanoseconds: 2_600_000_000)
                withAnimation(.easeOut(duration: 0.2)) {
                    store.bannerInfo = nil
                }
            }
            .task(id: store.bannerError) {
                guard store.bannerError != nil else { return }
                try? await Task.sleep(nanoseconds: 4_500_000_000)
                withAnimation(.easeOut(duration: 0.2)) {
                    store.bannerError = nil
                }
            }
        }
    }

    @ViewBuilder
    private var toastOverlay: some View {
        VStack(spacing: 6) {
            if let err = store.bannerError, !err.isEmpty {
                KeelToastPill(text: err, isError: true) {
                    withAnimation(.easeOut(duration: 0.16)) { store.bannerError = nil }
                }
                .transition(.move(edge: .top).combined(with: .opacity))
            } else if let info = store.bannerInfo, !info.isEmpty {
                KeelToastPill(text: info, isError: false) {
                    withAnimation(.easeOut(duration: 0.16)) { store.bannerInfo = nil }
                }
                .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .animation(.spring(response: 0.3, dampingFraction: 0.86), value: store.bannerInfo)
        .animation(.spring(response: 0.3, dampingFraction: 0.86), value: store.bannerError)
    }
}

private struct KeelToastPill: View {
    let text: String
    let isError: Bool
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(isError ? KeelPalette.sigRedText : KeelPalette.ctaInk)

            Text(text)
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(isError ? KeelPalette.ink : KeelPalette.ctaInk)
                .lineLimit(2)

            if isError {
                Button {
                    onDismiss()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink3)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("关闭提示")
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .background(
            Capsule(style: .continuous)
                .fill(isError ? KeelPalette.elevated : KeelPalette.ctaBg)
                .shadow(color: Color.black.opacity(0.18), radius: 14, x: 0, y: 6)
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(isError ? KeelPalette.sigRed.opacity(0.4) : Color.clear, lineWidth: 0.8)
                )
        )
        .onTapGesture { onDismiss() }
    }
}
