plugins {
    id("com.android.application") version "9.2.0" apply false
    // Kotlin 2.4.21: matches the Kotlin MCP SDK 0.16.0 build stack.
    // AGP 9.2's built-in Kotlin compiler is 2.2.0 and cannot read
    // 2.4.x library metadata, so the app module applies this plugin
    // with android.builtInKotlin=false (see gradle.properties).
    id("org.jetbrains.kotlin.android") version "2.4.21" apply false
}

tasks.register<Delete>("clean") {
    delete(rootProject.layout.buildDirectory)
}
