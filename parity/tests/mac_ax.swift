// The test copy's windows as the Mac's accessibility tree shows them to VoiceOver, printed as JSON in the shape
// uia.ps1 gives on Windows: role, identifier, name, hover text (help), enabled, toggle and selected state, and for
// the terminal its text and the caret's line; and where it is on screen (rect). The suite runs it through Master Control, whose agent may read
// accessibility (`mctl call master exec`).
//
//   mac_ax PID [--press IDENTIFIER|BUTTON NAME] [--find TEXT]
import Cocoa

let roles = ["AXButton": "Button", "AXRadioButton": "TabItem", "AXCheckBox": "CheckBox", "AXTextArea": "Edit", "AXTextField": "Edit",
             "AXStaticText": "Text", "AXRow": "ListItem", "AXCell": "ListItem", "AXMenuItem": "MenuItem"]

func get(_ e: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyAttributeValue(e, name as CFString, &value) == .success ? value : nil
}

func get(_ e: AXUIElement, _ name: String, _ argument: CFTypeRef) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyParameterizedAttributeValue(e, name as CFString, argument, &value) == .success ? value : nil
}

func text(_ e: AXUIElement, _ name: String) -> String { (get(e, name) as? String) ?? "" }

func has(_ e: AXUIElement, _ name: String) -> Bool {
    var names: CFArray?
    return AXUIElementCopyAttributeNames(e, &names) == .success && ((names as? [String])?.contains(name) ?? false)
}

let arguments = CommandLine.arguments
func option(_ name: String) -> String? { arguments.firstIndex(of: name).flatMap { $0 + 1 < arguments.count ? arguments[$0 + 1] : nil } }
guard arguments.count > 1, let pid = Int32(arguments[1]) else { print("{\"error\": \"which process?\"}"); exit(2) }
let wanted = option("--find")

func describe(_ e: AXUIElement, _ depth: Int) -> [String: Any] {
    let role = text(e, "AXRole"), sub = text(e, "AXSubrole")
    var item: [String: Any] = ["depth": depth, "role": roles[role] ?? role, "axRole": role + (sub.isEmpty ? "" : "/" + sub),
                               "enabled": (get(e, "AXEnabled") as? Bool) ?? true]
    let title = text(e, "AXTitle"), label = text(e, "AXDescription")
    item["name"] = label.isEmpty ? (title.isEmpty && role == "AXStaticText" ? text(e, "AXValue") : title) : label
    let identifier = text(e, "AXIdentifier")
    if !identifier.isEmpty { item["identifier"] = identifier }
    for name in ["AXHelp", "AXCustomContent"] where item["help"] == nil {
        let help = text(e, name)
        if !help.isEmpty { item["help"] = help }
    }
    if let number = get(e, "AXValue") as? NSNumber, role == "AXCheckBox" || role == "AXRadioButton" || sub == "AXToggle" || role == "AXButton" {
        item["toggle"] = number.intValue == 0 ? "Off" : "On"
    }
    if let box = get(e, "AXFrame") {
        var rect = CGRect.zero
        AXValueGetValue(box as! AXValue, .cgRect, &rect)
        item["rect"] = [rect.minX, rect.minY, rect.width, rect.height]
    }
    if let selected = get(e, "AXSelected") as? Bool { item["selected"] = selected } else if role == "AXRadioButton", let n = get(e, "AXValue") as? NSNumber { item["selected"] = n.intValue != 0 }
    if sub == "AXSecureTextField" { item["secure"] = true }
    if has(e, "AXNumberOfCharacters"), let whole = get(e, "AXValue") as? String {
        item["text"] = whole
        let caret = (get(e, "AXInsertionPointLineNumber") as? NSNumber)?.intValue
        if let caret, let range = get(e, "AXRangeForLine", NSNumber(value: caret)), let line = get(e, "AXStringForRange", range) as? String {
            item["caretLine"] = line
            if let box = get(e, "AXBoundsForRange", range) {
                var rect = CGRect.zero
                AXValueGetValue(box as! AXValue, .cgRect, &rect)
                item["lineRects"] = rect.width > 0 && rect.height > 0 ? 1 : 0
            }
        }
        if let wanted, let found = (whole as NSString).range(of: wanted, options: .backwards) as NSRange?, found.location != NSNotFound {
            // VoiceOver finds words itself from the text; the same here.
            let words = (whole as NSString).components(separatedBy: .whitespacesAndNewlines)
            item["foundWord"] = words.last { $0.contains(wanted) } ?? ""
        }
    }
    return item
}

var nodes: [(AXUIElement, [String: Any])] = []
func walk(_ e: AXUIElement, _ depth: Int) {
    if nodes.count > 4000 || depth > 60 { return }
    nodes.append((e, describe(e, depth)))
    for child in (get(e, "AXChildren") as? [AXUIElement]) ?? [] where text(child, "AXRole") != "AXMenuBar" { walk(child, depth + 1) }
}

/// The process's windows on a desktop that isn't in use: its accessibility tree leaves them out, though each window
/// still answers when asked for by its own number, as window switchers do.
@_silgen_name("_AXUIElementCreateWithRemoteToken")
func elementWithToken(_ token: CFData) -> Unmanaged<AXUIElement>?

func windowsElsewhere(besides known: [AXUIElement]) -> [AXUIElement] {
    var found: [AXUIElement] = []
    for name in ["AXMainWindow", "AXFocusedWindow"] {
        guard let value = get(app, name), CFGetTypeID(value) == AXUIElementGetTypeID() else { continue }
        let window = value as! AXUIElement
        if !(known + found).contains(where: { CFEqual($0, window) }) { found.append(window) }
    }
    for number in UInt64(0)..<4000 {
        var token = Data()
        withUnsafeBytes(of: pid) { token.append(contentsOf: $0) }
        withUnsafeBytes(of: Int32(0)) { token.append(contentsOf: $0) }
        withUnsafeBytes(of: Int32(0x636f_636f)) { token.append(contentsOf: $0) }
        withUnsafeBytes(of: number) { token.append(contentsOf: $0) }
        guard let element = elementWithToken(token as CFData)?.takeRetainedValue(), text(element, "AXRole") == "AXWindow" else { continue }
        if !(known + found).contains(where: { CFEqual($0, element) }) { found.append(element) }
    }
    return found
}

func walkAll() {
    walk(app, 0)
    for window in windowsElsewhere(besides: nodes.filter { $0.1["role"] as? String == "AXWindow" }.map(\.0)) { walk(window, 1) }
}

let app = AXUIElementCreateApplication(pid)
guard AXIsProcessTrusted() else { print("{\"error\": \"this process may not read accessibility\"}"); exit(0) }
walkAll()
if let press = option("--press") {
    guard let target = (nodes.first(where: { $0.1["identifier"] as? String == press }) ?? nodes.first(where: { $0.1["axRole"] as? String == "AXButton" && $0.1["name"] as? String == press }))?.0 else { print("{\"error\": \"no element \(press)\"}"); exit(0) }
    let result = AXUIElementPerformAction(target, "AXPress" as CFString)
    if result != .success { print("{\"error\": \"pressing \(press): \(result.rawValue)\"}"); exit(0) }
    Thread.sleep(forTimeInterval: 1)
    nodes = []
    walkAll()
}
let data = try! JSONSerialization.data(withJSONObject: nodes.map(\.1), options: [.sortedKeys])
FileHandle.standardOutput.write(data)
