// The iOS app (AGL-083, D1, D14): agentLIBRE's client on the iPhone, through
// the bridge on the computer.

import SwiftUI
import UIKit

@main
struct AglApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model = AppModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
        }
        .onChange(of: phase) { _, phase in
            switch phase {
            case .active: Task { await model.resume() }
            case .background: model.suspend()
            default: break
            }
        }
    }
}

/// The watch's link is up as the app starts, in the background too (D3).
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        WatchLink.shared.activate()
        return true
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Group {
            if model.pairing == nil {
                PairingView()
            } else {
                NavigationStack {
                    SessionsView()
                }
            }
        }
        .alert(
            "agl",
            isPresented: Binding(get: { model.alert != nil }, set: { if !$0 { model.alert = nil } }),
            presenting: model.alert
        ) { _ in
            Button("OK") { model.alert = nil }
        } message: { text in
            Text(text)
        }
    }
}
