import QtQuick
import qs.Commons
import qs.Commons as Commons

Item {
  id: root
  required property Item anchorItem
  required property var bar
  property var owner: null
  property int margin: Style.gapsOut
  property int padding: Style.spacing.popupPadding
  property int contentWidth: Style.space(280)
  property int contentHeight: Style.space(200)
  property real drawnHeight: contentHeight
  property bool heightLive: false
  property var borderSpec: Border.none()
  property bool centerOnBar: false
  property bool open: false
  property int gap: Style.gapsOut
  property bool popoutSwitching: false
  property bool popoutSwitchClosing: false
  property bool focusPrimed: false
  property bool yielding: false
  property Item focusTarget: null

  function fittedContentWidth(w, cap) { return w }
  function fittedContentHeight(h, cap) { return h }
  function cappedContentHeight(h) { return h }
  function close() { open = false }
}
