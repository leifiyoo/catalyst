package dev.catalyst.analytics.data;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.reflect.TypeToken;
import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import org.bukkit.configuration.file.FileConfiguration;

import java.io.*;
import java.lang.reflect.Type;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.time.Instant;
import java.time.temporal.ChronoUnit;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.LongAdder;
import java.util.function.Consumer;
import java.util.function.Supplier;
import java.util.logging.Level;
import java.util.logging.Logger;

/**
 * Manages all analytics data with JSON file persistence.
 * All collections are thread-safe for async access.
 * Uses batched writes — data is only written to disk periodically, not on every event.
 */
public class DataManager {
    private static final int MAX_HISTORY_SAMPLES = 1440;
    private static final long NANOS_PER_SECOND = 1_000_000_000L;

    private final Supplier<FileConfiguration> config;
    private final Logger logger;
    private final File dataFolder;
    private final Gson gson;

    // --- Player tracking ---
    private final ConcurrentHashMap<String, PlayerData> players = new ConcurrentHashMap<>();
    private final Set<String> uniquePlayers = ConcurrentHashMap.newKeySet();
    private volatile int peakOnline = 0;

    // --- TPS history ---
    private final CopyOnWriteArrayList<TimestampedValue> tpsHistory = new CopyOnWriteArrayList<>();

    // --- MSPT history ---
    private final CopyOnWriteArrayList<TimestampedValue> msptHistory = new CopyOnWriteArrayList<>();
    private volatile Double currentMspt;

    // --- Memory history ---
    private final CopyOnWriteArrayList<TimestampedValue> memoryHistory = new CopyOnWriteArrayList<>();

    // --- Player count timeline ---
    private final CopyOnWriteArrayList<TimestampedValue> playerCountTimeline = new CopyOnWriteArrayList<>();

    // --- Geolocation cache: IP -> GeoData ---
    private final ConcurrentHashMap<String, GeoData> geoCache = new ConcurrentHashMap<>();

    // --- Hourly join counts: hour (0-23) -> count ---
    private final ConcurrentHashMap<Integer, Long> hourlyJoins = new ConcurrentHashMap<>();

    // --- Server start time ---
    private final String serverStartTime = Instant.now().toString();

    // --- Server-wide stats ---
    private final LongAdder totalJoins = new LongAdder();
    private final LongAdder totalChatMessages = new LongAdder();
    private final LongAdder totalCommandsExecuted = new LongAdder();
    private final LongAdder totalBlocksPlaced = new LongAdder();
    private final LongAdder totalBlocksBroken = new LongAdder();
    private final LongAdder totalDeaths = new LongAdder();
    private final LongAdder totalKills = new LongAdder();

    // --- Dirty flag for batched writes ---
    private final AtomicBoolean dirty = new AtomicBoolean(true);
    /** A digest of each file as it was last written. Only used while saving. */
    private final Map<String, byte[]> written = new HashMap<>();

    public DataManager(CatalystAnalyticsPlugin plugin) {
        this(new File(plugin.getDataFolder(), "data"), plugin::getConfig, plugin.getLogger());
    }

    DataManager(File dataFolder, Supplier<FileConfiguration> config, Logger logger) {
        this.dataFolder = dataFolder;
        this.config = config;
        this.logger = logger;
        if (!dataFolder.exists()) {
            dataFolder.mkdirs();
        }
        this.gson = new GsonBuilder().setPrettyPrinting().create();
    }

    // ========== Player Data ==========

    public PlayerData getOrCreatePlayer(String uuid, String name) {
        return players.computeIfAbsent(uuid, k -> {
            PlayerData pd = new PlayerData();
            pd.uuid = uuid;
            pd.name = name;
            pd.firstJoin = Instant.now().toString();
            pd.isNew = true;
            return pd;
        });
    }

    public PlayerData getPlayer(String uuid) {
        return players.get(uuid);
    }

    public Map<String, PlayerData> getAllPlayers() {
        return Collections.unmodifiableMap(players);
    }

    public void recordJoin(String uuid, String name) {
        PlayerData pd = getOrCreatePlayer(uuid, name);
        synchronized (pd) {
            pd.name = name;
            pd.lastJoin = Instant.now().toString();
            pd.joinCount++;
            pd.online = true;
            pd.countedAt = System.nanoTime();
        }
        uniquePlayers.add(uuid);
        totalJoins.increment();

        // Track hourly joins
        int hour = java.time.ZonedDateTime.now(java.time.ZoneOffset.UTC).getHour();
        hourlyJoins.merge(hour, 1L, Long::sum);

        // Update peak
        int currentOnline = (int) players.values().stream().filter(p -> p.online).count();
        if (currentOnline > peakOnline) {
            peakOnline = currentOnline;
        }
        dirty.set(true);
    }

