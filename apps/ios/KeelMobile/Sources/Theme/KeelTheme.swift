import SwiftUI
import UIKit

// MARK: - Keel iOS v2 Semantic Color System (1:1 Aligned with Visual Spec Light/Dark)

enum KeelPalette {
    static let bg = adaptive(light: 0xFFFFFF, dark: 0x0C0D10)
    static let grouped = adaptive(light: 0xF2F2F7, dark: 0x090A0D)
    static let elevated = adaptive(light: 0xFFFFFF, dark: 0x17181D)
    static let recessed = adaptive(light: 0xEFEFF4, dark: 0x22242B)
    static let bubbleUser = adaptive(light: 0xEFEFF4, dark: 0x22242B)

    static let ink = adaptive(light: 0x111318, dark: 0xF3F4F7)
    static let ink2 = adaptive(light: 0x545966, dark: 0xA2A8B6)
    static let ink3 = adaptive(light: 0x6A6F7E, dark: 0x838998)

    static let sep = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(white: 1.0, alpha: 0.10)
            : UIColor(red: 60 / 255, green: 60 / 255, blue: 67 / 255, alpha: 0.14)
    })

    static let sepStrong = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(white: 1.0, alpha: 0.16)
            : UIColor(red: 60 / 255, green: 60 / 255, blue: 67 / 255, alpha: 0.22)
    })

    // Primary Calm Obsidian CTA
    static let ctaBg = adaptive(light: 0x141519, dark: 0xF3F4F7)
    static let ctaInk = adaptive(light: 0xFFFFFF, dark: 0x111318)

    // Disciplined Semantic Signals (Blue / Amber / Green / Red)
    static let sigBlue = adaptive(light: 0x2563EB, dark: 0x4F8CFF)
    static let sigBlueText = adaptive(light: 0x1D53C9, dark: 0x7AA9FF)
    static let sigBlueTint = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(red: 79 / 255, green: 140 / 255, blue: 255 / 255, alpha: 0.15)
            : UIColor(red: 37 / 255, green: 99 / 255, blue: 235 / 255, alpha: 0.10)
    })

    static let sigAmber = adaptive(light: 0xD97706, dark: 0xE59A38)
    static let sigAmberText = adaptive(light: 0x9C5206, dark: 0xF0B462)
    static let sigAmberTint = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(red: 229 / 255, green: 154 / 255, blue: 56 / 255, alpha: 0.15)
            : UIColor(red: 217 / 255, green: 119 / 255, blue: 6 / 255, alpha: 0.11)
    })
    static let sigAmberRing = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(red: 229 / 255, green: 154 / 255, blue: 56 / 255, alpha: 0.34)
            : UIColor(red: 217 / 255, green: 119 / 255, blue: 6 / 255, alpha: 0.26)
    })

    static let sigGreen = adaptive(light: 0x1F8A5B, dark: 0x32B67A)
    static let sigGreenText = adaptive(light: 0x166B46, dark: 0x59CE98)
    static let sigGreenTint = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(red: 50 / 255, green: 182 / 255, blue: 122 / 255, alpha: 0.15)
            : UIColor(red: 31 / 255, green: 138 / 255, blue: 91 / 255, alpha: 0.11)
    })
    static let sigSwitchOn = adaptive(light: 0x239664, dark: 0x2CA970)

    static let sigRed = adaptive(light: 0xC93B3B, dark: 0xE55858)
    static let sigRedText = adaptive(light: 0xB42E2E, dark: 0xF07A7A)
    static let sigRedTint = Color(UIColor { t in
        t.userInterfaceStyle == .dark
            ? UIColor(red: 229 / 255, green: 88 / 255, blue: 88 / 255, alpha: 0.14)
            : UIColor(red: 201 / 255, green: 59 / 255, blue: 59 / 255, alpha: 0.09)
    })

    private static func adaptive(light: UInt32, dark: UInt32) -> Color {
        Color(UIColor { traits in
            let hex = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(
                red: CGFloat((hex >> 16) & 0xFF) / 255.0,
                green: CGFloat((hex >> 8) & 0xFF) / 255.0,
                blue: CGFloat(hex & 0xFF) / 255.0,
                alpha: 1.0
            )
        })
    }
}

// MARK: - Vector Keel K Brand Mark (Zero Emoji)

