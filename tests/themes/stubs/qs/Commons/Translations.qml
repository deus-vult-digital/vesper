import QtQuick

// Vesper's English wording, so texts have their real length.
QtObject {
  property url directory: ""
  readonly property var words: {
    var request = new XMLHttpRequest()
    request.open("GET", directory + "/en.json", false)
    request.send()
    return JSON.parse(request.responseText)
  }
  function t(key) { return tn(key, 2) }
  function tn(key, count) {
    var text = words[key]
    return typeof text === "string" ? text : text ? (count === 1 && text.one) || text.other : key
  }
}
