import QtQuick
import qs.Commons
import qs.Commons as Commons

Text {
  id: root
  property color foreground: Commons.Color.foreground
  property string fontFamily: Style.font.family
  property real fontSize: Style.font.caption
}