    /** Continues the session of a player who was already online when the plugin was reloaded. */
    public void resumeSession(String uuid, String name) {
        PlayerData pd = players.get(uuid);
        if (pd == null) {
            recordJoin(uuid, name);
            return;
        }
        synchronized (pd) {
            pd.online = true;
            pd.countedAt = System.nanoTime();
        }
        dirty.set(true);
    }

    public void recordLeave(String uuid) {
        PlayerData pd = players.get(uuid);
        if (pd != null) {
            synchronized (pd) {
                if (!pd.online) return;
                countPlaytime(pd);
                pd.online = false;
                pd.lastLeave = Instant.now().toString();
            }
            dirty.set(true);
        }
    }

    /** Ends open sessions and saves. The server disables plugins without sending quit events. */
    public void close() {
        endSessions();
        saveAll();
    }

    /** Counts the open sessions up to now and marks everyone as offline. */
    public void endSessions() {
        players.keySet().forEach(this::recordLeave);
    }

    /** Adds the time since the last count. The caller holds the player's lock. */
    private boolean countPlaytime(PlayerData pd) {
        long now = System.nanoTime();
        if (!CatalystAnalyticsPlugin.isTrackingEnabled(config.get(), "track-playtime", "stats.play-time")) {
            pd.countedAt = now;
            return false;
        }
        long seconds = (now - pd.countedAt) / NANOS_PER_SECOND;
        pd.totalPlayTimeSeconds += seconds;
        pd.countedAt += seconds * NANOS_PER_SECOND;
        return seconds > 0;
    }

    /**
     * Changes a player under its lock. Events arrive on several threads, and a save reads the
     * same fields on another one.
     */
    private void update(String uuid, Consumer<PlayerData> change) {
        PlayerData pd = players.get(uuid);
        if (pd != null) {
            synchronized (pd) {
                change.accept(pd);
            }
        }
        dirty.set(true);
    }

    /** Copies every player, so that a save writes values that belong together. */
    private Map<String, PlayerData> copyPlayers() {
        Map<String, PlayerData> copies = new LinkedHashMap<>();
        players.forEach((uuid, pd) -> {
            synchronized (pd) {
                copies.put(uuid, pd.copy());
            }
        });
        return copies;
    }

    public void recordChat(String uuid) {
        totalChatMessages.increment();
        update(uuid, pd -> pd.chatMessages++);
    }

    public void recordDeath(String uuid) {
        totalDeaths.increment();
        update(uuid, pd -> pd.deaths++);
    }

    public void recordKill(String uuid) {
        totalKills.increment();
        update(uuid, pd -> pd.kills++);
    }

    public void recordBlockPlaced(String uuid) {
        totalBlocksPlaced.increment();
        update(uuid, pd -> pd.blocksPlaced++);
    }

    public void recordBlockBroken(String uuid) {
        totalBlocksBroken.increment();
        update(uuid, pd -> pd.blocksBroken++);
    }

    public void recordCommand(String uuid) {
        totalCommandsExecuted.increment();
        update(uuid, pd -> pd.commandsExecuted++);
    }

    public void setPlayerClientVersion(String uuid, int protocolVersion) {
        update(uuid, pd -> {
            pd.protocolVersion = protocolVersion;
            pd.clientVersion = String.valueOf(protocolVersion);
        });
    }

    /**
     * Set the player's client version as a human-readable string (e.g. "1.21.4").
     * Preferred over setPlayerClientVersion(int) — avoids unreliable protocol mappings.
     */
    public void setPlayerClientVersionString(String uuid, String version) {
        update(uuid, pd -> pd.clientVersion = version);
    }

    public void setPlayerClientBrand(String uuid, String brand) {
        update(uuid, pd -> pd.clientBrand = brand);
    }

    public void setPlayerOs(String uuid, String os) {
        update(uuid, pd -> pd.os = os);
    }

    public void setPlayerGeo(String uuid, GeoData geo) {
        update(uuid, pd -> {
            pd.country = geo.country;
            pd.region = geo.regionName;
            pd.city = geo.city;
        });
    }

