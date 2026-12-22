package dev.catalyst.analytics;

import dev.catalyst.analytics.collector.*;
import dev.catalyst.analytics.command.AnalyticsCommand;
import dev.catalyst.analytics.data.DataManager;
import dev.catalyst.analytics.listener.*;
import org.bukkit.Bukkit;
import org.bukkit.configuration.ConfigurationSection;
import org.bukkit.event.HandlerList;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * CatalystAnalytics — Lightweight analytics plugin for Catalyst server manager.
 * Collects server statistics asynchronously and writes them to a JSON file
 * that the Catalyst desktop app reads directly from the filesystem.
 */
public class CatalystAnalyticsPlugin extends JavaPlugin {

    private static CatalystAnalyticsPlugin instance;
    private DataManager dataManager;
    private TpsCollector tpsCollector;
    private MemoryCollector memoryCollector;
    private PlayerCountCollector playerCountCollector;
    private GeoLocationService geoLocationService;

    @Override
    public void onEnable() {
        instance = this;
        saveDefaultConfig();

        // Initialize data manager (handles JSON persistence)
        dataManager = new DataManager(this);
        dataManager.loadAll();

        startTracking();

        // Register commands
        getCommand("analytics").setExecutor(new AnalyticsCommand(this));

        getLogger().info("CatalystAnalytics v" + getDescription().getVersion() + " enabled! (file-based mode)");
    }

    /** Reads config.yml again and applies it, including what is tracked and how often. */
    public void reload() {
        HandlerList.unregisterAll(this);
        Bukkit.getScheduler().cancelTasks(this);
        Bukkit.getMessenger().unregisterIncomingPluginChannel(this);
        reloadConfig();
        // Players stay online for the new settings only when joins are still tracked.
        dataManager.endSessions();
        startTracking();
    }

    private void startTracking() {
        // Initialize geolocation service
        geoLocationService = new GeoLocationService(this);

        // Register event listeners based on config
        // Support both new "tracking.*" and legacy "stats.*" config keys
        if (isTrackingEnabled("track-player-joins", "stats.player-join-leave")) {
            Bukkit.getPluginManager().registerEvents(new PlayerJoinLeaveListener(this), this);
            // After /reload the players are still online and send no join event.
            Bukkit.getOnlinePlayers().forEach(player ->
                    dataManager.resumeSession(player.getUniqueId().toString(), player.getName()));
        }
        if (getConfig().getBoolean("stats.chat-messages", true)) {
            Bukkit.getPluginManager().registerEvents(new ChatListener(this), this);
        }
        if (getConfig().getBoolean("stats.deaths-kills", true)) {
            Bukkit.getPluginManager().registerEvents(new DeathKillListener(this), this);
        }
        if (getConfig().getBoolean("stats.blocks", true)) {
            Bukkit.getPluginManager().registerEvents(new BlockListener(this), this);
        }
        if (getConfig().getBoolean("stats.commands", true)) {
            Bukkit.getPluginManager().registerEvents(new CommandListener(this), this);
        }

        // Register brand channel listener for client detection
        if (isTrackingEnabled("track-player-clients", "stats.client-os")) {
            Bukkit.getPluginManager().registerEvents(new ClientBrandListener(this), this);
            // Register plugin messaging channel for brand detection
            try {
                Bukkit.getMessenger().registerIncomingPluginChannel(this, "minecraft:brand", new ClientBrandListener(this));
            } catch (Exception e) {
                // Try legacy channel name for older versions
                try {
                    Bukkit.getMessenger().registerIncomingPluginChannel(this, "MC|Brand", new ClientBrandListener(this));
                } catch (Exception ignored) {
                    getLogger().fine("Could not register brand channel listener");
                }
            }
        }

        // Start collectors (async tasks)
        if (isTrackingEnabled("track-tps", "stats.tps-history")) {
            tpsCollector = new TpsCollector(this);
            tpsCollector.start();
        }
        if (isTrackingEnabled("track-ram", "stats.memory-history")) {
            memoryCollector = new MemoryCollector(this);
            memoryCollector.start();
        }
        if (getConfig().getBoolean("stats.player-count-timeline", true)) {
            playerCountCollector = new PlayerCountCollector(this);
            playerCountCollector.start();
        }

        // Schedule periodic async saves for the desktop app.
        long saveIntervalTicks = intervalTicks(getConfig(), "data.save-interval-seconds", 30);
        Bukkit.getScheduler().runTaskTimerAsynchronously(this, () -> dataManager.saveAll(), saveIntervalTicks, saveIntervalTicks);

        // Schedule live playtime updates every 30 seconds (600 ticks)
        Bukkit.getScheduler().runTaskTimerAsynchronously(this, () -> dataManager.updateOnlinePlaytimes(), 600L, 600L);

        // Schedule data cleanup (every hour)
        Bukkit.getScheduler().runTaskTimerAsynchronously(this, () -> dataManager.cleanupOldData(), 20L * 60, 20L * 60 * 60);
    }

    @Override
    public void onDisable() {
        // Save all data synchronously on shutdown
        if (dataManager != null) {
            dataManager.close();
        }

        // Unregister plugin channels
        try {
            Bukkit.getMessenger().unregisterIncomingPluginChannel(this);
        } catch (Exception ignored) {}

        getLogger().info("CatalystAnalytics disabled.");
    }

    /**
     * Check if a tracking feature is enabled, supporting both new and legacy config keys.
     */
    public boolean isTrackingEnabled(String newKey, String legacyKey) {
        return isTrackingEnabled(getConfig(), newKey, legacyKey);
    }

    public static boolean isTrackingEnabled(ConfigurationSection config, String newKey, String legacyKey) {
        String key = "tracking." + newKey;
        if (config.contains(key, true)) {
            return config.getBoolean(key, true);
        }
        if (config.contains(legacyKey, true)) {
            return config.getBoolean(legacyKey, true);
        }
        return config.contains(key) ? config.getBoolean(key) : config.getBoolean(legacyKey, true);
    }

    /** Zero would run a task every tick and a negative interval only once, so both mean one second. */
    public static long intervalTicks(ConfigurationSection config, String key, int defaultSeconds) {
        return Math.max(1, config.getInt(key, defaultSeconds)) * 20L;
    }

    public static CatalystAnalyticsPlugin getInstance() {
        return instance;
    }

    public DataManager getDataManager() {
        return dataManager;
    }

    public GeoLocationService getGeoLocationService() {
        return geoLocationService;
    }
}
