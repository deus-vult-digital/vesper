pragma Singleton
import QtQuick

// Attached to each window in Quickshell. QML can't declare attached types, so this stub has one for all.
QtObject {
  property string namespace: ""
}