    // ========== TPS ==========

    public void addTpsSample(double tps) {
        addBoundedSample(tpsHistory, new TimestampedValue(Instant.now().toString(), tps));
        dirty.set(true);
    }

    public List<TimestampedValue> getTpsHistory() {
        return Collections.unmodifiableList(tpsHistory);
    }

    // ========== MSPT ==========

    public void addMsptSample(double mspt) {
        addBoundedSample(msptHistory, new TimestampedValue(Instant.now().toString(), mspt));
        currentMspt = mspt;
        dirty.set(true);
    }

    public List<TimestampedValue> getMsptHistory() {
        return Collections.unmodifiableList(msptHistory);
    }

    // ========== Memory ==========

    public void addMemorySample(double usedMB, double maxMB) {
        addBoundedSample(memoryHistory, new TimestampedValue(Instant.now().toString(), usedMB, maxMB));
        dirty.set(true);
    }

    public List<TimestampedValue> getMemoryHistory() {
        return Collections.unmodifiableList(memoryHistory);
    }

    // ========== Player Count Timeline ==========

    public void addPlayerCountSnapshot(int count) {
        addBoundedSample(playerCountTimeline, new TimestampedValue(Instant.now().toString(), count));
        dirty.set(true);
    }

    public List<TimestampedValue> getPlayerCountTimeline() {
        return Collections.unmodifiableList(playerCountTimeline);
    }

    // ========== Geo Cache ==========

    public void cacheGeo(String ip, GeoData data) {
        geoCache.put(ip, data);
        dirty.set(true);
    }

    public GeoData getCachedGeo(String ip) {
        return geoCache.get(ip);
    }

    // ========== Getters ==========

    public int getPeakOnline() { return peakOnline; }
    public int getUniquePlayerCount() { return uniquePlayers.size(); }
    public long getTotalJoins() { return totalJoins.sum(); }
    public long getTotalChatMessages() { return totalChatMessages.sum(); }
    public long getTotalCommandsExecuted() { return totalCommandsExecuted.sum(); }
    public long getTotalBlocksPlaced() { return totalBlocksPlaced.sum(); }
    public long getTotalBlocksBroken() { return totalBlocksBroken.sum(); }
    public long getTotalDeaths() { return totalDeaths.sum(); }
    public long getTotalKills() { return totalKills.sum(); }
    public Map<Integer, Long> getHourlyJoins() { return Collections.unmodifiableMap(hourlyJoins); }

    public int getCurrentOnline() {
        return (int) players.values().stream().filter(p -> p.online).count();
    }

    // ========== Live Playtime Updates ==========

    /**
     * Updates playtime for all currently online players.
     * Called periodically so playtime is visible in real-time, not only on disconnect.
     */
    public void updateOnlinePlaytimes() {
        for (PlayerData pd : players.values()) {
            synchronized (pd) {
                if (pd.online && countPlaytime(pd)) {
                    dirty.set(true);
                }
            }
        }
    }

    // ========== Persistence (Batched) ==========

    public synchronized void saveAll() {
        if (!dirty.getAndSet(false) && new File(dataFolder, "analytics.json").exists()) {
            return;
        }

        try {
            Map<String, PlayerData> players = copyPlayers();
            saveJson("players.json", players);
            saveJson("tps_history.json", tpsHistory);
            saveJson("mspt_history.json", msptHistory);
            saveJson("memory_history.json", memoryHistory);
            saveJson("player_count_timeline.json", playerCountTimeline);
            saveJson("geo_cache.json", geoCache);
            saveJson("hourly_joins.json", hourlyJoins);

            // Save server-wide stats
            Map<String, Object> serverStats = new HashMap<>();
            serverStats.put("peakOnline", peakOnline);
            serverStats.put("totalJoins", totalJoins.sum());
            serverStats.put("totalChatMessages", totalChatMessages.sum());
            serverStats.put("totalCommandsExecuted", totalCommandsExecuted.sum());
            serverStats.put("totalBlocksPlaced", totalBlocksPlaced.sum());
            serverStats.put("totalBlocksBroken", totalBlocksBroken.sum());
            serverStats.put("totalDeaths", totalDeaths.sum());
            serverStats.put("totalKills", totalKills.sum());
            serverStats.put("uniquePlayers", new ArrayList<>(uniquePlayers));
            saveJson("server_stats.json", serverStats);

            // Write combined analytics.json for the desktop app.
            writeCombinedAnalyticsJson(players.values());
        } catch (Exception e) {
            dirty.set(true);
            logger.log(Level.WARNING, "Failed to save analytics data", e);
        }
    }

