import QtQuick

QtObject {
  property string path
  property bool watchChanges
  property bool printErrors
  property bool blockLoading
  property bool preload
  signal loaded()
  signal loadFailed(int error)
  signal fileChanged()
  function text() { return "" }
  function reload() {}
}
