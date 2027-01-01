// Makes the look of the installer window: swift assets/make-dmg-layout.swift
// Turns dmg/background.svg into dmg/background.tiff (the picture), and writes dmg/DS_Store (window size and icon positions). `./dev dist` puts both in the disk image.
// The layout is normally written by Finder, which needs permission to be controlled. Writing the file directly doesn't.
import AppKit
import CoreServices

// The picture is taller than the window, so no gap shows when Finder makes the window taller for its own bars
let width = 640, height = 360, pictureHeight = 480, icon = 128
let app = (x: 170, y: 170), folder = (x: 470, y: 170)
let volume = "Parrot"
let here = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("dmg")

// ── Background ──
guard let art = NSImage(contentsOf: here.appendingPathComponent("background.svg")) else { fatalError("background.svg is missing") }

func picture(_ scale: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width * scale, pixelsHigh: pictureHeight * scale, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!.retagging(with: .sRGB)!
    rep.size = NSSize(width: width, height: pictureHeight)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    art.draw(in: NSRect(x: 0, y: 0, width: width, height: pictureHeight))
    NSGraphicsContext.restoreGraphicsState()
    return rep.tiffRepresentation(using: .lzw, factor: 0)!
}

func run(_ tool: String, _ arguments: [String]) throws {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: tool); p.arguments = arguments; p.standardOutput = FileHandle.nullDevice
    try p.run(); p.waitUntilExit()
    guard p.terminationStatus == 0 else { fatalError("\(tool) failed") }
}

let work = URL(fileURLWithPath: "/private/tmp/parrot-dmg-layout")
let source = work.appendingPathComponent("source/.background"), image = work.appendingPathComponent("layout.dmg")
try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
try FileManager.default.createDirectory(at: here, withIntermediateDirectories: true)
let background = here.appendingPathComponent("background.tiff")
for scale in [1, 2] { try picture(scale).write(to: work.appendingPathComponent("\(scale).tiff")) }
try run("/usr/bin/tiffutil", ["-cathidpicheck", work.appendingPathComponent("1.tiff").path, work.appendingPathComponent("2.tiff").path, "-out", background.path])

// ── A reference to the picture ──
// Finder finds the picture through an alias that names the volume, so make one on a volume with the same name
try FileManager.default.copyItem(at: background, to: source.appendingPathComponent("background.tiff"))
guard !FileManager.default.fileExists(atPath: "/Volumes/\(volume)") else { fatalError("Eject the \(volume) disk image first") }
try run("/usr/bin/hdiutil", ["create", "-quiet", "-volname", volume, "-fs", "HFS+", "-srcfolder", source.deletingLastPathComponent().path, image.path])
try run("/usr/bin/hdiutil", ["attach", "-quiet", "-nobrowse", "-readonly", image.path])
let lib = dlopen("/System/Library/Frameworks/CoreServices.framework/CoreServices", RTLD_NOW)
typealias Make = @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>, UInt32, UnsafeMutablePointer<UnsafeMutablePointer<UnsafeMutableRawPointer?>?>, UnsafeMutablePointer<UInt8>?) -> Int32
typealias Size = @convention(c) (UnsafeMutablePointer<UnsafeMutableRawPointer?>) -> Int
var handle: UnsafeMutablePointer<UnsafeMutableRawPointer?>?
let made = unsafeBitCast(dlsym(lib, "FSNewAliasFromPath"), to: Make.self)(nil, "/Volumes/\(volume)/.background/background.tiff", 0, &handle, nil)
guard made == 0, let handle, let bytes = handle.pointee else { fatalError("Could not make the alias: \(made)") }
let alias = Data(bytes: bytes, count: unsafeBitCast(dlsym(lib, "GetAliasSize"), to: Size.self)(handle))
try run("/usr/bin/hdiutil", ["detach", "-quiet", "/Volumes/\(volume)"])
try FileManager.default.removeItem(at: work)

// ── DS_Store: a buddy allocator holding a B-tree with a single leaf ──
func be(_ n: Int) -> Data { withUnsafeBytes(of: UInt32(n).bigEndian) { Data($0) } }
func blob(_ d: Data) -> Data { Data("blob".utf8) + be(d.count) + d }
func plist(_ d: [String: Any]) throws -> Data { blob(try PropertyListSerialization.data(fromPropertyList: d, format: .binary, options: 0)) }
func place(_ p: (x: Int, y: Int)) -> Data { blob(be(p.x) + be(p.y) + be(0xffffffff) + be(0xffff0000)) }
// The window's height includes its title bar
let records: [(String, String, Data)] = [
    (".", "bwsp", try plist(["WindowBounds": "{{400, 200}, {\(width), \(height + 28)}}", "ShowSidebar": false, "ContainerShowSidebar": false, "ShowToolbar": false,
                             "ShowStatusBar": false, "ShowPathbar": false, "ShowTabView": false])),
    (".", "icvp", try plist(["viewOptionsVersion": 1, "backgroundType": 2, "backgroundImageAlias": alias, "backgroundColorRed": 1.0, "backgroundColorGreen": 1.0,
                             "backgroundColorBlue": 1.0, "gridOffsetX": 0.0, "gridOffsetY": 0.0, "gridSpacing": 100.0, "arrangeBy": "none", "showIconPreview": true,
                             "showItemInfo": false, "labelOnBottom": true, "textSize": 13.0, "iconSize": Double(icon), "scrollPositionX": 0.0, "scrollPositionY": 0.0])),
    (".", "vSrn", Data("long".utf8) + be(1)),
    ("Applications", "Iloc", place(folder)),
    ("Parrot.app", "Iloc", place(app)),
]
var leaf = be(0) + be(records.count)
for (name, id, value) in records { leaf += be(name.utf16.count) + name.data(using: .utf16BigEndian)! + Data(id.utf8) + value }
precondition(leaf.count <= 4096)
// Blocks: the tree's header at 32, the allocator's table at 2048, the leaf at 4096. An address is the offset plus the size as a power of two
var table = be(3) + be(0)
for address in [2048 | 11, 32 | 5, 4096 | 12] + Array(repeating: 0, count: 253) { table += be(address) }
table += be(1) + Data([4]) + Data("DSDB".utf8) + be(1)
for power in 0..<32 { table += (6...10).contains(power) || (13...30).contains(power) ? be(1) + be(1 << power) : be(0) }
var file = Data(count: 4 + 8192)
func put(_ d: Data, at offset: Int) { file.replaceSubrange(4 + offset..<4 + offset + d.count, with: d) }
file.replaceSubrange(0..<4, with: be(1))
put(Data("Bud1".utf8) + be(2048) + be(2048) + be(2048), at: 0)
put(be(2) + be(0) + be(records.count) + be(1) + be(4096), at: 32)
put(table, at: 2048)
put(leaf, at: 4096)
try file.write(to: here.appendingPathComponent("DS_Store"))