    private void addBoundedSample(CopyOnWriteArrayList<TimestampedValue> history, TimestampedValue value) {
        history.add(value);
        while (history.size() > MAX_HISTORY_SAMPLES) {
            history.remove(0);
        }
    }

    /**
     * Writes a single combined analytics.json file that the Catalyst desktop app
     * reads directly from the filesystem. No API needed.
     */
    private void writeCombinedAnalyticsJson(Collection<PlayerData> players) throws IOException {
        Map<String, Object> combined = new LinkedHashMap<>();
        FileConfiguration settings = config.get();
        boolean geolocation = CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-geolocation", "stats.geolocation");
        Double mspt = currentMspt;

        // Overview
        Map<String, Object> overview = new LinkedHashMap<>();
        overview.put("currentOnline", players.stream().filter(pd -> pd.online).count());
        overview.put("peakOnline", peakOnline);
        overview.put("uniquePlayers", uniquePlayers.size());
        overview.put("totalJoins", totalJoins.sum());
        overview.put("newPlayers", players.stream().filter(pd -> pd.isNew).count());
        overview.put("returningPlayers", players.stream().filter(pd -> !pd.isNew && pd.joinCount > 1).count());
        overview.put("averagePlayTimeSeconds",
                players.stream().mapToLong(pd -> pd.totalPlayTimeSeconds).average().orElse(0));
        overview.put("totalChatMessages", totalChatMessages.sum());
        overview.put("totalCommandsExecuted", totalCommandsExecuted.sum());
        overview.put("totalBlocksPlaced", totalBlocksPlaced.sum());
        overview.put("totalBlocksBroken", totalBlocksBroken.sum());
        overview.put("totalDeaths", totalDeaths.sum());
        overview.put("totalKills", totalKills.sum());

        // Current TPS and memory
        Runtime rt = Runtime.getRuntime();
        double usedMB = (rt.totalMemory() - rt.freeMemory()) / (1024.0 * 1024.0);
        double maxMB = rt.maxMemory() / (1024.0 * 1024.0);
        overview.put("memoryUsedMB", Math.round(usedMB * 10.0) / 10.0);
        overview.put("memoryMaxMB", Math.round(maxMB * 10.0) / 10.0);

        // Get latest TPS from history
        for (TimestampedValue latest : latest(tpsHistory, 1)) {
            overview.put("currentTps", latest.value);
        }

        if (mspt != null) {
            overview.put("currentMspt", mspt);
        }

        // Hourly joins
        Map<String, Long> hourlyJoinsStr = new LinkedHashMap<>();
        for (Map.Entry<Integer, Long> entry : hourlyJoins.entrySet()) {
            hourlyJoinsStr.put(String.valueOf(entry.getKey()), entry.getValue());
        }
        overview.put("hourlyJoins", hourlyJoinsStr);
        overview.put("serverStartTime", serverStartTime);

        combined.put("overview", overview);

        // Players list
        List<Map<String, Object>> playersList = new ArrayList<>();
        for (PlayerData pd : players) {
            Map<String, Object> pm = new LinkedHashMap<>();
            pm.put("uuid", pd.uuid);
            pm.put("name", pd.name);
            pm.put("online", pd.online);
            pm.put("firstJoin", pd.firstJoin);
            pm.put("lastJoin", pd.lastJoin);
            pm.put("joinCount", pd.joinCount);
            pm.put("totalPlayTimeSeconds", pd.totalPlayTimeSeconds);
            pm.put("os", pd.os);
            if (geolocation) {
                pm.put("country", pd.country);
            }
            pm.put("clientVersion", pd.clientVersion);
            pm.put("clientBrand", pd.clientBrand);
            pm.put("chatMessages", pd.chatMessages);
            pm.put("deaths", pd.deaths);
            pm.put("kills", pd.kills);
            pm.put("blocksPlaced", pd.blocksPlaced);
            pm.put("blocksBroken", pd.blocksBroken);
            pm.put("commandsExecuted", pd.commandsExecuted);
            playersList.add(pm);
        }
        combined.put("players", playersList);

        // TPS history (last 100 entries)
        combined.put("tps", buildTimeseriesList(tpsHistory, "tps", 100));

        // MSPT history (last 100 entries)
        combined.put("mspt", mspt == null ? List.of() : buildTimeseriesList(msptHistory, "mspt", 100));

        // Memory history (last 100 entries)
        List<Map<String, Object>> memList = new ArrayList<>();
        for (TimestampedValue tv : latest(memoryHistory, 100)) {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("timestamp", tv.timestamp);
            m.put("usedMB", tv.value);
            m.put("maxMB", tv.value2);
            memList.add(m);
        }
        combined.put("memory", memList);

        // Player count timeline (last 100 entries)
        List<Map<String, Object>> timelineList = new ArrayList<>();
        for (TimestampedValue tv : latest(playerCountTimeline, 100)) {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("timestamp", tv.timestamp);
            m.put("players", (int) tv.value);
            timelineList.add(m);
        }
        combined.put("timeline", timelineList);

        // Version distribution
        combined.put("versions", buildAggregation(players, pd -> pd.clientVersion, "version"));

        // Client brand distribution
        combined.put("clients", buildAggregation(players, pd -> pd.clientBrand, "client"));

        // OS distribution
        combined.put("operatingSystems", buildAggregation(players, pd -> pd.os, "os"));

        // Tracking config (expose to UI)
        Map<String, Boolean> trackingConfig = new LinkedHashMap<>();
        trackingConfig.put("track-player-joins", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-player-joins", "stats.player-join-leave"));
        trackingConfig.put("track-player-versions", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-player-versions", "stats.client-version"));
        trackingConfig.put("track-player-clients", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-player-clients", "stats.client-os"));
        trackingConfig.put("track-geolocation", geolocation);
        trackingConfig.put("track-os", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-os", "stats.client-os"));
        trackingConfig.put("track-tps", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-tps", "stats.tps-history"));
        trackingConfig.put("track-ram", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-ram", "stats.memory-history"));
        trackingConfig.put("track-playtime", CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-playtime", "stats.play-time"));
        trackingConfig.put("track-fps", settings.getBoolean("tracking.track-fps", true));
        combined.put("trackingConfig", trackingConfig);

        // Timestamp of this snapshot
        combined.put("lastUpdated", Instant.now().toString());

        saveJson("analytics.json", combined);
    }

    /** Copies the newest samples, because other threads add and trim samples during a save. */
    static List<TimestampedValue> latest(List<TimestampedValue> history, int limit) {
        TimestampedValue[] samples = history.toArray(new TimestampedValue[0]);
        return Arrays.asList(samples).subList(Math.max(0, samples.length - limit), samples.length);
    }

    /**
     * Build a timeseries list from history data.
     */
    private List<Map<String, Object>> buildTimeseriesList(List<TimestampedValue> history, String valueKey, int limit) {
        List<Map<String, Object>> list = new ArrayList<>();
        for (TimestampedValue tv : latest(history, limit)) {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("timestamp", tv.timestamp);
            m.put(valueKey, tv.value);
            list.add(m);
        }
        return list;
    }

    /**
     * Build an aggregation (count by field) from player data.
     */
    private interface FieldExtractor {
        String extract(PlayerData pd);
    }

    private List<Map<String, Object>> buildAggregation(Collection<PlayerData> playerData, FieldExtractor extractor, String keyName) {
        Map<String, Integer> counts = new LinkedHashMap<>();
        for (PlayerData pd : playerData) {
            String value = extractor.extract(pd);
            if (value != null && !value.isEmpty()) {
                counts.merge(value, 1, Integer::sum);
            }
        }
        List<Map<String, Object>> result = new ArrayList<>();
        counts.entrySet().stream()
                .sorted((a, b) -> b.getValue() - a.getValue())
                .forEach(e -> {
                    Map<String, Object> m = new LinkedHashMap<>();
                    m.put(keyName, e.getKey());
                    m.put("count", e.getValue());
                    result.add(m);
                });
        return result;
    }

    @SuppressWarnings("unchecked")
    public synchronized void loadAll() {
        try {
            // Load players
            Type playerMapType = new TypeToken<ConcurrentHashMap<String, PlayerData>>() {}.getType();
            ConcurrentHashMap<String, PlayerData> loadedPlayers = loadJson("players.json", playerMapType);
            if (loadedPlayers != null) {
                loadedPlayers.values().forEach(p -> {
                    p.online = false;
                    p.isNew = false;
                });
                players.putAll(loadedPlayers);
            }

            // Load TPS history
            Type tpsListType = new TypeToken<CopyOnWriteArrayList<TimestampedValue>>() {}.getType();
            CopyOnWriteArrayList<TimestampedValue> loadedTps = loadJson("tps_history.json", tpsListType);
            if (loadedTps != null) tpsHistory.addAll(loadedTps);

            // Load MSPT history
            CopyOnWriteArrayList<TimestampedValue> loadedMspt = loadJson("mspt_history.json", tpsListType);
            if (loadedMspt != null) msptHistory.addAll(loadedMspt);

            // Load memory history
            CopyOnWriteArrayList<TimestampedValue> loadedMem = loadJson("memory_history.json", tpsListType);
            if (loadedMem != null) memoryHistory.addAll(loadedMem);

            // Load player count timeline
            CopyOnWriteArrayList<TimestampedValue> loadedPc = loadJson("player_count_timeline.json", tpsListType);
            if (loadedPc != null) playerCountTimeline.addAll(loadedPc);

            // Load geo cache
            Type geoCacheType = new TypeToken<ConcurrentHashMap<String, GeoData>>() {}.getType();
            ConcurrentHashMap<String, GeoData> loadedGeo = loadJson("geo_cache.json", geoCacheType);
            if (loadedGeo != null) geoCache.putAll(loadedGeo);

            // Load hourly joins
            Type hourlyType = new TypeToken<ConcurrentHashMap<Integer, Long>>() {}.getType();
            ConcurrentHashMap<Integer, Long> loadedHourly = loadJson("hourly_joins.json", hourlyType);
            if (loadedHourly != null) hourlyJoins.putAll(loadedHourly);

            // Load server stats
            Type mapType = new TypeToken<Map<String, Object>>() {}.getType();
            Map<String, Object> serverStats = loadJson("server_stats.json", mapType);
            if (serverStats != null) {
                peakOnline = ((Number) serverStats.getOrDefault("peakOnline", 0)).intValue();
                totalJoins.add(((Number) serverStats.getOrDefault("totalJoins", 0L)).longValue());
                totalChatMessages.add(((Number) serverStats.getOrDefault("totalChatMessages", 0L)).longValue());
                totalCommandsExecuted.add(((Number) serverStats.getOrDefault("totalCommandsExecuted", 0L)).longValue());
                totalBlocksPlaced.add(((Number) serverStats.getOrDefault("totalBlocksPlaced", 0L)).longValue());
                totalBlocksBroken.add(((Number) serverStats.getOrDefault("totalBlocksBroken", 0L)).longValue());
                totalDeaths.add(((Number) serverStats.getOrDefault("totalDeaths", 0L)).longValue());
                totalKills.add(((Number) serverStats.getOrDefault("totalKills", 0L)).longValue());
                Object up = serverStats.get("uniquePlayers");
                if (up instanceof List) {
                    ((List<String>) up).forEach(uniquePlayers::add);
                }
            }

            logger.info("Loaded analytics data: " + players.size() + " players, " +
                    tpsHistory.size() + " TPS samples, " + memoryHistory.size() + " memory samples");
        } catch (Exception e) {
            logger.log(Level.WARNING, "Failed to load analytics data", e);
        }
    }

    public void cleanupOldData() {
        int retentionDays = config.get().getInt("data.retention-days", 30);
        Instant cutoff = Instant.now().minus(retentionDays, ChronoUnit.DAYS);
        String cutoffStr = cutoff.toString();

        boolean changed = false;
        changed |= tpsHistory.removeIf(v -> v.timestamp.compareTo(cutoffStr) < 0);
        changed |= msptHistory.removeIf(v -> v.timestamp.compareTo(cutoffStr) < 0);
        changed |= memoryHistory.removeIf(v -> v.timestamp.compareTo(cutoffStr) < 0);
        changed |= playerCountTimeline.removeIf(v -> v.timestamp.compareTo(cutoffStr) < 0);
        changed |= removeExpiredAddresses();
        if (changed) {
            dirty.set(true);
        }

        logger.info("Cleaned up data older than " + retentionDays + " days");
    }

    /** The cache holds player IP addresses, so entries go once they no longer save a lookup. */
    private boolean removeExpiredAddresses() {
        FileConfiguration settings = config.get();
        boolean geolocation = CatalystAnalyticsPlugin.isTrackingEnabled(settings, "track-geolocation", "stats.geolocation");
        long oldest = Instant.now().getEpochSecond() - settings.getInt("geolocation.cache-minutes", 1440) * 60L;
        return geoCache.values().removeIf(geo -> !geolocation || geo.cachedAt <= oldest);
    }

    /**
     * Replaces the file in one step, so a crash or a full disk leaves the previous one intact.
     * Leaves a file alone that already has this content: one online player changes the playtime
     * all the time, and that must not rewrite and sync every history as well.
     */
    private <T> void saveJson(String filename, T data) throws IOException {
        Path file = dataFolder.toPath().resolve(filename);
        byte[] json = gson.toJson(data).getBytes(StandardCharsets.UTF_8);
        byte[] digest = digest(json);
        if (Arrays.equals(digest, written.get(filename)) && Files.isRegularFile(file)) return;
        Path temporary = Files.createTempFile(file.getParent(), filename + "-", ".tmp");
        try {
            try (FileOutputStream output = new FileOutputStream(temporary.toFile())) {
                output.write(json);
                output.getFD().sync();
            }
            Files.move(temporary, file, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            written.put(filename, digest);
        } finally {
            Files.deleteIfExists(temporary);
        }
    }

    private static byte[] digest(byte[] content) {
        try {
            return MessageDigest.getInstance("SHA-256").digest(content);
        } catch (NoSuchAlgorithmException e) {
            throw new AssertionError("Every Java runtime has SHA-256", e);
        }
    }

    private <T> T loadJson(String filename, Type type) {
        File file = new File(dataFolder, filename);
        if (!file.exists()) return null;
        try (Reader reader = new InputStreamReader(new FileInputStream(file), StandardCharsets.UTF_8)) {
            T data = gson.fromJson(reader, type);
            if (data != null) return data;
            logger.warning(filename + " is empty.");
        } catch (Exception e) {
            logger.log(Level.WARNING, "Failed to load " + filename, e);
        }
        // The next save writes this file again, so keep what is left of it for a manual repair.
        try {
            Path damaged = dataFolder.toPath().resolve(filename + ".corrupt");
            Files.copy(file.toPath(), damaged, StandardCopyOption.REPLACE_EXISTING);
            logger.warning("Kept the unreadable file as " + damaged.getFileName());
        } catch (IOException e) {
            logger.log(Level.WARNING, "Could not keep a copy of " + filename, e);
        }
        return null;
    }

    // ========== Inner Data Classes ==========

    public static class PlayerData implements Cloneable {
        public String uuid;
        public String name;
        public String firstJoin;
        public String lastJoin;
        public String lastLeave;
        public long joinCount = 0;
        public long totalPlayTimeSeconds = 0;
        public boolean online = false;
        public transient boolean isNew = false;
        /** Playtime is counted up to this System.nanoTime() value. */
        transient long countedAt;
        public String country;
        public String region;
        public String city;
        public String os;
        public int protocolVersion;
        public String clientVersion;
        public String clientBrand;
        public long chatMessages = 0;
        public long deaths = 0;
        public long kills = 0;
        public long blocksPlaced = 0;
        public long blocksBroken = 0;
        public long commandsExecuted = 0;

        PlayerData copy() {
            try {
                return (PlayerData) clone();
            } catch (CloneNotSupportedException e) {
                throw new AssertionError(e);
            }
        }
    }

    public static class TimestampedValue {
        public String timestamp;
        public double value;
        public double value2;

        public TimestampedValue() {}

        public TimestampedValue(String timestamp, double value) {
            this.timestamp = timestamp;
            this.value = value;
        }

        public TimestampedValue(String timestamp, double value, double value2) {
            this.timestamp = timestamp;
            this.value = value;
            this.value2 = value2;
        }
    }

    public static class GeoData {
        public String status;
        public Boolean success;
        public Boolean error;
        public String country;
        public String country_name;
        public String regionName;
        public String region;
        public String city;
        public String isp;
        public String org;
        public long cachedAt;

        public boolean isSuccessful() {
            return "success".equals(status) || Boolean.TRUE.equals(success) || (!Boolean.TRUE.equals(error) && (country != null || country_name != null));
        }

        public void normalizeProviderFields() {
            if (country == null) country = country_name;
            if (regionName == null) regionName = region;
            if (isp == null) isp = org;
        }
    }
}
