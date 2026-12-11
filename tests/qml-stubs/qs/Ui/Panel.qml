import QtQuick
import qs.Commons as Commons

Item {
  id: root
  property var bar: null
  property string moduleName: ""
  property var settings: ({})
  property string ipcTarget: ""
  property bool manageIpc: true
  property bool popoutSwitching: false
  property bool popoutSwitchClosing: false
  property bool opened: false
  readonly property color barForeground: bar ? bar.barForeground : Commons.Color.foreground

  function open() { opened = true }
  function close() { opened = false }
  function closeForPopoutSwitch() { close() }
  function toggle() { opened ? close() : open() }
  function switchPanel(direction) { return false }
  function setting(name, fallback) {
    var value = settings ? settings[name] : undefined
    return value === undefined || value === null ? fallback : value
  }
}
