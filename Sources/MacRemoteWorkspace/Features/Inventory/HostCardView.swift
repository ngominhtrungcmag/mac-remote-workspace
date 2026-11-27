import AppCore
import SwiftUI

struct HostCardView<Actions: View>: View {
  let host: HostRecord
  let workspaceName: String
  let isSelected: Bool
  let onSelect: () -> Void
  var onConnect: () -> Void = {}
  var onToggleFavorite: (() -> Void)? = nil
  @ViewBuilder let actions: () -> Actions
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

  private var solidBackground: Bool { contrast == .increased || reduceTransparency }
  private var protocolTitle: String {
    [host.supportsProtocol("ssh") ? "SSH" : nil, host.supportsProtocol("rdp") ? "RDP" : nil]
      .compactMap { $0 }.joined(separator: " · ")
  }

  var body: some View {
    ZStack(alignment: .top) {
      Button(action: onSelect) {
        VStack(alignment: .leading, spacing: 8) {
          Spacer(minLength: 64)
          Text(host.displayName).font(.headline)
            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
          Text(host.address).font(.callout.monospaced()).foregroundStyle(.white.opacity(0.85))
            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(.white)
        .frame(maxWidth: .infinity, minHeight: 156, alignment: .bottomLeading)
        .padding(16)
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .simultaneousGesture(TapGesture(count: 2).onEnded { onConnect() })
      .accessibilityLabel(AppLocalization.format(
        "Host %1$@, address %2$@, workspace %3$@, environment %4$@",
        host.displayName, host.address, workspaceName, host.environment.localizedTitle))
      .accessibilityValue(AppLocalization.string(host.isFavorite ? "Favorite" : "Not a favorite"))
      .accessibilityHint(AppLocalization.string("Select to show host details and connection actions."))
      .accessibilityAddTraits(isSelected ? .isSelected : [])

      HStack(alignment: .top, spacing: 5) {
        Text(protocolTitle).font(.caption2.weight(.semibold)).padding(.horizontal, 8).padding(.vertical, 5)
          .background(.white.opacity(0.16), in: Capsule())
        HStack(spacing: 3) {
          if host.environment == .production { Image(systemName: "exclamationmark.triangle.fill") }
          Text(host.environment.localizedTitle)
        }
        .font(.caption2.weight(.semibold)).padding(.horizontal, 8).padding(.vertical, 5)
        .background(.white.opacity(0.16), in: Capsule())
        Spacer(minLength: 0)
        if let onToggleFavorite {
          Button(action: onToggleFavorite) {
            Image(systemName: host.isFavorite ? "star.fill" : "star")
              .foregroundStyle(host.isFavorite ? Color.yellow : Color.white.opacity(0.85))
              .frame(width: 28, height: 28).background(.white.opacity(0.16), in: Circle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(AppLocalization.string(host.isFavorite ? "Remove from Favorites" : "Add to Favorites"))
        }
        Menu { actions() } label: {
          Image(systemName: "ellipsis").frame(width: 28, height: 28)
            .background(.white.opacity(0.16), in: Circle())
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .accessibilityLabel(AppLocalization.format("Actions for %1$@", host.displayName))
      }
      .foregroundStyle(.white).padding(12)
    }
    .background {
      ZStack {
        if solidBackground {
          Color(red: 0.08, green: 0.10, blue: 0.17)
        } else {
          LinearGradient(colors: host.supportsProtocol("rdp")
            ? [Color(red: 0.12, green: 0.17, blue: 0.30), Color(red: 0.38, green: 0.22, blue: 0.49)]
            : [Color(red: 0.08, green: 0.16, blue: 0.28), Color(red: 0.06, green: 0.37, blue: 0.43)],
            startPoint: .topLeading, endPoint: .bottomTrailing)
          Ellipse().fill(.white.opacity(0.08)).rotationEffect(.degrees(-25)).offset(x: 100, y: -50)
          Ellipse().fill(.white.opacity(0.06)).rotationEffect(.degrees(25)).offset(x: -100, y: 60)
          LinearGradient(colors: [.clear, .black.opacity(0.68)], startPoint: .center, endPoint: .bottom)
        }
      }
    }
    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    .overlay {
      RoundedRectangle(cornerRadius: 16, style: .continuous)
        .strokeBorder(isSelected ? Color.accentColor : Color.white.opacity(solidBackground ? 0.7 : 0.2), lineWidth: isSelected ? 2.5 : 1)
        .allowsHitTesting(false)
    }
    .contextMenu { actions() }
    .accessibilityElement(children: .contain)
  }
}
