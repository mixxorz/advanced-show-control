import AppKit
import CoreGraphics
import Foundation
setbuf(stdout,nil)
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let other = NSWindow(contentRect: NSRect(x: 40, y: 500, width: 200, height: 80), styleMask: [.titled], backing: .buffered, defer: false)
other.title = "Focus test"
func wait(_ seconds: Double) {
    let end = Date().addingTimeInterval(seconds)
    while Date() < end {
        if let event = app.nextEvent(matching:.any, until:end, inMode:.default, dequeue:true) {
            app.sendEvent(event)
        }
    }
}
let local = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let log = local.appendingPathComponent("gallery.log")
FileManager.default.createFile(atPath: log.path, contents: nil)
let file = try FileHandle(forWritingTo: log)
let task = Process()
task.executableURL = local.appendingPathComponent("target/debug/native-gallery")
task.standardOutput = file
task.standardError = file
try task.run()
defer { task.terminate() }
wait(6)
func trace() -> String { (try? String(contentsOf: log,encoding:.utf8)) ?? "" }
func check(_ count: Int) {
    print(trace().suffix(700))
    precondition(trace().components(separatedBy: "GO_DISPATCH").count == count+1)
    precondition(trace().components(separatedBy: "GO_DISPATCH 44444444-4444-4444-8444-444444444444").count == count+1)
}
let pid = task.processIdentifier
if let gallery = NSRunningApplication(processIdentifier:pid) { gallery.activate(options:.activateIgnoringOtherApps) }
wait(1)
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],kCGNullWindowID) as! [[String:Any]]
let info = windows.first { ($0["kCGWindowOwnerPID"] as? Int32)==pid && ($0["kCGWindowLayer"] as? Int)==0 }!
let rect = CGRect(dictionaryRepresentation: info["kCGWindowBounds"] as! CFDictionary)!
print("Gallery bounds",rect,"screen",NSScreen.main!.frame,"work area",NSScreen.main!.visibleFrame,"pid",pid)
let point = CGPoint(x: rect.minX+64, y: rect.maxY-40)
func click() {
    for kind in [CGEventType.mouseMoved,.leftMouseDown,.leftMouseUp] {
        let event = CGEvent(mouseEventSource: nil, mouseType: kind,mouseCursorPosition: point,mouseButton:.left)!
        event.setIntegerValueField(.mouseEventClickState,value:1)
        event.post(tap:.cghidEventTap)
        wait(0.1)
    }
    wait(1)
    print("Click",point,"frontmost",NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0,trace().suffix(700))
    precondition(NSWorkspace.shared.frontmostApplication?.processIdentifier==pid)
}
func space() {
    for down in [true,false] {
        CGEvent(keyboardEventSource: nil,virtualKey:49,keyDown:down)!.post(tap:.cghidEventTap)
    }
    wait(0.8)
}
func switchAway() {
    other.makeKeyAndOrderFront(nil)
    app.activate(ignoringOtherApps:true)
    wait(1)
    precondition(NSWorkspace.shared.frontmostApplication?.processIdentifier==ProcessInfo.processInfo.processIdentifier)
    precondition(trace().contains("ACTIVE false"))
}
switchAway()
if CGPreflightPostEventAccess() {
    space()
    check(0)
    click()
    check(0)
    click()
    check(1)
    switchAway()
    click()
    check(1)
    space()
    check(2)
} else {
    print("Hosted macOS did not grant event posting. OS activation tested only.")
    check(0)
}