struct KeelKMarkShape: Shape {
    func path(in rect: CGRect) -> Path {
        let sx = rect.width / 16.0
        let sy = rect.height / 16.0
        var path = Path()
        path.move(to: CGPoint(x: 4.2 * sx, y: 2.5 * sy))
        path.addLine(to: CGPoint(x: 4.2 * sx, y: 13.5 * sy))
        path.move(to: CGPoint(x: 4.2 * sx, y: 8.1 * sy))
        path.addLine(to: CGPoint(x: 11.4 * sx, y: 2.5 * sy))
        path.move(to: CGPoint(x: 6.9 * sx, y: 6.2 * sy))
        path.addLine(to: CGPoint(x: 12.1 * sx, y: 13.5 * sy))
        return path
    }
}

struct KeelKMark: View {
    var size: CGFloat = 14
    var lineWidth: CGFloat = 2.0

    var body: some View {
        KeelKMarkShape()
            .stroke(style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round))
            .frame(width: size, height: size)
    }
}

// MARK: - Reusable Native HIG Micro-Components

struct KeelPulseDot: View {
    let color: Color
    var animated: Bool = false
    var size: CGFloat = 6

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pulsing = false

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: size, height: size)
            .opacity(animated && !reduceMotion && pulsing ? 0.42 : 1.0)
            .scaleEffect(animated && !reduceMotion && pulsing ? 0.84 : 1.0)
            .onAppear {
                updatePulseState()
            }
            .onChange(of: animated) { _, _ in
                updatePulseState()
            }
            .onChange(of: reduceMotion) { _, _ in
                updatePulseState()
            }
    }

    private func updatePulseState() {
        if animated && !reduceMotion {
            withAnimation(.easeInOut(duration: 1.05).repeatForever(autoreverses: true)) {
                pulsing = true
            }
        } else {
            withAnimation(.easeOut(duration: 0.15)) {
                pulsing = false
            }
        }
    }
}

enum KeelChipTone {
    case amber
    case blue
    case green
    case neutral

    var bg: Color {
        switch self {
        case .amber: return KeelPalette.sigAmberTint
        case .blue: return KeelPalette.sigBlueTint
        case .green: return KeelPalette.sigGreenTint
        case .neutral: return KeelPalette.recessed
        }
    }

    var fg: Color {
        switch self {
        case .amber: return KeelPalette.sigAmberText
        case .blue: return KeelPalette.sigBlueText
        case .green: return KeelPalette.sigGreenText
        case .neutral: return KeelPalette.ink2
        }
    }

    var dot: Color {
        switch self {
        case .amber: return KeelPalette.sigAmber
        case .blue: return KeelPalette.sigBlue
        case .green: return KeelPalette.sigGreen
        case .neutral: return KeelPalette.ink3
        }
    }
}

struct KeelStatusChip: View {
    let text: String
    let tone: KeelChipTone
    var showDot: Bool = true
    var pulseDot: Bool = false

    var body: some View {
        HStack(spacing: 4.5) {
            if showDot {
                KeelPulseDot(color: tone.dot, animated: pulseDot)
            }
            Text(text)
                .font(.system(size: 11, weight: tone == .neutral ? .medium : .semibold))
                .monospacedDigit()
                .lineLimit(1)
        }
        .foregroundStyle(tone.fg)
        .padding(.horizontal, 7.5)
        .padding(.vertical, 3)
        .background(Capsule(style: .continuous).fill(tone.bg))
    }
}

struct KeelConnPill: View {
    let text: String
    let isHealthy: Bool
    var recessed: Bool = false

    var body: some View {
        HStack(spacing: 5) {
            KeelPulseDot(color: isHealthy ? KeelPalette.sigGreen : KeelPalette.sigAmber, animated: false)
            Text(text)
                .font(.system(size: 11, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(KeelPalette.ink2)
                .lineLimit(1)
        }
        .padding(.horizontal, 8.5)
        .padding(.vertical, 4)
        .background(
            Capsule(style: .continuous)
                .fill(recessed ? KeelPalette.recessed : KeelPalette.elevated)
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(recessed ? Color.clear : KeelPalette.sep, lineWidth: 0.5)
                )
        )
    }
}

struct KeelFirewallMicroPill: View {
    var body: some View {
        HStack(spacing: 3.5) {
            Image(systemName: "shield")
                .font(.system(size: 10, weight: .semibold))
            Text("本机隔离")
                .font(.system(size: 10.5, weight: .medium))
        }
        .foregroundStyle(KeelPalette.ink2)
        .padding(.horizontal, 6.5)
        .padding(.vertical, 2.5)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(KeelPalette.elevated)
                .overlay(
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                )
        )
    }
}

struct KeelMetaTag: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: 10.5, weight: .regular, design: .monospaced))
            .foregroundStyle(KeelPalette.ink2)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                RoundedRectangle(cornerRadius: 5, style: .continuous)
                    .fill(KeelPalette.grouped)
                    .overlay(
                        RoundedRectangle(cornerRadius: 5, style: .continuous)
                            .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                    )
            )
    }
}

