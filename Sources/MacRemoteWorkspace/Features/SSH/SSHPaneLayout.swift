import AppCore

typealias SSHPaneLayout = AppCore.SSHPaneLayout

import SwiftUI

/// Leaves stay mounted at stable identities when their split ancestry changes.
struct SSHPaneSplitView<Content: View>: View {
  let layout: SSHPaneLayout
  @ViewBuilder let content: (UUID) -> Content
  @State private var ratios: [String: CGFloat] = [:]

  private struct DividerRegion: Identifiable {
    let id: String
    let frame: CGRect
    let parent: CGRect
    let horizontal: Bool
  }

  var body: some View {
    GeometryReader { geometry in
      let regions = regions(in: CGRect(origin: .zero, size: geometry.size))
      ZStack(alignment: .topLeading) {
        ForEach(layout.paneIDs, id: \.self) { id in
          if let frame = regions.panes[id] {
            content(id)
              .frame(width: frame.width, height: frame.height)
              .offset(x: frame.minX, y: frame.minY)
          }
        }
        ForEach(regions.dividers) { divider in
          Color.clear
            .overlay {
              Rectangle().fill(Color.secondary.opacity(0.4))
                .frame(width: divider.horizontal ? 1 : nil, height: divider.horizontal ? nil : 1)
            }
            .frame(width: divider.frame.width, height: divider.frame.height)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0, coordinateSpace: .named("paneLayout")).onChanged { value in
              let fraction = divider.horizontal
                ? (value.location.x - divider.parent.minX) / max(1, divider.parent.width)
                : (value.location.y - divider.parent.minY) / max(1, divider.parent.height)
              ratios[divider.id] = min(0.8, max(0.2, fraction))
            })
            .accessibilityLabel(AppLocalization.string(divider.horizontal ? "Split Right" : "Split Down"))
            .accessibilityAdjustableAction { direction in
              let change: CGFloat = direction == .increment ? 0.05 : -0.05
              ratios[divider.id] = min(0.8, max(0.2, (ratios[divider.id] ?? 0.5) + change))
            }
            .offset(x: divider.frame.minX, y: divider.frame.minY)
        }
      }
      .coordinateSpace(name: "paneLayout")
    }
  }

  private func regions(in bounds: CGRect) -> (panes: [UUID: CGRect], dividers: [DividerRegion]) {
    var panes: [UUID: CGRect] = [:]
    var dividers: [DividerRegion] = []
    func visit(_ node: SSHPaneLayout.Node, _ rect: CGRect, _ path: String) {
      switch node {
      case .pane(let id): panes[id] = rect
      case .split(let orientation, let first, let second):
        let horizontal = orientation == .horizontal
        let length = horizontal ? rect.width : rect.height
        let gap = min(6, length)
        let firstLength = max(0, length - gap) * (ratios[path] ?? 0.5)
        var a = rect, b = rect, divider = rect
        if horizontal {
          a.size.width = firstLength
          divider.origin.x += firstLength; divider.size.width = gap
          b.origin.x += firstLength + gap; b.size.width = max(0, length - firstLength - gap)
        } else {
          a.size.height = firstLength
          divider.origin.y += firstLength; divider.size.height = gap
          b.origin.y += firstLength + gap; b.size.height = max(0, length - firstLength - gap)
        }
        dividers.append(DividerRegion(id: path, frame: divider, parent: rect, horizontal: horizontal))
        visit(first, a, path + "0"); visit(second, b, path + "1")
      }
    }
    visit(layout.root, bounds, "root")
    return (panes, dividers)
  }
}
