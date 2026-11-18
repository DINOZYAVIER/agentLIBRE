// The pairing (AGL-083, D10, D21): the camera reads the QR code that
// `agl bridge pair <name>` shows in the terminal.

import SwiftUI
import VisionKit

struct PairingView: View {
    @Environment(AppModel.self) private var model
    @State private var invalid = false

    var body: some View {
        VStack(spacing: 16) {
            Text("Pair with your computer")
                .font(.title2.bold())
            Text("Run agl bridge pair <name> on the computer and point the camera at its QR code.")
                .multilineTextAlignment(.center)
                .foregroundStyle(.secondary)
            if DataScannerViewController.isSupported {
                Scanner { code in
                    invalid = !model.pair(code)
                }
                .clipShape(RoundedRectangle(cornerRadius: 16))
                .frame(maxHeight: 420)
                if invalid {
                    Text("This QR code is not agl's pairing.")
                        .foregroundStyle(.red)
                }
            } else {
                Text("This iPhone cannot read QR codes with its camera.")
                    .foregroundStyle(.red)
            }
        }
        .padding()
    }
}

/// VisionKit's scanner, for QR codes.
struct Scanner: UIViewControllerRepresentable {
    let found: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let found: (String) -> Void
        private var last: String?

        init(found: @escaping (String) -> Void) { self.found = found }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for item in items {
                guard case let .barcode(code) = item, let text = code.payloadStringValue, text != last else {
                    continue
                }
                last = text
                found(text)
            }
        }
    }
}
