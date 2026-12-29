pragma Singleton
import QtQuick

QtObject {
  property var screens: []
  property var detached: []
  function execDetached(command) { detached = detached.concat([command.join(" ")]) }
}
