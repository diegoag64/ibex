// @ref LLP 0011.000#ownership — ARC owns the immutable allocation during every load.
import CIbexNativeABI
import Foundation

@usableFromInline internal let invalid = IbexWireError.custom(code: "InvalidPage", message: "Invalid IBSL layout, size or field")

public struct IbexRowBuilder {
    private var rows: [UInt8]
    private var pool: [UInt8] = []
    private let stride: Int
    private let room: Int

    public init(count: Int, stride: Int) throws {
        room = try IbexRowWriter.poolLimit(count: count, stride: stride)
        rows = [UInt8](repeating: 0, count: count * stride)
        self.stride = stride
    }

    private mutating func store<T: FixedWidthInteger>(_ x: T, _ offset: Int) throws {
        guard offset >= 0, offset <= rows.count - MemoryLayout<T>.size else { throw invalid }
        rows.withUnsafeMutableBytes { $0.storeBytes(of: x.littleEndian, toByteOffset: offset, as: T.self) }
    }

    public mutating func put(_ x: UInt32, at offset: Int) throws { try store(x, offset) }
    public mutating func put(_ x: Int64, at offset: Int) throws { try store(x, offset) }
    public mutating func put(_ x: Double, at offset: Int) throws { try store(x.bitPattern, offset) }
    public mutating func put(_ x: Bool, at offset: Int) throws { try store(UInt32(x ? 1 : 0), offset) }

    public mutating func put(_ x: String, at offset: Int) throws {
        let len = x.utf8.count
        guard len <= room - pool.count else { throw invalid }
        try store(UInt32(pool.count), offset)
        try store(UInt32(len), offset + 4)
        pool.append(contentsOf: x.utf8)
    }

    public func finish(layout: UInt64) throws -> IbexOpaqueSlab {
        let ptr = rows.withUnsafeBufferPointer { r in
            pool.withUnsafeBufferPointer { p in
                ibex_rows_pack(layout, UInt32(stride), r.baseAddress, r.count, p.baseAddress, p.count)
            }
        }
        guard let ptr else { throw invalid }
        defer { ibex_slab_release(ptr) }
        return IbexOpaqueSlab(retaining: ptr)
    }
}

public struct IbexRows: Sendable {
    public let owner: IbexOpaqueSlab
    public let count: Int
    private let stride: Int
    private let start: Int
    private let pool: Int
    private let bytes: Int

    public init(_ owner: IbexOpaqueSlab, layout: UInt64, stride: Int) throws {
        guard owner.byteCount >= 64, let raw = ibex_slab_bytes_ptr(owner.raw) else { throw invalid }
        let ptr = UnsafeRawPointer(raw)
        func word(_ i: Int) -> Int { Int(UInt32(littleEndian: ptr.loadUnaligned(fromByteOffset: i, as: UInt32.self))) }
        // The Rust handle already validates the header, section bounds and UTF-8 pool.
        guard UInt64(littleEndian: ptr.loadUnaligned(fromByteOffset: 8, as: UInt64.self)) == layout,
              word(28) == stride, word(32) <= 1 else { throw invalid }
        self.owner = owner
        self.stride = stride
        count = word(24)
        start = word(40)
        pool = word(44)
        bytes = word(48)
    }

    private func load<T: FixedWidthInteger>(_ i: Int, _ offset: Int) throws -> T {
        guard i >= 0, i < count, offset >= 0, offset <= stride - MemoryLayout<T>.size else { throw invalid }
        return withExtendedLifetime(owner) {
            let raw = UnsafeRawPointer(ibex_slab_bytes_ptr(owner.raw)!)
            return T(littleEndian: raw.loadUnaligned(fromByteOffset: start + i * stride + offset, as: T.self))
        }
    }

