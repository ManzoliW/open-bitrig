import SwiftUI

struct ContentView: View {
    @State private var taps = 0

    var body: some View {
        VStack(spacing: 16) {
            Text("Hello, rig!")
                .font(.largeTitle.bold())
            Text("Built on a Mac, driven from anywhere.")
                .foregroundStyle(.secondary)
            Button("Tapped \(taps) times") {
                taps += 1
                print("tapped \(taps) times")
            }
            .buttonStyle(.borderedProminent)
            NameField()
        }
        .padding()
        .frame(minWidth: 320, minHeight: 240)
    }
}

#Preview {
    ContentView()
}

/// A field for `rig fill` and `rig press return` to try.
struct NameField: View {
    @State private var name = ""

    var body: some View {
        TextField("Your name", text: $name)
            .textFieldStyle(.roundedBorder)
            .accessibilityIdentifier("name")
            .onSubmit { print("submitted \(name)") }
        if !name.isEmpty {
            Text("Hello, \(name)!")
        }
    }
}
