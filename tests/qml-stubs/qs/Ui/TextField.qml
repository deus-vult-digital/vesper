import QtQuick
import qs.Commons
import qs.Commons as Commons

TextInput {
  id: root
  property string placeholderText: ""
  property bool password: false
  property color foreground: Commons.Color.foreground
  property color accent: Commons.Color.accent
}
