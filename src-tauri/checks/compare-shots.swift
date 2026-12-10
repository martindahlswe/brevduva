// After checks/capture-themes.mjs: swiftc -O checks/compare-shots.swift -o /tmp/compare && /tmp/compare <dir>/shots
// For each theme: <theme>-tauri.png and <theme>-electron.png side by side in <theme>-both.png, and how many pixels differ.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let dir = CommandLine.arguments[1]
func load(_ p: String) -> CGImage? {
  guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: p) as CFURL, nil) else { return nil }
  return CGImageSourceCreateImageAtIndex(src, 0, nil)
}
func pixels(_ img: CGImage, _ w: Int, _ h: Int) -> [UInt8] {
  var buf = [UInt8](repeating: 0, count: w * h * 4)
  let ctx = CGContext(data: &buf, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  ctx.draw(img, in: CGRect(x: 0, y: 0, width: w, height: h))
  return buf
}
let themes = (try! FileManager.default.contentsOfDirectory(atPath: dir)).filter { $0.hasSuffix("-tauri.png") }.map { String($0.dropLast(10)) }.sorted()
for t in themes {
  guard let a = load("\(dir)/\(t)-tauri.png"), let b = load("\(dir)/\(t)-electron.png") else { print("\(t): missing"); continue }
  let w = a.width, h = a.height
  let pa = pixels(a, w, h), pb = pixels(b, w, h)
  var differ = 0, total = 0
  for i in stride(from: 0, to: pa.count, by: 4) {
    let d = max(abs(Int(pa[i]) - Int(pb[i])), abs(Int(pa[i+1]) - Int(pb[i+1])), abs(Int(pa[i+2]) - Int(pb[i+2])))
    if d > 24 { differ += 1 }
    total += 1
  }
  // side by side, with a gap
  let gap = 16
  let ctx = CGContext(data: nil, width: w * 2 + gap, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  ctx.setFillColor(CGColor(red: 1, green: 0, blue: 1, alpha: 1)); ctx.fill(CGRect(x: 0, y: 0, width: w * 2 + gap, height: h))
  ctx.draw(a, in: CGRect(x: 0, y: 0, width: w, height: h)); ctx.draw(b, in: CGRect(x: w + gap, y: 0, width: w, height: h))
  let out = CGImageDestinationCreateWithURL(URL(fileURLWithPath: "\(dir)/\(t)-both.png") as CFURL, UTType.png.identifier as CFString, 1, nil)!
  CGImageDestinationAddImage(out, ctx.makeImage()!, nil); CGImageDestinationFinalize(out)
  print(String(format: "%@: %.1f%% of pixels differ", t, 100.0 * Double(differ) / Double(total)))
}
