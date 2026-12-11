pragma Singleton
import QtQuick

QtObject {
  readonly property bool rightToLeft: false
  function t(key) { return key }
  function formatNumber(n) { return String(n) }
}
