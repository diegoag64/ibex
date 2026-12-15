import IbexNativeABI

struct Inbox: InboxModule {
    let source: MessageBatch
    func sequence(ctx: IbexCallContextC) -> UInt32 { UInt32(truncatingIfNeeded: ctx.request_id) }
    func increment(ctx: IbexCallContextC, input: UInt32) -> UInt32 { input &+ 1 }
    func messages(ctx: IbexCallContextC) throws -> MessageBatch { source }
    func pack(ctx: IbexCallContextC, input: UInt32) throws -> MessageBatch {
        guard input <= 4096 else { throw IbexWireError.unexpectedEof }
        return try MessageBatch.build((0..<input).map { Message(seq: $0, body: "Olá\0🚲", score: 0.25, active: true, key: -Int64($0)) })
    }
    func forward(ctx: IbexCallContextC, input: MessageBatch) throws -> MessageBatch {
        guard try input.body(at: 80) == "Olá\0🚲", try input.key(at: 80) == -80,
              try input.score(at: 80) == 0.25, try input.active(at: 80), try input.seq(at: 80) == 80
        else { throw IbexWireError.unexpectedEof }
        return input
    }
    func echo(ctx: IbexCallContextC, input: IbexBytes) throws -> IbexBytes {
        precondition(input[0] == 5)
        return input
    }
    func snapshot(ctx: IbexCallContextC, input: IbexBytes) throws -> IbexBytes { input }
}

@_cdecl("fixture_swift_inbox")
public func swiftInbox(_ table: UnsafeMutablePointer<IbexNativeVTable>) {
    try! checkPages()
    let messages = (0..<4096).map { Message(seq: UInt32($0), body: "Olá\0🚲", score: 0.25, active: true, key: -Int64($0)) }
    let source = try! MessageBatch.build(messages)
    table.initialize(to: InboxSwiftAdapter(Inbox(source: source)).vtable())
}

@_cdecl("fixture_release_swift")
public func swiftRelease(_ table: UnsafeMutablePointer<IbexNativeVTable>) {
    Unmanaged<InboxSwiftAdapter>.fromOpaque(table.pointee.userdata!).release()
}

@_cdecl("swift_fill")
public func swiftFill(_ ptr: UnsafeMutablePointer<UInt8>, _ n: Int, _ fail: Int32) -> Int64 {
    var escaped: IbexByteWindow?
    defer { precondition((try? escaped?.count) == nil) }
    do {
        try IbexByteWindow.withUnsafeMutableBytes(ptr, count: n) { bytes in
            escaped = bytes
            try bytes.fill(5)
            if n > 0 {
                let last = try bytes.byte(at: n-1)
                precondition(last == 5)
            }
            if fail != 0 { throw IbexWireError.unexpectedEof }
        }
        return 0
    } catch { return -1 }
}

private func checkPages() throws {
    let empty = try MessageBatch.build([])
    precondition(empty.count == 0)
    let text = ["", "a\0b", "🚲", String(repeating: "ñ", count: 257)]
    let page = try MessageBatch.build(text.enumerated().map {
        Message(seq: UInt32($0.offset), body: $0.element, score: -0.5, active: false, key: -7)
    })
    for (i, expected) in text.enumerated() {
        let actual = try page.body(at: i)
        precondition(actual.utf8.elementsEqual(expected.utf8))
    }
    // Keeping a writer alive can extend only the lifetime of its private staging bytes.
    var held: IbexRowWriter?
    let owner = try IbexRowWriter.build(layout: 1, stride: 8, count: 1, poolBytes: 0) {
        held = $0
        try $0.put(UInt32(42), at: 0)
    }
    try held!.put(UInt32(99), at: 0)
    let sealed = try IbexRows(owner, layout: 1, stride: 8)
    let value = try sealed.readUInt32(0, 0)
    precondition(value == 42)
    func rejects(_ f: () throws -> Void) {
        do { try f(); preconditionFailure("invalid page accepted") } catch {}
    }
    rejects { _ = try IbexRowWriter.poolLimit(count: Int.max, stride: 8) }
    rejects { _ = try IbexRowWriter.build(layout: 1, stride: 8, count: 1, poolBytes: 1) { _ in } }
    rejects {
        _ = try IbexRowWriter.build(layout: 1, stride: 8, count: 1, poolBytes: 3) {
            try $0.put("🚲", at: 0)
        }
    }
    rejects {
        _ = try IbexRowWriter.build(layout: 1, stride: 8, count: 1, poolBytes: 0) {
            try $0.put(Int64(0), at: 1)
        }
    }
}
