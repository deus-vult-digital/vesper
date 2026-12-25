import QtQuick
import Quickshell.Wayland

Item {
  id: root
  anchors.fill: parent
  property bool shown: false
  property int shownLayer: WlrLayer.Overlay
  property int shownKeyboardFocus: WlrKeyboardFocus.Exclusive
  property bool contentRevealed: shown
  readonly property bool contentReady: shown
  signal closed()
}
