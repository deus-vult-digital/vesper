pragma Singleton
import QtQuick

QtObject {
  component BarColors: QtObject {
    property color background: "#101315"
    property color text: "#cacccc"
    property color active: "#a55555"
  }
  component PopupColors: QtObject {
    property color background: "#101315"
    property color text: "#cacccc"
    property color border: "#cacccc"
  }
  component TooltipColors: QtObject {
    property color background: "#101315"
    property color text: "#cacccc"
    property color border: "#cacccc"
  }
  component MenuColors: QtObject {
    property color background: "#101315"
    property color text: "#cacccc"
    property color border: "#cacccc"
    property color scrim: "#80101315"
  }

  property color foreground: "#cacccc"
  property color background: "#101315"
  property color accent: "#cacccc"
  property color urgent: "#a55555"
  property color warning: "#c4a35a"
  property color muted: "#707880"

  readonly property BarColors bar: BarColors {}
  readonly property PopupColors popups: PopupColors {}
  readonly property TooltipColors tooltip: TooltipColors {}
  readonly property MenuColors menu: MenuColors {}
}
