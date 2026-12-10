package ai.qompass.ontrack.mcp

import android.app.Activity
import android.os.Bundle
import android.widget.ScrollView
import android.widget.TextView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.util.UUID

/**
 * The agent-driven QA gate, on-device (mcpQa flavor only — this
 * activity does not exist in the store flavor).
 *
 * Flow: start the in-process MCP server through the JNI bridge,
 * then drive the app's real route-optimization pipeline through
 * the MCP surface — discover (modern era only), tools/list,
 * app_status, and a deterministic optimize_route fixture — and
 * render a PASS/FAIL line per check. Launchable headlessly:
 *
 *   adb shell am start -n ai.qompass.ontrack.mcpqa/ai.qompass.ontrack.mcp.McpQaActivity
 *
 * An optional `token` string extra pins the bearer token (min 16
 * chars); otherwise a random one is generated per run.
 */
class McpQaActivity : Activity() {

    private lateinit var output: TextView
    private val scope = CoroutineScope(Dispatchers.Main)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        output = TextView(this).apply { setPadding(32, 32, 32, 32) }
        setContentView(ScrollView(this).apply { addView(output) })
        val token = intent.getStringExtra(EXTRA_TOKEN)?.takeIf { it.length >= 16 }
            ?: UUID.randomUUID().toString()
        scope.launch { runBattery(token) }
    }

    private fun line(text: String) {
        output.append(text + "\n")
    }

    private fun check(name: String, ok: Boolean, detail: String = "") {
        line((if (ok) "PASS " else "FAIL ") + name + if (!ok && detail.isNotEmpty()) " — $detail" else "")
    }

    private suspend fun runBattery(token: String) {
        line("OnTrack MCP QA gate (modern era 2026-07-28)")
        val port = McpBridge.start(token)
        check("in-process MCP server starts (JNI bridge)", port > 0, "port=$port")
        if (port <= 0) {
            line("QA GATE: FAIL (server unavailable — was the cdylib built with --features mcp?)")
            return
        }
        line("server on 127.0.0.1:$port")
        val session = ModernMcpSession.loopback(port, token)
        try {
            session.connect()

            val discover = session.discover()
            check(
                "discover advertises 2026-07-28 only",
                discover.supportedVersions == listOf("2026-07-28"),
                discover.supportedVersions.toString(),
            )

            val tools = session.listTools().tools.map { it.name }
            check(
                "tool inventory",
                tools == listOf(
                    "app_status", "distance_matrix", "export_route_csv",
                    "geocode_stops", "optimize_route", "parse_stop_file",
                ),
                tools.toString(),
            )

            val status = session.callTool("app_status", buildJsonObject {})
            val statusJson = status.structuredContent?.jsonObject
            check(
                "app_status reports ontrack-mcp",
                statusJson?.get("server_name")?.jsonPrimitive?.content == "ontrack-mcp",
                statusJson.toString(),
            )

            val route = session.callTool("optimize_route", fixtureArguments())
            val routeJson = route.structuredContent?.jsonObject
            val indices = routeJson?.get("ordered_indices")?.jsonArray
                ?.map { it.jsonPrimitive.content.toInt() }
            check(
                "optimize_route visits every stop from the depot",
                indices != null && indices.first() == 0 && indices.sorted() == listOf(0, 1, 2, 3),
                indices.toString(),
            )
            val total = routeJson?.get("total_cost")?.jsonPrimitive?.content?.toDoubleOrNull()
            check(
                "optimize_route cost is three unit legs (~333568 m)",
                total != null && kotlin.math.abs(total - 333567.84) < 100.0,
                total.toString(),
            )
            line("QA GATE: DONE")
        } catch (t: Throwable) {
            check("battery completed", false, t.toString())
            line("QA GATE: FAIL")
        } finally {
            runCatching { session.close() }
            McpBridge.stop()
        }
    }

    /** The same 1°-grid fixture the Rust wire tests and QA script use. */
    private fun fixtureArguments(): JsonObject {
        fun stop(address: String, lat: Double, lng: Double) = buildJsonObject {
            put("address", address)
            put("lat", lat)
            put("lng", lng)
        }
        return buildJsonObject {
            put(
                "stops",
                buildJsonArray {
                    add(stop("Depot", 0.0, 0.0))
                    add(stop("North", 1.0, 0.0))
                    add(stop("East", 0.0, 1.0))
                    add(stop("Corner", 1.0, 1.0))
                },
            )
            put("backend", "haversine")
        }
    }

    companion object {
        const val EXTRA_TOKEN: String = "ai.qompass.ontrack.mcp.TOKEN"
    }
}
