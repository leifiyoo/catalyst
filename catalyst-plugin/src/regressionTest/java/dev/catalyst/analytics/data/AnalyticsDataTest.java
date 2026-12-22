package dev.catalyst.analytics.data;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import dev.catalyst.analytics.collector.TpsCollectorTest;
import org.bukkit.configuration.file.YamlConfiguration;

import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Comparator;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.logging.Level;
import java.util.logging.Logger;

public class AnalyticsDataTest {
    public static void main(String[] args) throws Exception {
        YamlConfiguration config = new YamlConfiguration();
        try (var reader = new InputStreamReader(
                CatalystAnalyticsPlugin.class.getResourceAsStream("/config.yml"), StandardCharsets.UTF_8)) {
            config.setDefaults(YamlConfiguration.loadConfiguration(reader));
        }
        trackingPrecedence(config);
        TpsCollectorTest.run();

        Path root = Files.createTempDirectory("catalyst-analytics-");
        try {
            snapshotCountryAndMspt(root, config);
            retrySnapshot(root, config);
            readDuringSaves(root, config);
        } finally {
            try (var paths = Files.walk(root)) {
                for (Path path : paths.sorted(Comparator.reverseOrder()).toList()) {
                    Files.delete(path);
                }
            }
        }
    }

    private static void trackingPrecedence(YamlConfiguration config) {
        expect(CatalystAnalyticsPlugin.isTrackingEnabled(config, "track-player-versions", "stats.client-version"),
                "The bundled version tracking default should apply.");
        config.set("stats.client-version", false);
        expect(!CatalystAnalyticsPlugin.isTrackingEnabled(config, "track-player-versions", "stats.client-version"),
                "Explicit legacy settings should override bundled defaults.");
        config.set("tracking.track-player-versions", true);
        expect(CatalystAnalyticsPlugin.isTrackingEnabled(config, "track-player-versions", "stats.client-version"),
                "Explicit modern settings should override legacy settings.");
        expect(!CatalystAnalyticsPlugin.isTrackingEnabled(config, "track-geolocation", "stats.geolocation"),
                "Geolocation should default to disabled.");
    }

    private static void snapshotCountryAndMspt(Path root, YamlConfiguration config) throws IOException {
        Path folder = root.resolve("country");
        Path snapshot = folder.resolve("analytics.json");
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        DataManager.GeoData lookup = new DataManager.GeoData();
        lookup.country = "Germany";
        data.setPlayerGeo("test-player", lookup);
        config.set("stats.geolocation", true);
        data.addMsptSample(1.24);
        data.saveAll();

        JsonObject first = readSnapshot(snapshot);
        expect(player(first).get("country").getAsString().equals("Germany"), "Country should be published.");
        expect(first.getAsJsonObject("overview").get("currentMspt").getAsDouble() == 1.24,
                "Measured MSPT should be published.");

        config.set("tracking.track-geolocation", false);
        DataManager restarted = manager(folder, config);
        restarted.loadAll();
        restarted.saveAll();
        JsonObject second = readSnapshot(snapshot);
        expect(!player(second).has("country"), "Country should be omitted when geolocation is disabled.");
        expect(!second.getAsJsonObject("overview").has("currentMspt") && second.getAsJsonArray("mspt").isEmpty(),
                "Saved MSPT should stay hidden until the running server provides a measurement.");
    }

    private static void retrySnapshot(Path root, YamlConfiguration config) throws IOException {
        Path folder = root.resolve("retry");
        Path snapshot = folder.resolve("analytics.json");
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        data.saveAll();
        String old = Files.readString(snapshot);

        Files.delete(snapshot);
        Files.createDirectory(snapshot);
        Path blocker = snapshot.resolve("previous.json");
        Files.writeString(blocker, old);
        data.recordChat("test-player");
        data.saveAll();
        expect(Files.readString(blocker).equals(old), "A failed replacement should leave the destination intact.");
        Files.delete(blocker);
        Files.delete(snapshot);
        Files.writeString(snapshot, old);

        data.saveAll();
        expect(player(readSnapshot(snapshot)).get("chatMessages").getAsInt() == 1,
                "The next save should retry without a new event.");
        try (var files = Files.list(folder)) {
            expect(files.noneMatch(path -> path.toString().endsWith(".tmp")), "Staging files should be cleaned up.");
        }
    }

    private static void readDuringSaves(Path root, YamlConfiguration config) throws Exception {
        Path folder = root.resolve("polling");
        Path snapshot = folder.resolve("analytics.json");
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        data.saveAll();

        CountDownLatch started = new CountDownLatch(1);
        CountDownLatch finished = new CountDownLatch(1);
        FutureTask<Void> poll = new FutureTask<>(() -> {
            started.countDown();
            do {
                expect(player(readSnapshot(snapshot)).get("name").getAsString().equals("Test"),
                        "A reader should always see a complete snapshot.");
            } while (finished.getCount() != 0);
            return null;
        });
        new Thread(poll).start();
        try {
            started.await();
            for (int i = 0; i < 50; i++) {
                data.recordChat("test-player");
                data.saveAll();
            }
        } finally {
            finished.countDown();
        }
        poll.get();

        data.saveAll();
        expect(player(readSnapshot(snapshot)).get("chatMessages").getAsInt() == 50,
                "The final snapshot should include every event.");
    }

    private static DataManager manager(Path folder, YamlConfiguration config) {
        Logger logger = Logger.getAnonymousLogger();
        logger.setLevel(Level.OFF);
        return new DataManager(folder.toFile(), () -> config, logger);
    }

    private static JsonObject readSnapshot(Path snapshot) throws IOException {
        return JsonParser.parseString(Files.readString(snapshot)).getAsJsonObject();
    }

    private static JsonObject player(JsonObject snapshot) {
        return snapshot.getAsJsonArray("players").get(0).getAsJsonObject();
    }

    private static void expect(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }
}
