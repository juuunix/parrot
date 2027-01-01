// swift-tools-version:5.9
// The Swift UI, linked with crates/shell (libparrot_shell.a). Built by `./dev app`.
import PackageDescription

let lib = Context.environment["PARROT_SHELL_LIB"] ?? "../.dev/target/debug"
let installed = Context.environment["PARROT_INSTALLED"] != nil

let package = Package(
    name: "Parrot",
    platforms: [.macOS("15.4")],
    targets: [
        .target(name: "CShell", path: "Sources/CShell"),
        .executableTarget(
            name: "Parrot", dependencies: ["CShell"], path: "Sources/Parrot",
            swiftSettings: installed ? [.define("INSTALLED")] : [],
            linkerSettings: [.unsafeFlags(["-L\(lib)"]), .linkedLibrary("parrot_shell"), .linkedFramework("Security")]),
    ]
)
