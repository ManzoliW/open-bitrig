import SwiftUI

@main
struct HelloRigApp: App {
    init() {
        // Shows up in `rig run`'s log.
        print("HelloRig started")
    }

    var body: some Scene {
        WindowGroup {
            ContentView()
        }
    }
}
