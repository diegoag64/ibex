// @ref LLP 0011.001#ownership-experiment — never expose the JNI direct buffer to application code.
package dev.ibex.abi

import java.nio.ByteBuffer

/** A synchronous byte range. Never reenter JS while accessing it. */
class IbexByteWindow private constructor(private var bytes: ByteBuffer?) {
    private val owner = Thread.currentThread()
    private fun live(): ByteBuffer {
        check(Thread.currentThread() === owner)
        return checkNotNull(bytes) { "expired byte window" }
    }

    val size get() = live().capacity()
    operator fun get(i: Int): Byte = live().get(i)
    operator fun set(i: Int, value: Byte) { live().put(i, value) }
    fun fill(value: Byte) {
        val b = live()
        val word = 0x0101010101010101L * (value.toLong() and 255)
        var i = 0
        while (i <= b.capacity() - 8) {
            b.putLong(i, word)
            i += 8
        }
        while (i < b.capacity()) b.put(i++, value)
    }

    companion object {
        /** Trusted JNI glue supplies an exact allocation and keeps it live until return. */
        fun <T> withUnsafeMutableBytes(buffer: ByteBuffer, body: (IbexByteWindow) -> T): T {
            require(buffer.isDirect && !buffer.isReadOnly)
            val window = IbexByteWindow(buffer)
            try {
                return body(window)
            } finally {
                window.bytes = null
            }
        }
    }
}
