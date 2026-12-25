import AppKit
import ApplicationServices
import CoreImage
import Vision

let pid = pid_t(CommandLine.arguments[1])!
let command = CommandLine.arguments[2]
guard AXIsProcessTrusted(), CGPreflightScreenCaptureAccess(), CGPreflightPostEventAccess() else {
  FileHandle.standardError.write(Data("Screen Recording and Accessibility are required.\n".utf8))
  exit(2)
}
let app = AXUIElementCreateApplication(pid)
if command == "activate" {
  let source =
    "tell application \"System Events\" to set frontmost of first application process whose unix id is \(pid) to true"
  var error: NSDictionary?
  NSAppleScript(source: source)?.executeAndReturnError(&error)
  if error != nil { exit(2) }
  var items: CFTypeRef?
  AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &items)
  guard (items as? [AXUIElement])?.first != nil else { exit(2) }
  exit(0)
}

if command == "bounds" {
  var items: CFTypeRef?
  AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &items)
  guard let window = (items as? [AXUIElement])?.first else { exit(2) }
  var size = CGSize(width: Double(CommandLine.arguments[3])!, height: Double(CommandLine.arguments[4])!)
  var position = CGPoint(x: 50, y: 55)
  AXUIElementSetAttributeValue(
    window, kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &position)!)
  AXUIElementSetAttributeValue(window, kAXSizeAttribute as CFString, AXValueCreate(.cgSize, &size)!)
  exit(0)
}

if !["text", "capture"].contains(command), NSWorkspace.shared.frontmostApplication?.processIdentifier != pid {
  FileHandle.standardError.write(Data("The test window must be in front.\n".utf8))
  exit(2)
}

if command == "key" {
  let keys: [String: UInt16] = ["escape": 53, "return": 36, "pageup": 116, "pagedown": 121,
    "home": 115, "end": 119, "up": 126, "down": 125, "left": 123, "select-all": 0, "tab": 48]
  guard let key = keys[CommandLine.arguments[3]] else { exit(2) }
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: down)
    if CommandLine.arguments[3] == "select-all" { event?.flags = .maskCommand }
    event?.post(tap: .cghidEventTap)
    usleep(50000)
  }
  exit(0)
}

if command == "type" {
  let digits: [UInt16] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25]
  for character in CommandLine.arguments[3] {
    let text = Array(String(character).utf16)
    let digit = character.wholeNumberValue
    let key = digit.flatMap { $0 < digits.count ? digits[$0] : nil } ?? 0
    for keyDown in [true, false] {
      let event = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: keyDown)
      if digit == nil { event?.keyboardSetUnicodeString(stringLength: text.count, unicodeString: text) }
      event?.flags = []
      event?.post(tap: .cghidEventTap)
      usleep(45000)
    }
  }
  exit(0)
}

let windows =
  CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
  as? [[String: Any]] ?? []
guard
  let window = windows.first(where: {
    ($0[kCGWindowOwnerPID as String] as? Int32) == pid
      && ($0[kCGWindowName as String] as? String) == "beanstalkd-gpui"
  }), let id = window[kCGWindowNumber as String] as? UInt32,
  let boundsValue = window[kCGWindowBounds as String] as? [String: CGFloat],
  let bounds = CGRect(dictionaryRepresentation: boundsValue as CFDictionary)
else { exit(2) }

func postMouse(_ kinds: [CGEventType], at point: CGPoint) {
  for kind in kinds {
    CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)?
      .post(tap: .cghidEventTap)
    usleep(75000)
  }
}

if command == "connection-menu" {
  postMouse([.mouseMoved, .leftMouseDown, .leftMouseUp],
    at: CGPoint(x: bounds.maxX - 72, y: bounds.minY + 57))
  exit(0)
}

if command == "drag-scrollbar" {
  let panel = CommandLine.arguments[3]
  let start = CGFloat(Double(CommandLine.arguments[4])!)
  let end = CGFloat(Double(CommandLine.arguments[5])!)
  let split = max(bounds.width >= 1080 ? 480 : 0, bounds.width * (bounds.width >= 1080 ? 0.46 : 0.44))
  let x = bounds.minX + (panel == "tubes" ? split : bounds.width) - 5
  postMouse([.mouseMoved, .leftMouseDown], at: CGPoint(x: x, y: bounds.minY + start))
  for step in 1...8 {
    postMouse([.leftMouseDragged],
      at: CGPoint(x: x, y: bounds.minY + start + (end - start) * CGFloat(step) / 8))
  }
  postMouse([.leftMouseUp], at: CGPoint(x: x, y: bounds.minY + end))
  exit(0)
}

