// @ref LLP 0011.001#ownership-experiment — revoke access on both success and throw.
import Foundation

/// A synchronous, thread-confined borrow of a native producer's output.
public final class IbexByteWindow {
    private let owner = Thread.current
    private var storage: UnsafeMutableBufferPointer<UInt8>?

    private init(_ bytes: UnsafeMutableBufferPointer<UInt8>) {
        storage = bytes
    }

    private func live() throws -> UnsafeMutableBufferPointer<UInt8> {
        guard Thread.current === owner, let storage else {
            throw IbexWireError.custom(code: "InvalidWindow", message: "Byte window outside its scope")
        }
        return storage
    }

    public var count: Int { get throws { try live().count } }

    public func byte(at i: Int) throws -> UInt8 {
        let bytes = try live()
        guard bytes.indices.contains(i) else { throw IbexWireError.unexpectedEof }
        return bytes[i]
    }

    public func put(_ value: UInt8, at i: Int) throws {
        let bytes = try live()
        guard bytes.indices.contains(i) else { throw IbexWireError.unexpectedEof }
        bytes[i] = value
    }

    public func fill(_ value: UInt8) throws {
        let bytes = try live()
        bytes.baseAddress!.update(repeating: value, count: bytes.count)
    }

    /// Entry for trusted glue. Keep the initialized range exclusively borrowed
    /// until this call returns. Do not reenter JS from the callback.
    public static func withUnsafeMutableBytes<R>(_ p: UnsafeMutablePointer<UInt8>, count: Int,
        _ body: (IbexByteWindow) throws -> R) rethrows -> R {
        let window = IbexByteWindow(.init(start: p, count: count))
        defer { window.storage = nil }
        return try body(window)
    }
}
