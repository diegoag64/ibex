import IbexNativeABI

struct Inbox: InboxModule {
    let source: MessageBatch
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
    let messages = (0..<4096).map { Message(seq: UInt32($0), body: "Olá\0🚲", score: 0.25, active: true, key: -Int64($0)) }
    let source = try! MessageBatch.build(messages)
    table.initialize(to: InboxSwiftAdapter(Inbox(source: source)).vtable())
}

@_cdecl("fixture_release_swift")
public func swiftRelease(_ table: UnsafeMutablePointer<IbexNativeVTable>) {
    Unmanaged<InboxSwiftAdapter>.fromOpaque(table.pointee.userdata!).release()
}
