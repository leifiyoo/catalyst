package dev.catalyst.analytics.data;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import dev.catalyst.analytics.GeoLocationService;
import dev.catalyst.analytics.collector.TpsCollectorTest;
import dev.catalyst.analytics.listener.ClientBrandListener;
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
        intervalsAndBrands();
        rateLimit();
        historyShrinksDuringSnapshot();

        Path root = Files.createTempDirectory("catalyst-analytics-");
        try {
            snapshotCountryAndMspt(root, config);
            retrySnapshot(root, config);
            readDuringSaves(root, config);
            damagedFileIsKept(root, config);
            sessionsAcrossRestart(root, config);
            addressesExpire(root, config);
            countersFromSeveralThreads(root, config);
            unchangedFilesAreNotRewritten(root, config);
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

    private static void damagedFileIsKept(Path root, YamlConfiguration config) throws IOException {
        Path folder = Files.createDirectories(root.resolve("damaged"));
        // What a server killed in the middle of the old in-place write left behind.
        for (String content : new String[]{"", "{\"test-player\": {\"name\": \"Te"}) {
            Files.writeString(folder.resolve("players.json"), content);
            DataManager data = manager(folder, config);
            data.loadAll();
            data.saveAll();
            expect(Files.readString(folder.resolve("players.json.corrupt")).equals(content),
                    "An unreadable file should be kept before it is replaced.");
        }

        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        data.saveAll();
        Path players = folder.resolve("players.json");
        String saved = Files.readString(players);
        Files.delete(folder.resolve("mspt_history.json"));
        Files.createDirectories(folder.resolve("mspt_history.json/blocker"));
        data.recordChat("test-player");
        data.saveAll();
        Files.delete(folder.resolve("mspt_history.json/blocker"));
        Files.delete(folder.resolve("mspt_history.json"));
        expect(!Files.readString(players).equals(saved), "Files before a failed one should still be saved.");
        try (var files = Files.list(folder)) {
            expect(files.noneMatch(path -> path.toString().endsWith(".tmp")), "Failed saves should clean up.");
        }
    }

    private static void sessionsAcrossRestart(Path root, YamlConfiguration config) throws IOException {
        Path folder = root.resolve("sessions");
        long minute = 60_000_000_000L;
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        DataManager.PlayerData player = data.getPlayer("test-player");
        String joined = player.lastJoin;
        player.countedAt -= minute;
        data.updateOnlinePlaytimes();
        data.updateOnlinePlaytimes();
        expect(player.totalPlayTimeSeconds == 60, "Playtime should be counted once.");
        expect(player.lastJoin.equals(joined), "Counting playtime should not change the join time.");

        player.countedAt -= minute;
        data.close();
        JsonObject stopped = player(readSnapshot(folder.resolve("analytics.json")));
        expect(!stopped.get("online").getAsBoolean(), "Nobody is online after the server stopped.");
        expect(stopped.get("totalPlayTimeSeconds").getAsLong() == 120, "Stopping should count the open session.");
        data.recordLeave("test-player");
        expect(player.totalPlayTimeSeconds == 120, "A second leave should not count again.");

        DataManager reloaded = manager(folder, config);
        reloaded.loadAll();
        reloaded.resumeSession("test-player", "Test");
        player = reloaded.getPlayer("test-player");
        expect(player.online && player.joinCount == 1, "A reload should not count as a join.");

        player.countedAt -= minute;
        reloaded.endSessions();
        expect(!player.online && player.totalPlayTimeSeconds == 180, "Ending sessions should count them.");
        reloaded.resumeSession("test-player", "Test");
        expect(player.online && player.joinCount == 1, "Reloading the settings should not count as a join.");

        config.set("tracking.track-playtime", false);
        player.countedAt -= minute;
        reloaded.updateOnlinePlaytimes();
        config.set("tracking.track-playtime", null);
        expect(player.totalPlayTimeSeconds == 180, "Disabled playtime tracking should count nothing.");
    }

    private static void addressesExpire(Path root, YamlConfiguration config) {
        DataManager data = manager(root.resolve("addresses"), config);
        DataManager.GeoData fresh = new DataManager.GeoData();
        fresh.cachedAt = java.time.Instant.now().getEpochSecond();
        data.cacheGeo("192.0.2.1", fresh);
        data.cacheGeo("192.0.2.2", new DataManager.GeoData());
        config.set("tracking.track-geolocation", true);
        data.cleanupOldData();
        expect(data.getCachedGeo("192.0.2.1") != null && data.getCachedGeo("192.0.2.2") == null,
                "Only expired addresses should be removed.");
        config.set("tracking.track-geolocation", false);
        data.cleanupOldData();
        expect(data.getCachedGeo("192.0.2.1") == null, "Disabling geolocation should remove stored addresses.");
    }

    private static void countersFromSeveralThreads(Path root, YamlConfiguration config) throws Exception {
        Path folder = root.resolve("threads");
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        Thread[] threads = new Thread[4];
        for (int i = 0; i < threads.length; i++) {
            threads[i] = new Thread(() -> {
                for (int n = 0; n < 20_000; n++) {
                    data.recordKill("test-player");
                    data.recordCommand("test-player");
                }
            });
            threads[i].start();
        }
        for (Thread thread : threads) thread.join();
        data.saveAll();
        JsonObject saved = player(readSnapshot(folder.resolve("analytics.json")));
        expect(saved.get("kills").getAsInt() == 80_000 && saved.get("commandsExecuted").getAsInt() == 80_000,
                "Events from several threads should all be counted.");
    }

    private static void unchangedFilesAreNotRewritten(Path root, YamlConfiguration config) throws IOException {
        Path folder = root.resolve("unchanged");
        DataManager data = manager(folder, config);
        data.recordJoin("test-player", "Test");
        data.addTpsSample(20);
        data.saveAll();
        Path history = folder.resolve("tps_history.json");
        Files.writeString(history, "marker");
        data.recordChat("test-player");
        data.saveAll();
        expect(Files.readString(history).equals("marker"), "An unchanged history should not be written again.");
        expect(Files.readString(folder.resolve("players.json")).contains("\"chatMessages\": 1"),
                "Changed players should be written.");
        data.addTpsSample(19);
        data.saveAll();
        expect(Files.readString(history).contains("19.0"), "A new sample should be written.");
    }

    private static void rateLimit() {
        var limiter = new GeoLocationService.RateLimiter();
        long minute = 60_000_000_000L;
        expect(limiter.allow(-5, 2) && limiter.allow(0, 2) && !limiter.allow(1, 2),
                "Only the allowed number of lookups should run per minute.");
        expect(!limiter.allow(minute - 6, 2) && limiter.allow(minute, 2), "The next minute should allow lookups again.");
        expect(!new GeoLocationService.RateLimiter().allow(0, 0), "A limit of zero should allow nothing.");
    }

    private static void intervalsAndBrands() {
        YamlConfiguration config = new YamlConfiguration();
        config.set("zero", 0);
        config.set("negative", -5);
        expect(CatalystAnalyticsPlugin.intervalTicks(config, "zero", 30) == 20, "Zero should mean one second.");
        expect(CatalystAnalyticsPlugin.intervalTicks(config, "negative", 30) == 20, "Negative should mean one second.");
        expect(CatalystAnalyticsPlugin.intervalTicks(config, "missing", 30) == 600, "The default should apply.");
        expect(ClientBrandListener.normalizeBrand("fabric,x").equals("Fabric"), "Known brands should be normalized.");
        expect(ClientBrandListener.normalizeBrand("a\nb" + "c".repeat(100)).equals("ab" + "c".repeat(62)),
                "Unknown brands should be short and printable.");
    }

    private static void historyShrinksDuringSnapshot() {
        // Another thread trims the history right after its size was read.
        var history = new java.util.concurrent.CopyOnWriteArrayList<DataManager.TimestampedValue>() {
            @Override
            public int size() {
                return super.size() + 1;
            }
        };
        history.add(new DataManager.TimestampedValue("now", 20));
        expect(DataManager.latest(history, 100).size() == 1, "A shrinking history should not fail the save.");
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
