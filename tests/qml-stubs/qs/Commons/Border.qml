pragma Singleton
import QtQuick

QtObject {
  function none() { return ({}) }
  function flat(color, width) { return ({ color: color, width: width }) }
  function surfaceSpec(section, token, fallbackColor, fallbackWidth, alphaKey) { return ({}) }
  function controlSpec(state, foreground, accent, urgent) { return ({}) }
  function canUseNative(spec) { return true }
  function needsOverlay(spec) { return false }
  function color(spec) { return "transparent" }
  function uniformWidth(spec) { return 0 }
  function top(spec) { return 0 }
  function right(spec) { return 0 }
  function bottom(spec) { return 0 }
  function left(spec) { return 0 }
}