func panelContains(_ x: CGFloat, _ panel: String) -> Bool {
  let split = bounds.width >= 1080 ? 0.46 : 0.44
  switch panel {
  case "tubes": return x < split
  case "inspector": return x >= split
  default: return true
  }
}

if command == "scroll" {
  let panel = CommandLine.arguments[3]
  let amount = Int32(CommandLine.arguments[4])!
  let x = panel == "dialog" ? bounds.width / 2 : (panel == "tubes" ? bounds.width * 0.20 : bounds.width - 14)
  let point = CGPoint(x: bounds.minX + x, y: bounds.midY + 40)
  CGWarpMouseCursorPosition(point)
  postMouse([.mouseMoved], at: point)
  let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
    wheel1: -amount, wheel2: 0, wheel3: 0)
  event?.location = point
  event?.post(tap: .cghidEventTap)
  exit(0)
}

let file = command == "capture"
  ? URL(fileURLWithPath: CommandLine.arguments[3])
  : FileManager.default.temporaryDirectory.appendingPathComponent("beanstalkd-ui-\(UUID()).png")
defer { if command != "capture" { try? FileManager.default.removeItem(at: file) } }
let capture = Process()
capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
capture.arguments = ["-x", "-o", "-l", String(id), file.path]
try capture.run()
capture.waitUntilExit()
guard capture.terminationStatus == 0 else { exit(2) }
if command == "capture" { exit(0) }

func recognize(_ image: CIImage, target: String) throws -> [(text: String, box: CGRect, match: Int)] {
  let request = VNRecognizeTextRequest()
  request.recognitionLevel = .fast
  request.usesLanguageCorrection = false
  try VNImageRequestHandler(ciImage: image).perform([request])
  return (request.results ?? []).compactMap { result in
    guard let candidate = result.topCandidates(1).first else { return nil }
    let alternatives = target == "×" ? [target, "x"] : [target]
    if target == "×", !alternatives.contains(where: {
      $0.caseInsensitiveCompare(candidate.string) == .orderedSame
    }) {
      return nil
    }
    let match = target == "Refresh"
      ? candidate.string.range(of: #"(?<![\w-])Refresh\b"#, options: [.regularExpression, .caseInsensitive])
      : alternatives.compactMap({ candidate.string.range(of: $0, options: [.caseInsensitive]) }).first
    if !target.isEmpty,
       let range = match,
       let box = try? candidate.boundingBox(for: range) {
      let exact = alternatives.contains { $0.caseInsensitiveCompare(candidate.string) == .orderedSame }
      return (target, box.boundingBox, exact ? 2 : 1)
    }
    return (candidate.string, result.boundingBox, 0)
  }
}

guard let image = CIImage(contentsOf: file) else { exit(2) }
let scaled = image.transformed(by: CGAffineTransform(scaleX: 2, y: 2))
  .applyingFilter("CIColorInvert")
let target = CommandLine.arguments.count > 3 ? CommandLine.arguments[3] : ""
let clickPanel = CommandLine.arguments.count > 4 ? CommandLine.arguments[4] : ""
let match = command == "lookup-field" ? "Look up" : (command == "text" ? "" : target)
let originalLines = try recognize(image, target: match)
let invertedLines = try recognize(scaled, target: match)
let lines = (originalLines + invertedLines).sorted { $0.1.midY > $1.1.midY }
if command == "text" {
  for line in lines where panelContains(line.box.midX, target) { print(line.text) }
} else {
  let candidates: [(text: String, box: CGRect, match: Int)]
  switch command {
  case "click-first": candidates = lines
  case "click-last": candidates = Array(lines.reversed())
  default: candidates = originalLines + invertedLines
  }
  let matches = candidates.filter {
    panelContains($0.box.midX, clickPanel) && (
      $0.text == match || (target == "Filter by name" && $0.text.hasSuffix("ter by name"))
      || (target == "Find job by ID" && $0.text.hasSuffix("job by ID")))
  }
  let preferred = command == "click-first" ? matches.first
    : (matches.first(where: { $0.match == 2 }) ?? matches.first)
  guard let box = preferred?.box else { exit(3) }
  let x = box.midX * bounds.width - (command == "lookup-field" ? 115 : 0)
  let y = bounds.minY + (1 - box.midY) * bounds.height + (command == "field-below" ? 22 : 0)
  let point = CGPoint(x: bounds.minX + x, y: y)
  if ProcessInfo.processInfo.environment["DESKTOP_INPUT_DEBUG"] != nil {
    FileHandle.standardError.write(Data("Click \(target) at \(point), window \(bounds)\n".utf8))
  }
  postMouse([.mouseMoved, .leftMouseDown, .leftMouseUp], at: point)
}