enum KeelSettingsIconTone {
    case neutral, green, blue, amber

    var bg: Color {
        switch self {
        case .neutral: return KeelPalette.grouped
        case .green: return KeelPalette.sigGreenTint
        case .blue: return KeelPalette.sigBlueTint
        case .amber: return KeelPalette.sigAmberTint
        }
    }

    var fg: Color {
        switch self {
        case .neutral: return KeelPalette.ink
        case .green: return KeelPalette.sigGreenText
        case .blue: return KeelPalette.sigBlueText
        case .amber: return KeelPalette.sigAmberText
        }
    }

    var showBorder: Bool { self == .neutral }
}

struct KeelSettingsIconBox: View {
    let systemName: String
    var tone: KeelSettingsIconTone = .neutral

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(tone.bg)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(tone.showBorder ? KeelPalette.sep : Color.clear, lineWidth: 0.5)
                )
            Image(systemName: systemName)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(tone.fg)
        }
        .frame(width: 30, height: 30)
    }
}

struct KeelInsetGroupCard<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(spacing: 0) {
            content
        }
        .background(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(KeelPalette.elevated)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
        )
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

struct KeelSectionHeaderRow<Trailing: View>: View {
    let title: String
    let systemImage: String?
    @ViewBuilder let trailing: Trailing

    init(_ title: String, systemImage: String? = nil, @ViewBuilder trailing: () -> Trailing = { EmptyView() }) {
        self.title = title
        self.systemImage = systemImage
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 6) {
            HStack(spacing: 5) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 12, weight: .medium))
                }
                Text(title)
                    .font(.system(size: 12, weight: .semibold))
            }
            .foregroundStyle(KeelPalette.ink3)

            Spacer()
            trailing
        }
        .padding(.horizontal, 20)
        .padding(.top, 10)
        .padding(.bottom, 6)
    }
}

// MARK: - Calm Obsidian Primary & Recessed Secondary Button Styles

struct KeelPrimaryButtonStyle: ButtonStyle {
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(compact ? .system(size: 14, weight: .semibold) : .system(size: 15, weight: .semibold))
            .foregroundStyle(KeelPalette.ctaInk)
            .frame(maxWidth: .infinity)
            .frame(minHeight: compact ? 40 : 48)
            .padding(.horizontal, 14)
            .background(
                RoundedRectangle(cornerRadius: 13, style: .continuous)
                    .fill(KeelPalette.ctaBg)
                    .opacity(configuration.isPressed ? 0.85 : 1.0)
            )
            .scaleEffect(configuration.isPressed ? 0.985 : 1.0)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

struct KeelSecondaryButtonStyle: ButtonStyle {
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(compact ? .system(size: 13.5, weight: .medium) : .system(size: 15, weight: .medium))
            .foregroundStyle(KeelPalette.ink)
            .frame(maxWidth: .infinity)
            .frame(minHeight: compact ? 40 : 46)
            .padding(.horizontal, 14)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(KeelPalette.recessed)
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                    )
                    .opacity(configuration.isPressed ? 0.72 : 1.0)
            )
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

struct KeelUnpairedEmptyCard: View {
    let title: String
    let subtitle: String
    let onPairTap: () -> Void
    let onPreviewTap: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            ZStack {
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(KeelPalette.ctaBg)
                    .frame(width: 48, height: 48)
                KeelKMark(size: 22, lineWidth: 2.3)
                    .foregroundStyle(KeelPalette.ctaInk)
            }

            VStack(spacing: 6) {
                Text(title)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink)
                Text(subtitle)
                    .font(.system(size: 13.5))
                    .foregroundStyle(KeelPalette.ink2)
                    .multilineTextAlignment(.center)
                    .lineSpacing(3)
            }

            VStack(spacing: 10) {
                Button {
                    onPairTap()
                } label: {
                    Label("扫码或粘贴配对链接", systemImage: "qrcode.viewfinder")
                }
                .buttonStyle(KeelPrimaryButtonStyle(compact: true))

                Button {
                    onPreviewTap()
                } label: {
                    Text("进入离线交互预览模式")
                }
                .buttonStyle(KeelSecondaryButtonStyle(compact: true))
            }
            .padding(.top, 4)
        }
        .padding(22)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(KeelPalette.elevated)
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .strokeBorder(KeelPalette.sep, lineWidth: 0.5)
                )
        )
        .padding(.horizontal, 16)
        .padding(.top, 24)
    }
}
