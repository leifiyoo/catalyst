plugins {
    java
}

group = "dev.catalyst"
version = "2.2.0"

java {
    toolchain.languageVersion.set(JavaLanguageVersion.of(25))
}

val legacyApi = configurations.create("legacyApi") {
    isCanBeConsumed = false
    isTransitive = false
}

repositories {
    mavenCentral()
    maven("https://hub.spigotmc.org/nexus/content/repositories/snapshots/")
}

dependencies {
    compileOnly("org.spigotmc:spigot-api:26.4.1-R0.1-SNAPSHOT")
    add(legacyApi.name, "org.spigotmc:spigot-api:1.13.2-R0.1-SNAPSHOT")
    implementation("com.google.code.gson:gson:2.15.0")
}

tasks.withType<JavaCompile> {
    options.encoding = "UTF-8"
    options.release.set(17)
}

// Catch references to newer Bukkit APIs before packaging Java 17-compatible bytecode.
val compileLegacyApi = tasks.register<JavaCompile>("compileLegacyApi") {
    source(sourceSets.main.get().allJava)
    classpath = legacyApi + configurations.runtimeClasspath.get()
    javaCompiler.set(javaToolchains.compilerFor(java.toolchain))
    destinationDirectory.set(layout.buildDirectory.dir("classes/java/legacyApi"))
}

val regressionTest = sourceSets.create("regressionTest") {
    compileClasspath += sourceSets.main.get().output
    runtimeClasspath += sourceSets.main.get().output
}

configurations[regressionTest.implementationConfigurationName].extendsFrom(
    configurations.implementation.get(),
    configurations.compileOnly.get(),
)

val analyticsRegressionTests = tasks.register<JavaExec>("analyticsRegressionTests") {
    classpath = regressionTest.runtimeClasspath
    mainClass.set("dev.catalyst.analytics.data.AnalyticsDataTest")
    javaLauncher.set(javaToolchains.launcherFor(java.toolchain))
}

tasks.check {
    dependsOn(compileLegacyApi)
    dependsOn(analyticsRegressionTests)
}

tasks.jar {
    archiveFileName.set("CatalystAnalytics.jar")
    isPreserveFileTimestamps = false
    isReproducibleFileOrder = true

    // Shade Gson into the JAR
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
    duplicatesStrategy = DuplicatesStrategy.EXCLUDE
}

tasks.processResources {
    filesMatching("plugin.yml") {
        expand("version" to version)
    }
}
