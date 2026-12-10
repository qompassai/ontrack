package ai.qompass.ontrack.mcp

/**
 * JNI facade over the in-process MCP server in the Rust cdylib
 * (`ontrack_mobile::mcp_bridge`, cargo feature `mcp`).
 *
 * The native library is the same `libontrack_mobile.so` the
 * NativeActivity loads; these externals exist only when the library
 * was built with the `mcp` feature. Loading or calling without it
 * surfaces as [UnsatisfiedLinkError], which the QA activity reports
 * as a failed check rather than crashing on.
 *
 * Return convention (mirrors the Rust side): start returns the
 * loopback port (> 0) or -1 on failure; stop returns 0 on success;
 * runningPort returns the port or -1 when not running.
 */
object McpBridge {

    private var libraryLoaded: Boolean = false

    /** Load the native library once. Returns false if unavailable. */
    @Synchronized
    fun ensureLibraryLoaded(): Boolean {
        if (libraryLoaded) return true
        return try {
            System.loadLibrary("ontrack_mobile")
            libraryLoaded = true
            true
        } catch (t: Throwable) {
            false
        }
    }

    private external fun nativeStartMcp(token: String): Int
    private external fun nativeStopMcp(): Int
    private external fun nativeRunningPort(): Int

    /** Start the in-process MCP server. Returns the port, or -1. */
    fun start(token: String): Int {
        if (!ensureLibraryLoaded()) return -1
        return try {
            nativeStartMcp(token)
        } catch (t: Throwable) {
            -1
        }
    }

    /** Stop the in-process MCP server. Returns true on success. */
    fun stop(): Boolean {
        if (!ensureLibraryLoaded()) return false
        return try {
            nativeStopMcp() == 0
        } catch (t: Throwable) {
            false
        }
    }

    /** The port the server is listening on, or -1 when stopped. */
    fun runningPort(): Int {
        if (!ensureLibraryLoaded()) return -1
        return try {
            nativeRunningPort()
        } catch (t: Throwable) {
            -1
        }
    }
}
