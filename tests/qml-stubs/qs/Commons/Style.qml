pragma Singleton
import QtQuick

QtObject {
  component SpacingTokens: QtObject {
    readonly property int hairline: 1
    readonly property int xxs: 2
    readonly property int xs: 3
    readonly property int sm: 4
    readonly property int md: 6
    readonly property int lg: 8
    readonly property int xl: 10
    readonly property int xxl: 12
    readonly property int xxxl: 14
    readonly property int huge: 18
    readonly property int controlGap: 8
    readonly property int controlPaddingX: 10
    readonly property int controlPaddingY: 6
    readonly property int inputPaddingY: 7
    readonly property int controlHeight: 28
    readonly property int popupRowHeight: 28
    readonly property int rowGap: 8
    readonly property int rowPaddingX: 12
    readonly property int labelGap: 4
    readonly property int panelGap: 14
    readonly property int panelPadding: 18
    readonly property int popupPadding: 14
  }

  component FontTokens: QtObject {
    readonly property string family: "monospace"
    readonly property string resolvedFamily: "monospace"
    readonly property string menuFamily: "monospace"
    readonly property int baseSize: 12
    readonly property int caption: 10
    readonly property int bodySmall: 11
    readonly property int body: 12
    readonly property int subtitle: 13
    readonly property int title: 14
    readonly property int heading: 16
    readonly property int display: 24
    readonly property int displayLarge: 28
    readonly property int iconSmall: 11
    readonly property int icon: 14
    readonly property int iconLarge: 18
  }

  component BarTokens: QtObject {
    readonly property int sizeHorizontal: 26
    readonly property int sizeVertical: 28
    readonly property int notchHeight: 0
    readonly property int iconSlot: 27
    readonly property int iconCanvas: 16
    readonly property int iconFont: 13
    readonly property int iconSize: 12
    readonly property int statusSlot: 21
  }

  property int cornerRadius: 0
  property int gapsOut: 5
  readonly property int normalBorderWidth: 1
  property bool reduceMotion: false
  readonly property var easeOut: [0.23, 1.0, 0.32, 1.0, 1.0, 1.0]

  function space(px) { return Math.round(px) }
  function spaceReal(px) { return px }
  function duration(ms) { return ms }
  function heroTitleInset(iconWidth) { return 12 }
  function hoverFillFor(foreground, accent, urgent) { return Qt.alpha(foreground, 0.08) }
  function selectedFillFor(foreground, accent, urgent) { return Qt.alpha(foreground, 0.18) }

  readonly property SpacingTokens spacing: SpacingTokens {}
  readonly property FontTokens font: FontTokens {}
  readonly property BarTokens bar: BarTokens {}
}
