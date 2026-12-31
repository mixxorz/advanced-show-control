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
let point = CGPoint(x: rect.minX+52, y: rect.maxY-40)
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
func thumb() -> Double? {
    guard CGPreflightScreenCaptureAccess() else {print("No screen capture access");return nil}
    let file = local.appendingPathComponent("asc-only.png")
    let w = (info[kCGWindowNumber as String] as! NSNumber).intValue
    let process=Process()
    process.executableURL=URL(fileURLWithPath:"/usr/sbin/screencapture")
    process.arguments=["-x","-o","-l",String(w),file.path]
    try? process.run()
    process.waitUntilExit()
    guard process.terminationStatus == 0, let data = try? Data(contentsOf:file), let image = NSBitmapImageRep(data:data) else { return nil }
    let scale = Double(image.pixelsWide)/rect.width
    let x = image.pixelsWide - Int(20*scale)
    let y = image.pixelsHigh - Int(445*scale)
    guard let color=image.colorAt(x:x,y:y)?.usingColorSpace(NSColorSpace.sRGB) else {return nil}
    print("Scrollbar RGB",color.redComponent,color.greenComponent,color.blueComponent)
    return color.redComponent
}
let focused=thumb()
switchAway()
let dimmed=thumb()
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
    if let focused=focused, let dimmed=dimmed, let returned=thumb() {
        precondition(focused > 0.15 && dimmed > 0 && dimmed < focused && abs(focused-returned)<0.02)
    }
} else {
    print("Hosted macOS did not grant event posting. OS activation tested only.")
    check(0)
}
