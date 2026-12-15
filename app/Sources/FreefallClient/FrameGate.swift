import CoreGraphics
import Foundation

/// Cheap change detection for screen frames: a 32 x 20 luma grid per frame;
/// a frame counts as changed when any cell moves by more than `threshold`.
/// Returns the changed region in frame pixels. Pure, unit tested.
public struct FrameGate {
    public static let cols = 32, rows = 20
    public var threshold: Int
    public private(set) var last: [UInt8]?

    public init(threshold: Int = 6) { self.threshold = threshold }

    /// Sample a luma grid from 32-bit BGRA (or RGBA) pixels.
    public static func grid(bytes: UnsafeRawPointer, width: Int, height: Int, bytesPerRow: Int) -> [UInt8] {
        var out = [UInt8](repeating: 0, count: cols * rows)
        let p = bytes.assumingMemoryBound(to: UInt8.self)
        for r in 0..<rows {
            for c in 0..<cols {
                // average a 2x2 sample inside each cell
                var sum = 0
                for dy in 0..<2 {
                    for dx in 0..<2 {
                        let x = min(width - 1, (c * width / cols) + dx * max(1, width / cols / 2))
                        let y = min(height - 1, (r * height / rows) + dy * max(1, height / rows / 2))
                        let o = y * bytesPerRow + x * 4
                        sum += (Int(p[o]) * 29 + Int(p[o + 1]) * 150 + Int(p[o + 2]) * 77) >> 8
                    }
                }
                out[r * cols + c] = UInt8(sum / 4)
            }
        }
        return out
    }

    /// Feed a grid; returns nil when unchanged, else the changed rect
    /// `[x, y, w, h]` in a `width` x `height` frame.
    public mutating func feed(_ grid: [UInt8], width: Int, height: Int) -> [Int]? {
        defer { last = grid }
        guard let prev = last, prev.count == grid.count else { return [0, 0, width, height] }
        var minC = Int.max, minR = Int.max, maxC = -1, maxR = -1
        for i in 0..<grid.count where abs(Int(grid[i]) - Int(prev[i])) > threshold {
            let r = i / Self.cols, c = i % Self.cols
            minC = min(minC, c); maxC = max(maxC, c); minR = min(minR, r); maxR = max(maxR, r)
        }
        guard maxC >= 0 else { return nil }
        let cw = Double(width) / Double(Self.cols), rh = Double(height) / Double(Self.rows)
        let x = Int(Double(minC) * cw), y = Int(Double(minR) * rh)
        return [x, y, Int(Double(maxC + 1) * cw) - x, Int(Double(maxR + 1) * rh) - y]
    }

    public mutating func reset() { last = nil }
}
