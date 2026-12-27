// A window of the tests' own: a price, a button that adds it, and the total.
import AppKit

final class Till: NSObject, NSApplicationDelegate {
    let price = NSTextField(string: "0")
    let total = NSTextField(labelWithString: "Total 0")
    var sum = 0
    var window: NSWindow!

    func applicationDidFinishLaunching(_: Notification) {
        window = NSWindow(contentRect: NSRect(x: 200, y: 300, width: 300, height: 160),
                          styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        window.title = "Shop till"
        price.setAccessibilityLabel("Price")
        price.frame = NSRect(x: 20, y: 110, width: 200, height: 24)
        let add = NSButton(title: "Add", target: self, action: #selector(pay))
        add.frame = NSRect(x: 20, y: 65, width: 100, height: 30)
        total.frame = NSRect(x: 20, y: 20, width: 200, height: 24)
        for v in [price, add, total] { window.contentView!.addSubview(v) }
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(price)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc func pay() {
        // What is still being typed counts too.
        window.makeFirstResponder(nil)
        sum += Int(price.stringValue) ?? 0
        total.stringValue = "Total \(sum)"
        window.makeFirstResponder(price)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let till = Till()
app.delegate = till
app.run()
