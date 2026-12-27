import QtQuick
import Quickshell.Wayland

Item {
  id: root
  anchors.fill: parent
  property bool shown: false
  property int shownLayer: WlrLayer.Overlay
  property int shownKeyboardFocus: WlrKeyboardFocus.Exclusive
  // The real window reveals only once the compositor has drawn it; a test can hold it back.
  property bool contentRevealed: shown
  property bool backingWindowVisible: shown
  property var screen: null
  readonly property bool contentReady: shown
  signal closed()
}
