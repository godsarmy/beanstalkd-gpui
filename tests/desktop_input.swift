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
  if let error { fatalError("\(error)") }
  var items: CFTypeRef?
  AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &items)
  guard let window = (items as? [AXUIElement])?.first else { exit(2) }
  var size = CGSize(width: 820, height: 1000)
  var position = CGPoint(x: 220, y: 70)
  AXUIElementSetAttributeValue(
    window, kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &position)!)
  AXUIElementSetAttributeValue(window, kAXSizeAttribute as CFString, AXValueCreate(.cgSize, &size)!)
  exit(0)
}

if command != "text", NSWorkspace.shared.frontmostApplication?.processIdentifier != pid {
  FileHandle.standardError.write(Data("The test window must be in front.\n".utf8))
  exit(2)
}

if command == "type" {
  for character in CommandLine.arguments[3] {
    let text = Array(String(character).utf16)
    for keyDown in [true, false] {
      let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: keyDown)
      event?.keyboardSetUnicodeString(stringLength: text.count, unicodeString: text)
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

let file = FileManager.default.temporaryDirectory.appendingPathComponent(
  "beanstalkd-ui-\(UUID()).png")
defer { try? FileManager.default.removeItem(at: file) }
let capture = Process()
capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
capture.arguments = ["-x", "-o", "-l", String(id), file.path]
try capture.run()
capture.waitUntilExit()
guard capture.terminationStatus == 0 else { exit(2) }

func recognize(_ image: CIImage) throws -> [(String, CGRect)] {
  let request = VNRecognizeTextRequest()
  request.recognitionLevel = .fast
  request.usesLanguageCorrection = false
  try VNImageRequestHandler(ciImage: image).perform([request])
  return (request.results ?? []).compactMap { result in
    result.topCandidates(1).first.map { ($0.string, result.boundingBox) }
  }
}

guard let image = CIImage(contentsOf: file) else { exit(2) }
let scaled = image.transformed(by: CGAffineTransform(scaleX: 2, y: 2))
  .applyingFilter("CIColorInvert")
let target = CommandLine.arguments.count > 3 ? CommandLine.arguments[3] : ""
let lines = try (recognize(image) + recognize(scaled)).sorted { $0.1.midY > $1.1.midY }
if command == "text" {
  for (text, _) in lines { print(text) }
} else {
  guard
    let (_, box) = lines.first(where: {
      $0.0 == target || (target == "Consume" && $0.0 == "Consurne")
        || (target == "rch tubes" && $0.0.hasSuffix(target))
    })
  else { exit(3) }
  let hover = command == "hover-reservation"
  let x = hover ? box.maxX * bounds.width + 17 : box.midX * bounds.width
  let point = CGPoint(x: bounds.minX + x, y: bounds.minY + (1 - box.midY) * bounds.height)
  let events: [CGEventType] = hover ? [.mouseMoved] : [.mouseMoved, .leftMouseDown, .leftMouseUp]
  for kind in events {
    CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)?
      .post(tap: .cghidEventTap)
    usleep(100000)
  }
}
