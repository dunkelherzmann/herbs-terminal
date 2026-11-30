// Adds a desktop to Mission Control for a GUI test run, and removes it again afterwards.
//
//   mac_desktop add          prints {"space": ID, "number": N}: the new desktop, last on the main display
//   mac_desktop remove ID    removes that desktop (its windows go to the one before it)
//   mac_desktop windows PID  prints the desktops each window of that process is on
//
// Mission Control is opened for a moment and its own "Add Desktop" button and "remove desktop" action are pressed
// through accessibility, so the desktop is a real one: it shows in Mission Control and can be switched to and
// watched while the tests run. The caller asks the person at the Mac first (Master Control `take_over`).
import Cocoa

typealias MainConnection = @convention(c) () -> Int32
typealias ManagedSpaces = @convention(c) (Int32) -> Unmanaged<CFArray>?

func skyLight<T>(_ name: String, as: T.Type) -> T {
    let lib = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY)
    guard let f = dlsym(lib, name) else { fail("SkyLight has no \(name)") }
    return unsafeBitCast(f, to: T.self)
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

/// The main display's desktops (and full-screen apps), in Mission Control's order.
func spaces() -> [UInt64] {
    let connection = skyLight("SLSMainConnectionID", as: MainConnection.self)
    let copy = skyLight("SLSCopyManagedDisplaySpaces", as: ManagedSpaces.self)
    guard let displays = copy(connection())?.takeRetainedValue() as? [[String: Any]], let main = displays.first,
          let list = main["Spaces"] as? [[String: Any]] else { fail("couldn't read the desktops") }
    return list.compactMap { ($0["id64"] as? NSNumber)?.uint64Value ?? ($0["ManagedSpaceID"] as? NSNumber)?.uint64Value }
}

func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    AXUIElementCopyAttributeValue(element, name as CFString, &value)
    return value
}

func children(_ element: AXUIElement) -> [AXUIElement] { (attribute(element, "AXChildren") as? [AXUIElement]) ?? [] }

func find(_ element: AXUIElement, identifier: String, depth: Int = 0) -> AXUIElement? {
    if attribute(element, "AXIdentifier") as? String == identifier { return element }
    if depth > 6 { return nil }
    for child in children(element) {
        if let found = find(child, identifier: identifier, depth: depth + 1) { return found }
    }
    return nil
}

/// The processes that may draw Mission Control (WindowManager on recent systems, the Dock before).
func owners() -> [AXUIElement] {
    ["com.apple.WindowManager", "com.apple.dock"].flatMap { NSRunningApplication.runningApplications(withBundleIdentifier: $0) }
        .map { AXUIElementCreateApplication($0.processIdentifier) }
}

func lookFor(_ identifier: String) -> AXUIElement? {
    owners().lazy.compactMap { find($0, identifier: identifier) }.first
}

/// Ways to open or close Mission Control. Which one works varies (from one moment to the next on the same Mac), so
/// each is tried in turn until Mission Control is in the state wanted.
let toggles: [[String]] = [
    ["/usr/bin/open", "-a", "Mission Control"],
    ["/System/Applications/Mission Control.app/Contents/MacOS/Mission Control"],
]

func run(_ argv: [String]) {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: argv[0])
    process.arguments = Array(argv.dropFirst())
    try? process.run()
    process.waitUntilExit()
}

func missionControl(open: Bool) -> Bool {
    for argv in toggles {
        if (lookFor("mc.display") != nil) == open { return true }
        run(argv)
        for _ in 0..<25 {
            if (lookFor("mc.display") != nil) == open { return true }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }
    return (lookFor("mc.display") != nil) == open
}


/// Opens Mission Control and waits for an element of its spaces bar. If it can't be opened, it's left closed.
func spacesBar(_ identifier: String) -> AXUIElement {
    guard AXIsProcessTrusted() else { fail("this helper needs accessibility access") }
    if missionControl(open: true) {
        for _ in 0..<30 {
            if let found = lookFor(identifier) { return found }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }
    _ = missionControl(open: false)
    fail("Mission Control didn't open")
}

func waitFor(_ done: () -> Bool) -> Bool {
    for _ in 0..<40 {
        if done() { return true }
        Thread.sleep(forTimeInterval: 0.1)
    }
    return false
}

let arguments = CommandLine.arguments
switch arguments.dropFirst().first {
case "add":
    let before = spaces()
    let add = spacesBar("mc.spaces.add")
    AXUIElementPerformAction(add, "AXPress" as CFString)
    let added = waitFor { spaces().count > before.count }
    Thread.sleep(forTimeInterval: 0.3)
    _ = missionControl(open: false)
    guard added, let space = spaces().first(where: { !before.contains($0) }) else { fail("Mission Control didn't add a desktop") }
    print("{\"space\": \(space), \"number\": \(spaces().firstIndex(of: space)! + 1)}")
case "remove":
    guard arguments.count > 2, let space = UInt64(arguments[2]) else { fail("usage: mac_desktop remove SPACE") }
    guard let index = spaces().firstIndex(of: space) else { print("{\"removed\": false, \"why\": \"already gone\"}"); exit(0) }
    if index == 0 { fail("won't remove the first desktop") }
    let list = spacesBar("mc.spaces.list")
    let buttons = children(list)
    guard buttons.count == spaces().count else {
        _ = missionControl(open: false)
        fail("Mission Control shows \(buttons.count) desktops, SkyLight \(spaces().count): not sure which to remove")
    }
    AXUIElementPerformAction(buttons[index], "AXRemoveDesktop" as CFString)
    let removed = waitFor { !spaces().contains(space) }
    Thread.sleep(forTimeInterval: 0.3)
    _ = missionControl(open: false)
    print("{\"removed\": \(removed)}")
case "windows":
    // The desktops each of a process's windows is on: proof that a test copy's windows went where they should.
    guard arguments.count > 2, let pid = Int(arguments[2]) else { fail("usage: mac_desktop windows PID") }
    typealias SpacesForWindows = @convention(c) (Int32, Int32, CFArray) -> Unmanaged<CFArray>?
    let connection = skyLight("SLSMainConnectionID", as: MainConnection.self)
    let spacesOf = skyLight("SLSCopySpacesForWindows", as: SpacesForWindows.self)
    let windows = (CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? [])
        .filter { ($0["kCGWindowOwnerPID"] as? Int) == pid && ($0["kCGWindowLayer"] as? Int) == 0 }
        .compactMap { $0["kCGWindowNumber"] as? Int }
    let placed = windows.map { window -> String in
        let on = (spacesOf(connection(), 7, [window] as CFArray)?.takeRetainedValue() as? [NSNumber]) ?? []
        return "\"\(window)\": [\(on.map { $0.stringValue }.joined(separator: ", "))]"
    }
    print("{" + placed.joined(separator: ", ") + "}")
case "list":
    print(spaces())
default:
    fail("usage: mac_desktop add | remove SPACE | list")
}