    public func readUInt32(_ i: Int, _ offset: Int) throws -> UInt32 { try load(i, offset) }
    public func readInt64(_ i: Int, _ offset: Int) throws -> Int64 { try load(i, offset) }
    public func readDouble(_ i: Int, _ offset: Int) throws -> Double { Double(bitPattern: try load(i, offset)) }
    public func readBool(_ i: Int, _ offset: Int) throws -> Bool { try readUInt32(i, offset) != 0 }
    public func readString(_ i: Int, _ offset: Int) throws -> String {
        let p = Int(try readUInt32(i, offset))
        let n = Int(try readUInt32(i, offset + 4))
        guard p <= bytes, n <= bytes - p else { throw invalid }
        return try withExtendedLifetime(owner) {
            let base = ibex_slab_bytes_ptr(owner.raw)! + pool
            guard (p == bytes || base[p] & 192 != 128),
                  (p+n == bytes || base[p+n] & 192 != 128) else { throw invalid }
            return String(decoding: UnsafeBufferPointer(start: base+p, count: n), as: UTF8.self)
        }
    }
}

// @ref LLP 0011.002#assessment — own one staging allocation and seal a separate immutable copy.
public final class IbexRowWriter {
    @usableFromInline internal let rows: UnsafeMutableRawBufferPointer
    @usableFromInline internal let pool: UnsafeMutableBufferPointer<UInt8>
    @usableFromInline internal let cursor = UnsafeMutablePointer<Int>.allocate(capacity: 1)
    private let storage: UnsafeMutableBufferPointer<UInt8>

    private init(rowBytes: Int, poolBytes: Int) {
        let buffer = UnsafeMutableBufferPointer<UInt8>.allocate(capacity: rowBytes + poolBytes)
        buffer.initialize(repeating: 0)
        cursor.initialize(to: 0)
        storage = buffer
        rows = .init(start: buffer.baseAddress, count: rowBytes)
        pool = .init(rebasing: buffer[rowBytes...])
    }

    deinit {
        cursor.deallocate()
        storage.deallocate()
    }

    @inlinable internal func store<T: FixedWidthInteger>(_ x: T, _ offset: Int) throws {
        guard offset >= 0, offset <= rows.count - MemoryLayout<T>.size else { throw invalid }
        rows.storeBytes(of: x.littleEndian, toByteOffset: offset, as: T.self)
    }
    @inlinable public func put(_ x: UInt32, at offset: Int) throws { try store(x, offset) }
    @inlinable public func put(_ x: Int64, at offset: Int) throws { try store(x, offset) }
    @inlinable public func put(_ x: Double, at offset: Int) throws { try store(x.bitPattern, offset) }
    @inlinable public func put(_ x: Bool, at offset: Int) throws { try store(UInt32(x ? 1 : 0), offset) }

    @inlinable public func put(_ x: String, at offset: Int) throws {
        let used = cursor.pointee
        let n = x.utf8.count
        guard n <= pool.count - used else { throw invalid }
        try store(UInt32(used), offset)
        try store(UInt32(n), offset + 4)
        if n > 0 {
            let dest = pool.baseAddress! + used
            if x.utf8.withContiguousStorageIfAvailable({ src in
                dest.update(from: src.baseAddress!, count: n)
            }) == nil {
                for (i, b) in x.utf8.enumerated() { dest[i] = b }
            }
        }
        cursor.pointee = used + n
    }

    /// Check the directory and fixed row budget before examining variable fields.
    public static func poolLimit(count: Int, stride: Int) throws -> Int {
        let budget = (16 << 20) - 64
        guard stride > 0, stride <= budget, count >= 0, count <= budget / (24 + stride) else { throw invalid }
        return budget - count * (24 + stride)
    }

    public static func build(layout: UInt64, stride: Int, count: Int, poolBytes: Int,
                             fill: (IbexRowWriter) throws -> Void) throws -> IbexOpaqueSlab {
        let limit = try poolLimit(count: count, stride: stride)
        guard poolBytes >= 0, poolBytes <= limit else { throw invalid }
        let writer = IbexRowWriter(rowBytes: count * stride, poolBytes: poolBytes)
        try fill(writer)
        guard writer.cursor.pointee == poolBytes else { throw invalid }
        let ptr = withExtendedLifetime(writer) {
            ibex_rows_pack(layout, UInt32(stride), writer.storage.baseAddress, writer.rows.count,
                           writer.pool.baseAddress, poolBytes)
        }
        guard let ptr else { throw invalid }
        defer { ibex_slab_release(ptr) }
        return IbexOpaqueSlab(retaining: ptr)
    }
}
