import QtQuick
import qs.Commons
import qs.Commons as Commons

Item {
  id: root
  property var bar: null
  property string text: ""
  property string fontFamily: Style.font.family
  property real fontSize: Style.bar.iconFont
  property color foreground: Commons.Color.foreground
  property color activeColor: Commons.Color.urgent
  property bool active: false
  property bool dimmed: false
  property bool interactive: true
  property bool pressable: true
  property bool useActiveColor: true
  property bool labelVisible: false
  property string tooltipText: ""
  property Component iconComponent: null
  property real slotSize: Style.bar.iconSlot
  property real opticalSize: Style.bar.iconCanvas
  property real iconSize: Math.min(Style.bar.iconSize, opticalSize)
  property string labelText: ""
  // The current shell widens the slot by its label. 4.6.0-rc1 and older have no labelExtent and don't.
  property var labelExtent: labelText !== "" ? 40 : 0
  implicitWidth: slotSize + (labelExtent || 0)
  readonly property bool vertical: bar ? bar.vertical : false

  signal pressed(int button)
  signal wheelMoved(int delta)
}
