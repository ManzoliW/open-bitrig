import SwiftUI

// One layout that follows the screen it is on, which is what a foldable
// needs: folded (iPhone Duo's outer display, or any iPhone) the width is
// compact and the list pushes to its detail; unfolded (the inner display,
// or an iPad) the width is regular and both show side by side. Only APIs
// from iOS 17 are used, so this builds with today's Xcode and runs as is on
// iPhone Duo; no fold-specific API is needed for the layout to follow.

struct Place: Identifiable, Hashable {
    let id: Int
    let name: String
    let note: String
    let symbol: String
    let tint: Color
}

let places: [Place] = [
    Place(id: 1, name: "Harbour", note: "Boats, gulls and the morning ferry.", symbol: "ferry", tint: .blue),
    Place(id: 2, name: "Old town", note: "Narrow streets that all lead to the square.", symbol: "building.columns", tint: .orange),
    Place(id: 3, name: "Botanic garden", note: "Glasshouses, and a cactus older than the city.", symbol: "leaf", tint: .green),
    Place(id: 4, name: "Observatory", note: "Open on clear nights; bring a jacket.", symbol: "moon.stars", tint: .indigo),
    Place(id: 5, name: "Market", note: "Fruit in the morning, food stalls at night.", symbol: "basket", tint: .pink),
]

struct ContentView: View {
    @Environment(\.horizontalSizeClass) private var width
    @State private var selected: Place.ID? = places.first?.id

    var body: some View {
        // NavigationSplitView collapses to a single stack when the width is
        // compact and shows both columns when it is regular.
        NavigationSplitView {
            List(places, selection: $selected) { place in
                Label(place.name, systemImage: place.symbol)
                    .foregroundStyle(place.tint)
                    .tag(place.id)
            }
            .navigationTitle("Places")
            .safeAreaInset(edge: .bottom) { LayoutBadge() }
        } detail: {
            if let place = places.first(where: { $0.id == selected }) {
                PlaceDetail(place: place)
            } else {
                ContentUnavailableView("Pick a place", systemImage: "hand.point.left")
            }
        }
        .onChange(of: width, initial: true) { _, now in
            // In `rig run`'s log: one line per fold or unfold.
            print("layout: \(now == .regular ? "two panes (unfolded)" : "one pane (folded)")")
        }
    }
}

struct PlaceDetail: View {
    let place: Place

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: place.symbol)
                .font(.system(size: 72))
                .foregroundStyle(place.tint)
            Text(place.name)
                .font(.largeTitle.bold())
            Text(place.note)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
        .padding()
        .navigationTitle(place.name)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
    }
}

/// Shows which layout is on screen and the window's size, so a screenshot
/// says whether the app saw the folded or the unfolded display.
struct LayoutBadge: View {
    @Environment(\.horizontalSizeClass) private var width

    var body: some View {
        GeometryReader { geo in
            Text("\(width == .regular ? "Unfolded · two panes" : "Folded · one pane") · \(Int(geo.size.width))pt")
                .font(.footnote.monospaced())
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity)
        }
        .frame(height: 28)
    }
}

#Preview("Folded") {
    ContentView()
        .environment(\.horizontalSizeClass, .compact)
}

#Preview("Unfolded") {
    ContentView()
        .environment(\.horizontalSizeClass, .regular)
}
