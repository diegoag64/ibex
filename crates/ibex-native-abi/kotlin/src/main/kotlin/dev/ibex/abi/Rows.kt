// @ref LLP 0011.000#ownership — no native buffer or slice escapes its owner's monitor.
package dev.ibex.abi

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.MalformedInputException

internal object NativePages {
    @JvmStatic external fun view(ptr: Long, kind: Int): ByteBuffer
    @JvmStatic external fun push(out: Long, kind: Int, ptr: Long)
    @JvmStatic external fun handle(out: Long, id: Int, generation: Int, tag: Int, epoch: Int)
    @JvmStatic external fun write(out: Long, data: ByteArray, attachment: Boolean)
    @JvmStatic external fun pack(layout: Long, stride: Int, rows: ByteArray, pool: ByteArray, used: Int): Long
    @JvmStatic external fun retain(ptr: Long): Long
    @JvmStatic external fun release(ptr: Long)
}

class IbexRowBuilder(count: Int, private val stride: Int) {
    private val rows: ByteBuffer
    private var pool = ByteArray(0)
    private var used = 0
    private val room: Int
    init {
        val budget = (16 shl 20) - 64
        require(stride in 1..budget && count in 0..budget / (24 + stride))
        rows = ByteBuffer.allocate(count * stride).order(ByteOrder.LITTLE_ENDIAN)
        room = budget - count * (24 + stride)
    }
    fun put(at: Int, x: UInt) { rows.putInt(at, x.toInt()) }
    fun put(at: Int, x: Double) { rows.putDouble(at, x) }
    fun put(at: Int, x: Long) { rows.putLong(at, x) }
    fun put(at: Int, x: Boolean) { rows.putInt(at, if (x) 1 else 0) }
    private fun grow(end: Int) {
        require(end <= room)
        val capacity = maxOf(256, rows.capacity() / stride * 8, pool.size * 2)
        pool = pool.copyOf(minOf(room, maxOf(capacity, end)))
    }

    // @ref LLP 0011.000#wire-and-layout — write standard UTF-8 directly into the
    // bounded pool. Reserve a whole code point before crossing a growth boundary.
    fun put(at: Int, x: String) {
        require(x.length <= room - used)
        var end = used
        if (end + x.length > pool.size) grow(end + x.length)
        var i = 0
        while (i < x.length) {
            val cp = x.codePointAt(i)
            i += Character.charCount(cp)
            val width = when {
                cp < 0x80 -> 1
                cp < 0x800 -> 2
                cp in 0xd800..0xdfff -> throw MalformedInputException(1)
                cp < 0x10000 -> 3
                else -> 4
            }
            if (end + width > pool.size) grow(end + width)
            pool[end++] = when (width) {
                1 -> cp
                2 -> 0xc0 or (cp shr 6)
                3 -> 0xe0 or (cp shr 12)
                else -> 0xf0 or (cp shr 18)
            }.toByte()
            if (width == 4) pool[end++] = (0x80 or ((cp shr 12) and 63)).toByte()
            if (width >= 3) pool[end++] = (0x80 or ((cp shr 6) and 63)).toByte()
            if (width >= 2) pool[end++] = (0x80 or (cp and 63)).toByte()
        }
        rows.putInt(at, used)
        rows.putInt(at + 4, end - used)
        used = end
    }
    fun finish(layout: Long): IbexSlab =
        IbexSlab.own(NativePages.pack(layout, stride, rows.array(), pool, used))
}

/** Built pages are owned until close or return from a module. Arguments are call-scoped. */
class IbexSlab private constructor(private val ptr: Long, private val owned: Boolean) : AutoCloseable {
    private var data: ByteBuffer? = NativePages.view(ptr, 1).asReadOnlyBuffer().order(ByteOrder.LITTLE_ENDIAN)
    private fun live() = checkNotNull(data) { "closed page" }
    val count: Int @Synchronized get() = live().getInt(24)
    @Synchronized fun requireLayout(layout: Long, stride: Int) {
        val b = live()
        require(b.getLong(8) == layout && b.getInt(28) == stride && b.getInt(32) in 0..1)
    }
    @Synchronized fun retained() = own(NativePages.retain(livePtr()))
    private fun livePtr(): Long { live(); return ptr }
    @Synchronized internal fun push(out: Long) = NativePages.push(out, 1, livePtr())
    @Synchronized override fun close() {
        if (data == null) return
        data = null
        if (owned) NativePages.release(ptr)
    }

    private fun field(i: Int, offset: Int, size: Int): Int {
        val b = live()
        val stride = b.getInt(28)
        require(i in 0 until b.getInt(24) && offset in 0..stride - size)
        return b.getInt(40) + i * stride + offset
    }
    @Synchronized fun readUInt(i: Int, offset: Int) = live().getInt(field(i, offset, 4)).toUInt()
    @Synchronized fun readLong(i: Int, offset: Int) = live().getLong(field(i, offset, 8))
    @Synchronized fun readDouble(i: Int, offset: Int) = live().getDouble(field(i, offset, 8))
    @Synchronized fun readBoolean(i: Int, offset: Int) = live().getInt(field(i, offset, 4)) != 0
    @Synchronized fun readString(i: Int, offset: Int): String {
        val b = live()
        val at = field(i, offset, 8)
        val off = b.getInt(at)
        val n = b.getInt(at + 4)
        val pool = b.getInt(44)
        val bytes = b.getInt(48)
        require(off in 0..bytes && n in 0..bytes - off)
        fun boundary(p: Int) = p == bytes || (b.get(pool + p).toInt() and 192) != 128
        require(boundary(off) && boundary(off + n))
        val copy = ByteArray(n)
        val src = b.duplicate()
        src.position(pool + off)
        src.get(copy)
        return copy.decodeToString(throwOnInvalidSequence = true)
    }
    companion object {
        internal fun borrow(ptr: Long) = IbexSlab(ptr, false)
        internal fun own(ptr: Long): IbexSlab {
            require(ptr != 0L) { "page publication failed" }
            try { return IbexSlab(ptr, true) }
            catch (e: Throwable) { NativePages.release(ptr); throw e }
        }
    }
}
