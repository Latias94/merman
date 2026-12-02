package io.merman

import java.util.concurrent.atomic.AtomicLong

/**
 * Shared cooperative cancellation and relative-deadline control for one or more operations.
 *
 * [timeoutMs] installs a monotonic deadline relative to construction. Retain the same object
 * on another thread and call [cancel] while synchronous execution is in progress. Cancellation is
 * cooperative, so an opaque host callback may finish before the next native checkpoint.
 *
 * Call [close] or [release] when the control is no longer needed. Release is idempotent and does
 * not invalidate a control clone already acquired by an in-flight native operation.
 */
class MermanOperationControl @JvmOverloads constructor(
    timeoutMs: Long? = null,
) : AutoCloseable {
    private val token = AtomicLong(
        nativeNew(timeoutMs ?: 0L, timeoutMs != null),
    )

    /** Requests cooperative cancellation and is safe to call from another thread. */
    fun cancel() = withToken(::nativeCancel)

    /** Reports whether explicit cancellation was requested on this shared control. */
    fun isCancelled(): Boolean = withToken(::nativeIsCancelled)

    /** Releases the native registry token. Repeated calls are no-ops. */
    fun release() {
        val current = token.getAndSet(0L)
        if (current != 0L) {
            nativeRelease(current)
        }
    }

    override fun close() = release()

    @Suppress("unused")
    protected fun finalize() {
        synchronized(this) { release() }
    }

    /** The finalizer's monitor keeps the control alive until JNI has returned. */
    internal fun <T> withToken(call: (Long) -> T): T = try {
        call(token.get())
    } finally {
        synchronized(this) {}
    }

    private companion object {
        init {
            Merman.ensureNativeReady()
        }

        @JvmStatic
        private external fun nativeNew(timeoutMs: Long, hasTimeoutMs: Boolean): Long

        @JvmStatic
        private external fun nativeCancel(token: Long)

        @JvmStatic
        private external fun nativeIsCancelled(token: Long): Boolean

        @JvmStatic
        private external fun nativeRelease(token: Long)
    }
}
