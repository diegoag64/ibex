package example

import dev.ibex.abi.*
import kotlinx.coroutines.*
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask

object Inbox : InboxModule {
    init { System.loadLibrary("ibexjni") }
    private val source = MessageBatch.build(List(4096) {
        Message(it.toUInt(), "Olá\u0000🚲", 0.25, true, -it.toLong())
    })
    override fun messages(ctx: IbexCallContext) = source.retained()
    override fun sequence(ctx: IbexCallContext) = ctx.requestId.toUInt()
    override fun increment(ctx: IbexCallContext, input: UInt) = input + 1u
    override fun pack(ctx: IbexCallContext, input: UInt): MessageBatch {
        require(input <= 4096u)
        return MessageBatch.build(List(input.toInt()) {
            Message(it.toUInt(), "Olá\u0000🚲", 0.25, true, -it.toLong())
        })
    }
    override fun forward(ctx: IbexCallContext, input: MessageBatch): MessageBatch {
        check(input.count == 4096 && input.body(80) == "Olá\u0000🚲")
        check(input.seq(80) == 80u && input.key(80) == -80L && input.active(80) && input.score(80) == 0.25)
        return input
    }
    override fun echo(ctx: IbexCallContext, input: IbexBytes): IbexBytes {
        check(input[0].toInt() == 5)
        return input
    }
    override fun snapshot(ctx: IbexCallContext, input: IbexBytes) = input
    @JvmStatic fun adapter(): IbexKotlinModuleAdapter {
        // End a four-byte character one byte past the initial 256-byte pool.
        val bodies = listOf(
            "x".repeat(253) + "🚲", "", "after\u0000🚲",
            "\u007f\u0080\u07ff\u0800\ud7ff\ue000\uffff\ud800\udc00\udbff\udfff"
        )
        MessageBatch.build(bodies.map { Message(0u, it, 0.0, false, 0L) }).use { page ->
            bodies.forEachIndexed { i, body -> check(page.body(i) == body) }
        }
        for (invalid in listOf("x\ud800", "\udc00", "\ud800x")) {
            val failure = runCatching { IbexRowBuilder(1, 8).put(0, invalid) }.exceptionOrNull()
            check(failure is java.nio.charset.MalformedInputException)
        }
        val page = source.retained()
        val started = CountDownLatch(1)
        val reader = FutureTask<Unit> {
            val first = page.seq(80)
            started.countDown()
            check(first == 80u)
            repeat(10000) {
                val value = try { page.seq(80) } catch (_: IllegalStateException) { return@FutureTask }
                check(value == 80u)
            }
        }
        Thread(reader).start()
        check(started.await(5, java.util.concurrent.TimeUnit.SECONDS))
        page.close()
        reader.get()
        check(runCatching { page.seq(0) }.isFailure)
        val adapter = InboxKotlinAdapter(this, CoroutineScope(Dispatchers.Default))
        return object : IbexKotlinModuleAdapter by adapter {
            override fun dispatchSync(opId: Int, ctx: IbexCallContext, input: IbexWireInput): IbexWireOutput {
                if (opId != 99) return adapter.dispatchSync(opId, ctx, input)
                check(input.frames.single().usedElements == 3)
                check(input.frames.single().toByteArray().size == 12)
                check(input.slabs.single().count == 1)
                check(input.handles.single() == IbexHandle(1, 2, 3, 4))
                return IbexWireOutput(input.data, input.bytes, input.slabs, input.frames, input.handles)
            }
        }
    }
    @JvmStatic fun release() = source.close()

private var retained: IbexByteWindow? = null
    @JvmStatic fun fill(buffer: java.nio.ByteBuffer, fail: Int): Long {
        retained?.let { check(runCatching { it.size }.isFailure) }
        retained = null
        return IbexByteWindow.withUnsafeMutableBytes(buffer) { v ->
            if (fail != 0) {
                retained = v
                val offThread = FutureTask { runCatching { v.size }.isFailure }
                Thread(offThread).start()
                if (!offThread.get()) return@withUnsafeMutableBytes 1L
                error("cancel")
            }
            v.fill(5)
            if (v.size > 0) check(v[v.size - 1].toInt() == 5)
            0L
        }
    }
}
