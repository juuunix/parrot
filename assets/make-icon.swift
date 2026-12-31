// Makes the app icon: swift assets/make-icon.swift
// Fits icon.png (a full-bleed square) to the macOS icon shape: 824 of 1024 in the center, continuous rounded corners, and a shadow. The artwork is not changed.
import AppKit
import SwiftUI

let here = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
guard let art = NSImage(contentsOf: here.appendingPathComponent("icon.png"))?.cgImage(forProposedRect: nil, context: nil, hints: nil) else { fatalError("icon.png가 없어요") }

func picture(_ size: Int) -> Data {
    let c = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let s = CGFloat(size) / 1024
    c.interpolationQuality = .high
    let tile = CGRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = Path(roundedRect: tile, cornerRadius: 185.4 * s, style: .continuous).cgPath
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -12 * s), blur: 28 * s, color: CGColor(gray: 0, alpha: 0.3))
    c.addPath(shape); c.setFillColor(CGColor(gray: 1, alpha: 1)); c.fillPath()
    c.restoreGState()
    c.addPath(shape); c.clip()
    c.draw(art, in: tile)
    return NSBitmapImageRep(cgImage: c.makeImage()!).representation(using: .png, properties: [:])!
}

let set = here.appendingPathComponent("AppIcon.iconset")
try? FileManager.default.removeItem(at: set)
try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
for points in [16, 32, 128, 256, 512] {
    try picture(points).write(to: set.appendingPathComponent("icon_\(points)x\(points).png"))
    try picture(points * 2).write(to: set.appendingPathComponent("icon_\(points)x\(points)@2x.png"))
}
let tool = Process()
tool.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
tool.arguments = ["-c", "icns", set.path, "-o", here.appendingPathComponent("AppIcon.icns").path]
try tool.run(); tool.waitUntilExit()
try FileManager.default.removeItem(at: set)
exit(tool.terminationStatus)
