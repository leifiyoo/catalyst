# CatalystAnalytics

CatalystAnalytics records player activity, TPS, memory, and server events. [Catalyst](../README.md) reads the results from `plugins/CatalystAnalytics/data/analytics.json`. The plugin does not start an HTTP API.

## Compatibility

- Catalyst installs the bundled JAR on **Paper** and **Purpur**. Vanilla, Fabric, Forge, and NeoForge servers do not load this Bukkit plugin.
- The plugin needs **Java 17 or newer**, even though the Bukkit descriptor uses API version 1.13. Older server installations using Java 8, 11, or 16 cannot load it. Use [the Java version recommended for your Paper release](https://docs.papermc.io/paper/getting-started/#requirements).
- Client brands such as Vanilla, Fabric, Forge, or Lunar are recorded when the server receives that information. A brand is client-reported, not a verified identity. When ViaVersion runs on the same server, Analytics uses its reported Java protocol version; otherwise the displayed version falls back to the server's version.
- Geyser/Floodgate can bridge Bedrock clients to a Java server, but CatalystAnalytics does not identify their Bedrock version separately. The plugin does not allow clients from otherwise incompatible versions to connect.

## Use in Catalyst

Enable Analytics for a Paper or Purpur server and start it. Catalyst copies the bundled JAR into the server's `plugins/` folder. Open **Analytics** once the server is running; no API port or key is needed.

The plugin saves to JSON every 30 seconds by default and retains detailed history for 30 days. Change collection intervals and tracking in `plugins/CatalystAnalytics/config.yml`. IP geolocation is off unless enabled. See [the default configuration](src/main/resources/config.yml).

## Build and bundle

Install JDK 25 to compile against the current Spigot API. The Gradle check also compiles against the legacy Bukkit API, and the built JAR targets Java 17.

```powershell
cd catalyst-plugin
.\gradlew.bat check jar
Copy-Item build/libs/CatalystAnalytics.jar ../resources/plugins/CatalystAnalytics.jar
```

On Linux or macOS, use `./gradlew check jar` and `cp` instead. Rebuild the desktop app after replacing the bundled JAR.
