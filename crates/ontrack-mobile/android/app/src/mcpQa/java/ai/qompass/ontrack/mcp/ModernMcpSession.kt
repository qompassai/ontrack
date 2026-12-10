@file:OptIn(io.modelcontextprotocol.kotlin.sdk.ExperimentalMcpApi::class)

package ai.qompass.ontrack.mcp

import io.ktor.client.HttpClient
import io.ktor.client.engine.okhttp.OkHttp
import io.ktor.http.HttpHeaders
import io.modelcontextprotocol.kotlin.sdk.client.StreamableHttpClientTransport
import io.modelcontextprotocol.kotlin.sdk.types.CallToolResult
import io.modelcontextprotocol.kotlin.sdk.types.DiscoverResult
import io.modelcontextprotocol.kotlin.sdk.types.JSONRPCError
import io.modelcontextprotocol.kotlin.sdk.types.JSONRPCMessage
import io.modelcontextprotocol.kotlin.sdk.types.JSONRPCRequest
import io.modelcontextprotocol.kotlin.sdk.types.JSONRPCResponse
import io.modelcontextprotocol.kotlin.sdk.types.ListToolsResult
import io.modelcontextprotocol.kotlin.sdk.types.RequestId
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/** A protocol-level MCP failure surfaced to the QA layer. */
class McpSessionException(val code: Int, message: String) : Exception("MCP error $code: $message")

/**
 * A modern-era (2026-07-28) MCP client session, built on the
 * official Kotlin MCP SDK's transport and types.
 *
 * Why this class exists: kotlin-sdk 0.16.0's high-level `Client`
 * still performs the legacy `initialize` handshake (its
 * `LATEST_PROTOCOL_VERSION` is 2025-11-25), which the estate's
 * modern-only servers refuse by design. The SDK's core types and
 * its Streamable HTTP transport are already modern-capable
 * (`DiscoverRequest`/`DiscoverResult` types, request-scoped
 * `_meta`), so this session drives that machinery in the modern
 * order:
 *
 * 1. `server/discover` first contact — no `initialize`, ever.
 * 2. Every request carries `_meta` with the protocol version,
 *    client info, and client capabilities.
 * 3. The transport's protocol-version signal is pinned to
 *    2026-07-28 so the `MCP-Protocol-Version` header matches.
 */
class ModernMcpSession private constructor(
    private val transport: StreamableHttpClientTransport,
) {

    private val pending = ConcurrentHashMap<Long, CompletableDeferred<JSONRPCMessage>>()
    private val ids = AtomicLong(1)

    companion object {
        const val PROTOCOL_VERSION: String = "2026-07-28"
        const val CLIENT_NAME: String = "ontrack-mcp-qa"
        const val CLIENT_VERSION: String = "2.0.0"

        /** A session against the in-process bridge on loopback. */
        fun loopback(port: Int, token: String): ModernMcpSession {
            val transport = StreamableHttpClientTransport(
                client = HttpClient(OkHttp),
                url = "http://127.0.0.1:$port/mcp",
                requestBuilder = {
                    headers.append(HttpHeaders.Authorization, "Bearer $token")
                },
            )
            return ModernMcpSession(transport)
        }
    }

    private fun modernMeta(): JsonObject = buildJsonObject {
        put("io.modelcontextprotocol/protocolVersion", JsonPrimitive(PROTOCOL_VERSION))
        put(
            "io.modelcontextprotocol/clientInfo",
            buildJsonObject {
                put("name", JsonPrimitive(CLIENT_NAME))
                put("version", JsonPrimitive(CLIENT_VERSION))
            },
        )
        put("io.modelcontextprotocol/clientCapabilities", buildJsonObject {})
    }

    private fun idValue(id: RequestId): Long = (id as? RequestId.NumberId)?.value ?: -1L

    /** Install the response correlator and start the transport. */
    suspend fun connect() {
        transport.protocolVersion = PROTOCOL_VERSION
        transport.onMessage { message ->
            when (message) {
                is JSONRPCResponse ->
                    pending.remove(idValue(message.id))?.complete(message)

                is JSONRPCError ->
                    message.id?.let { pending.remove(idValue(it))?.complete(message) }

                else -> Unit
            }
        }
        transport.start()
    }

    suspend fun close() {
        transport.close()
    }

    private suspend fun request(method: String, params: JsonObject): JSONRPCMessage {
        val id = ids.getAndIncrement()
        val deferred = CompletableDeferred<JSONRPCMessage>()
        pending[id] = deferred
        try {
            transport.send(
                JSONRPCRequest(id = RequestId.NumberId(id), method = method, params = params),
            )
            return withTimeout(30_000) { deferred.await() }
        } finally {
            pending.remove(id)
        }
    }

    private fun unwrap(message: JSONRPCMessage): JSONRPCResponse = when (message) {
        is JSONRPCResponse -> message
        is JSONRPCError -> throw McpSessionException(message.error.code, message.error.message)
        else -> throw McpSessionException(-1, "unexpected message type: $message")
    }

    /** Modern first contact: `server/discover`, never `initialize`. */
    suspend fun discover(): DiscoverResult {
        val response = unwrap(
            request("server/discover", buildJsonObject { put("_meta", modernMeta()) }),
        )
        return response.result as? DiscoverResult
            ?: throw McpSessionException(-1, "discover returned ${response.result}")
    }

    /** The server's tool inventory. */
    suspend fun listTools(): ListToolsResult {
        val response = unwrap(
            request("tools/list", buildJsonObject { put("_meta", modernMeta()) }),
        )
        return response.result as? ListToolsResult
            ?: throw McpSessionException(-1, "tools/list returned ${response.result}")
    }

    /** Call one tool with JSON arguments. */
    suspend fun callTool(name: String, arguments: JsonObject): CallToolResult {
        val response = unwrap(
            request(
                "tools/call",
                buildJsonObject {
                    put("_meta", modernMeta())
                    put("name", JsonPrimitive(name))
                    put("arguments", arguments)
                },
            ),
        )
        return response.result as? CallToolResult
            ?: throw McpSessionException(-1, "tools/call returned ${response.result}")
    }
}
