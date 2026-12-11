import QtQuick
import qs.Commons
import qs.Commons as Commons

// Strict contract stub mirroring Omarchy shell/Ui/CursorSurface.qml:
// NO cursorShape, hoverEnabled, hovered, or clicked signal.
BorderSurface {
  id: root
  property bool hasCursor: false
  property bool current: false
  property bool outline: false
  property bool bordered: false
  property color foreground: Commons.Color.foreground
  property color accent: Commons.Color.accent
  property color fill: Style.hoverFillFor(foreground, accent)
  property color currentFill: Style.selectedFillFor(foreground, accent)

  radius: Style.cornerRadius
  color: hasCursor ? fill : (current ? currentFill : "transparent")
}
